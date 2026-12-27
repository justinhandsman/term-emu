use crate::automations::model::{
    AutomationWorkflow, RunMode, RunStatus, RunTriggerKind, TriggerSpec, WorkflowRun,
};
use std::process::Command;
use std::sync::LazyLock;
use uuid::Uuid;

/// Civil calendar date `(year, month 1..=12, day 1..=31)` in proleptic Gregorian calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// Civil wall-clock date + time (`hour 0..=23`, `minute 0..=59`, `second 0..=59`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDateTime {
    pub date: CivilDate,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl CivilDate {
    pub fn new(year: i32, month: u8, day: u8) -> Self {
        Self { year, month, day }
    }

    pub fn is_leap_year(year: i32) -> bool {
        (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
    }

    pub fn days_in_month(year: i32, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if Self::is_leap_year(year) {
                    29
                } else {
                    28
                }
            }
            _ => 30,
        }
    }

    /// Howard Hinnant's exact `days_from_civil` (days since 1970-01-01).
    pub fn days_since_epoch(self) -> i64 {
        let y = self.year as i64 - if self.month <= 2 { 1 } else { 0 };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = (y - era * 400) as u64;
        let m = self.month as u64;
        let d = self.day as u64;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe as i64 - 719_468
    }

    /// Howard Hinnant's exact `civil_from_days`.
    pub fn from_days_since_epoch(days: i64) -> Self {
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
        let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
        Self {
            year,
            month: m,
            day: d,
        }
    }

    /// Weekday where `0 = Sunday, 1 = Monday, ..., 6 = Saturday` (matching cron `dow`).
    pub fn weekday_sun0(self) -> u8 {
        // 1970-01-01 was Thursday (4).
        (self.days_since_epoch() + 4).rem_euclid(7) as u8
    }

    /// Weekday where `0 = Monday, ..., 6 = Sunday`.
    pub fn weekday_mon0(self) -> u8 {
        (self.weekday_sun0() + 6) % 7
    }

    pub fn add_days(self, delta: i64) -> Self {
        Self::from_days_since_epoch(self.days_since_epoch() + delta)
    }

    pub fn add_months(self, delta_months: i32) -> Self {
        let total = self.year * 12 + (self.month as i32 - 1) + delta_months;
        let year = total.div_euclid(12);
        let month = (total.rem_euclid(12) + 1) as u8;
        let max_d = Self::days_in_month(year, month);
        Self {
            year,
            month,
            day: self.day.min(max_d),
        }
    }

    /// Start of the week containing `self` (Monday-based desktop calendar).
    pub fn week_start_monday(self) -> Self {
        self.add_days(-(self.weekday_mon0() as i64))
    }

    /// Returns the 42 dates (6 weeks × 7 days, Monday–Sunday) covering `self`'s month grid.
    pub fn month_grid_42(self) -> Vec<Self> {
        let first = Self::new(self.year, self.month, 1);
        let grid_start = first.week_start_monday();
        (0..42).map(|i| grid_start.add_days(i)).collect()
    }

    /// Unix timestamp in milliseconds for `00:00:00` local wall-clock time on `self`.
    pub fn start_of_day_ms(self, tz_offset_secs: i32) -> u64 {
        let utc_secs = self.days_since_epoch() * 86_400 - tz_offset_secs as i64;
        utc_secs.max(0) as u64 * 1_000
    }

    pub fn month_name(self) -> &'static str {
        match self.month {
            1 => "January",
            2 => "February",
            3 => "March",
            4 => "April",
            5 => "May",
            6 => "June",
            7 => "July",
            8 => "August",
            9 => "September",
            10 => "October",
            11 => "November",
            12 => "December",
            _ => "Month",
        }
    }

    pub fn month_short(self) -> &'static str {
        &self.month_name()[..3]
    }

    pub fn weekday_short(self) -> &'static str {
        match self.weekday_sun0() {
            0 => "Sun",
            1 => "Mon",
            2 => "Tue",
            3 => "Wed",
            4 => "Thu",
            5 => "Fri",
            6 => "Sat",
            _ => "Day",
        }
    }

    pub fn weekday_long(self) -> &'static str {
        match self.weekday_sun0() {
            0 => "Sunday",
            1 => "Monday",
            2 => "Tuesday",
            3 => "Wednesday",
            4 => "Thursday",
            5 => "Friday",
            6 => "Saturday",
            _ => "Day",
        }
    }

    pub fn format_long(self) -> String {
        format!(
            "{}, {} {}, {}",
            self.weekday_long(),
            self.month_short(),
            self.day,
            self.year
        )
    }

    pub fn format_month_year(self) -> String {
        format!("{} {}", self.month_name(), self.year)
    }
}

impl CivilDateTime {
    pub fn from_unix_ms(unix_ms: u64, tz_offset_secs: i32) -> Self {
        let local_secs = (unix_ms / 1_000) as i64 + tz_offset_secs as i64;
        let days = local_secs.div_euclid(86_400);
        let sod = local_secs.rem_euclid(86_400);
        let hour = (sod / 3_600) as u8;
        let minute = ((sod % 3_600) / 60) as u8;
        let second = (sod % 60) as u8;
        Self {
            date: CivilDate::from_days_since_epoch(days),
            hour,
            minute,
            second,
        }
    }

    pub fn to_unix_ms(self, tz_offset_secs: i32) -> u64 {
        let sod = self.hour as i64 * 3_600 + self.minute as i64 * 60 + self.second as i64;
        let utc_secs = self.date.days_since_epoch() * 86_400 + sod - tz_offset_secs as i64;
        utc_secs.max(0) as u64 * 1_000
    }

    pub fn format_hh_mm(self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    pub fn format_hh_mm_ss(self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }

    pub fn format_short(self) -> String {
        format!(
            "{} {} {:02}:{:02}",
            self.date.month_short(),
            self.date.day,
            self.hour,
            self.minute
        )
    }
}

static LOCAL_TZ_OFFSET_SECS: LazyLock<i32> = LazyLock::new(|| {
    let out = Command::new("date").arg("+%z").output().ok();
    let Some(out) = out else { return 0 };
    let text = String::from_utf8_lossy(&out.stdout);
    parse_rfc822_tz_offset(text.trim()).unwrap_or(0)
});

/// Detects the workstation's local UTC offset in seconds once per process (zero `unsafe`).
pub fn local_tz_offset_secs() -> i32 {
    *LOCAL_TZ_OFFSET_SECS
}

pub fn parse_rfc822_tz_offset(s: &str) -> Option<i32> {
    if s.len() != 5 {
        return None;
    }
    let sign = match s.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hours: i32 = s[1..3].parse().ok()?;
    let mins: i32 = s[3..5].parse().ok()?;
    if hours > 23 || mins > 59 {
        return None;
    }
    Some(sign * (hours * 3600 + mins * 60))
}

// ── Cron Parser & Evaluator ──────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    /// Bitmask for minutes `0..=59`.
    pub minutes: u64,
    /// Bitmask for hours `0..=23`.
    pub hours: u32,
    /// Bitmask for days of month `1..=31` (bit `d`).
    pub days_of_month: u32,
    /// Bitmask for months `1..=12` (bit `m`).
    pub months: u16,
    /// Bitmask for days of week `0..=6` (`0 = Sun`, `6 = Sat`).
    pub days_of_week: u8,
    dom_restricted: bool,
    dow_restricted: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct CronPreset {
    pub label: &'static str,
    pub cron: &'static str,
    pub summary: &'static str,
}

pub const CRON_PRESETS: &[CronPreset] = &[
    CronPreset {
        label: "Every 15m",
        cron: "*/15 * * * *",
        summary: "Every 15 minutes",
    },
    CronPreset {
        label: "Hourly",
        cron: "0 * * * *",
        summary: "Every hour on the hour",
    },
    CronPreset {
        label: "Daily 09:00",
        cron: "0 9 * * *",
        summary: "Every day at 09:00",
    },
    CronPreset {
        label: "Weekdays 09:00",
        cron: "0 9 * * 1-5",
        summary: "Mon–Fri at 09:00",
    },
    CronPreset {
        label: "Nightly 22:00",
        cron: "0 22 * * *",
        summary: "Every night at 22:00",
    },
    CronPreset {
        label: "Weekly Mon",
        cron: "0 9 * * 1",
        summary: "Every Monday at 09:00",
    },
];

impl CronSchedule {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let trimmed = expr.trim();
        let expanded = match trimmed.to_ascii_lowercase().as_str() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@weekdays" => "0 9 * * 1-5",
            _ => trimmed,
        };

        let fields: Vec<&str> = expanded.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(format!(
                "Expected 5 cron fields (min hour dom month dow), found {}",
                fields.len()
            ));
        }

        let minutes = parse_field_u64(fields[0], 0, 59, None)?;
        let hours = parse_field_u64(fields[1], 0, 23, None)? as u32;
        let dom_restricted = fields[2] != "*";
        let days_of_month = parse_field_u64(fields[2], 1, 31, None)? as u32;
        let months = parse_field_u64(fields[3], 1, 12, Some(parse_month_name))? as u16;
        let dow_restricted = fields[4] != "*";
        let mut raw_dow = parse_field_u64(fields[4], 0, 7, Some(parse_weekday_name))?;
        if (raw_dow & (1 << 7)) != 0 {
            raw_dow |= 1 << 0; // Cron allows 7 for Sunday.
            raw_dow &= !(1 << 7);
        }

        Ok(Self {
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week: raw_dow as u8,
            dom_restricted,
            dow_restricted,
        })
    }

    pub fn matches(&self, dt: CivilDateTime) -> bool {
        let min_ok = (self.minutes & (1u64 << dt.minute)) != 0;
        let hour_ok = (self.hours & (1u32 << dt.hour)) != 0;
        let month_ok = (self.months & (1u16 << dt.date.month)) != 0;
        if !min_ok || !hour_ok || !month_ok {
            return false;
        }
        let dom_ok = (self.days_of_month & (1u32 << dt.date.day)) != 0;
        let dow_ok = (self.days_of_week & (1u8 << dt.date.weekday_sun0())) != 0;
        // Standard Vixie cron semantics: when both DOM and DOW are restricted, either matches.
        if self.dom_restricted && self.dow_restricted {
            dom_ok || dow_ok
        } else {
            dom_ok && dow_ok
        }
    }

    /// Returns up to `limit` occurrences within `[start_ms, end_ms)`.
    pub fn occurrences_in_range(
        &self,
        start_ms: u64,
        end_ms: u64,
        tz_offset_secs: i32,
        limit: usize,
    ) -> Vec<u64> {
        if start_ms >= end_ms || limit == 0 {
            return Vec::new();
        }
        let mut results = Vec::new();
        // Align to start of minute >= start_ms.
        let mut cur_min_secs = ((start_ms + 59_999) / 60_000) * 60;
        let end_secs = end_ms / 1_000;

        // Safety cap: jump efficiently across non-matching days/hours so even year spans finish in microseconds.
        let mut steps = 0usize;
        while cur_min_secs < end_secs && results.len() < limit && steps < 600_000 {
            steps += 1;
            let dt = CivilDateTime::from_unix_ms(cur_min_secs * 1_000, tz_offset_secs);

            if (self.months & (1u16 << dt.date.month)) == 0 {
                let next_month = CivilDate::new(dt.date.year, dt.date.month, 1).add_months(1);
                let next_secs = next_month.start_of_day_ms(tz_offset_secs) / 1_000;
                cur_min_secs = next_secs.max(cur_min_secs + 60);
                continue;
            }

            let dom_ok = (self.days_of_month & (1u32 << dt.date.day)) != 0;
            let dow_ok = (self.days_of_week & (1u8 << dt.date.weekday_sun0())) != 0;
            let day_ok = if self.dom_restricted && self.dow_restricted {
                dom_ok || dow_ok
            } else {
                dom_ok && dow_ok
            };
            if !day_ok {
                let next_day = dt.date.add_days(1);
                let next_secs = next_day.start_of_day_ms(tz_offset_secs) / 1_000;
                cur_min_secs = next_secs.max(cur_min_secs + 60);
                continue;
            }

            if (self.hours & (1u32 << dt.hour)) == 0 {
                let mins_to_next_hour = (60 - dt.minute as u64) * 60;
                cur_min_secs += mins_to_next_hour;
                continue;
            }

            if (self.minutes & (1u64 << dt.minute)) != 0 {
                let ts_ms = cur_min_secs * 1_000;
                if ts_ms >= start_ms && ts_ms < end_ms {
                    results.push(ts_ms);
                }
            }
            cur_min_secs += 60;
        }
        results
    }

    pub fn next_occurrence(&self, after_ms: u64, tz_offset_secs: i32) -> Option<u64> {
        // Search up to 366 days ahead.
        let end_ms = after_ms.saturating_add(366 * 86_400 * 1_000);
        self.occurrences_in_range(after_ms, end_ms, tz_offset_secs, 1)
            .into_iter()
            .next()
    }
}

pub fn describe_cron_human(expr: &str) -> String {
    let trimmed = expr.trim();
    for preset in CRON_PRESETS {
        if preset.cron == trimmed {
            return preset.summary.to_string();
        }
    }
    match CronSchedule::parse(trimmed) {
        Err(err) => format!("Invalid cron: {err}"),
        Ok(sched) => {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() == 5 {
                if let Some(step) = parts[0].strip_prefix("*/")
                    && parts[1] == "*"
                    && parts[2] == "*"
                    && parts[3] == "*"
                    && parts[4] == "*"
                {
                    return format!("Every {step} minutes");
                }
                if parts[0].chars().all(|c| c.is_ascii_digit())
                    && parts[1].chars().all(|c| c.is_ascii_digit())
                    && parts[2] == "*"
                    && parts[3] == "*"
                {
                    let m: u8 = parts[0].parse().unwrap_or(0);
                    let h: u8 = parts[1].parse().unwrap_or(0);
                    let days = match parts[4] {
                        "*" => "Every day".to_string(),
                        "1-5" => "Weekdays (Mon–Fri)".to_string(),
                        "0,6" | "6,0" => "Weekends".to_string(),
                        other => format!("Day(s) {other}"),
                    };
                    return format!("{days} at {h:02}:{m:02}");
                }
            }
            let hour_count = sched.hours.count_ones();
            let min_count = sched.minutes.count_ones();
            if hour_count == 24 && min_count == 1 {
                let m = sched.minutes.trailing_zeros();
                return format!("Hourly at :{m:02}");
            }
            format!("Cron `{trimmed}`")
        }
    }
}

fn parse_field_u64(
    raw: &str,
    min: u32,
    max: u32,
    name_parser: Option<fn(&str) -> Option<u32>>,
) -> Result<u64, String> {
    let mut mask = 0u64;
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err("Empty cron list segment".to_string());
        }
        let (range_part, step) = if let Some((lhs, rhs)) = part.split_once('/') {
            let s: u32 = rhs
                .parse()
                .map_err(|_| format!("Invalid cron step `{rhs}`"))?;
            if s == 0 {
                return Err("Cron step cannot be 0".to_string());
            }
            (lhs, s)
        } else {
            (part, 1)
        };

        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let va = parse_atom(a, min, max, name_parser)?;
            let vb = parse_atom(b, min, max, name_parser)?;
            if va > vb {
                return Err(format!("Cron range `{va}-{vb}` is reversed"));
            }
            (va, vb)
        } else {
            let v = parse_atom(range_part, min, max, name_parser)?;
            if part.contains('/') {
                (v, max)
            } else {
                (v, v)
            }
        };

        let mut v = start;
        while v <= end {
            mask |= 1u64 << v;
            v = v.saturating_add(step);
        }
    }
    if mask == 0 {
        return Err(format!("Cron field `{raw}` matched no values"));
    }
    Ok(mask)
}

fn parse_atom(
    s: &str,
    min: u32,
    max: u32,
    name_parser: Option<fn(&str) -> Option<u32>>,
) -> Result<u32, String> {
    let parsed = if let Ok(n) = s.parse::<u32>() {
        n
    } else if let Some(f) = name_parser
        && let Some(n) = f(s)
    {
        n
    } else {
        return Err(format!("Invalid cron value `{s}`"));
    };
    if parsed < min || parsed > max {
        return Err(format!("Cron value `{parsed}` outside {min}..={max}"));
    }
    Ok(parsed)
}

fn parse_month_name(s: &str) -> Option<u32> {
    match s.to_ascii_uppercase().as_str() {
        "JAN" => Some(1),
        "FEB" => Some(2),
        "MAR" => Some(3),
        "APR" => Some(4),
        "MAY" => Some(5),
        "JUN" => Some(6),
        "JUL" => Some(7),
        "AUG" => Some(8),
        "SEP" => Some(9),
        "OCT" => Some(10),
        "NOV" => Some(11),
        "DEC" => Some(12),
        _ => None,
    }
}

fn parse_weekday_name(s: &str) -> Option<u32> {
    match s.to_ascii_uppercase().as_str() {
        "SUN" => Some(0),
        "MON" => Some(1),
        "TUE" => Some(2),
        "WED" => Some(3),
        "THU" => Some(4),
        "FRI" => Some(5),
        "SAT" => Some(6),
        _ => None,
    }
}

// ── Calendar Entries (Unified Actual Runs + Projected Scheduled Runs) ────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarViewMode {
    Day,
    Week,
    Month,
}

impl CalendarViewMode {
    pub const ALL: &[Self] = &[Self::Day, Self::Week, Self::Month];

    pub fn label(self) -> &'static str {
        match self {
            Self::Day => "Day",
            Self::Week => "Week",
            Self::Month => "Month",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CalendarEntryKind {
    ActualRun {
        run_id: Uuid,
        mode: RunMode,
        status: RunStatus,
        duration_ms: u64,
        step_count: usize,
        passed_steps: usize,
        cost_usd: f64,
    },
    ScheduledUpcoming {
        cron: String,
        enabled: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CalendarEntry {
    pub timestamp_ms: u64,
    pub local_dt: CivilDateTime,
    pub workflow_id: Uuid,
    pub workflow_name: String,
    pub trigger: RunTriggerKind,
    pub detail: String,
    pub kind: CalendarEntryKind,
}

/// Builds the sorted list of calendar entries for `[range_start_ms, range_end_ms)`,
/// combining historical/active runs with future projected cron occurrences.
pub fn build_calendar_entries(
    workflows: &[AutomationWorkflow],
    runs: &[WorkflowRun],
    range_start_ms: u64,
    range_end_ms: u64,
    now_ms: u64,
    tz_offset_secs: i32,
    include_upcoming: bool,
    include_simulations: bool,
) -> Vec<CalendarEntry> {
    let mut entries = Vec::new();

    for run in runs {
        if !include_simulations && run.mode == RunMode::Simulation {
            continue;
        }
        if run.started_at_ms >= range_start_ms && run.started_at_ms < range_end_ms {
            let passed_steps = run
                .steps
                .iter()
                .filter(|s| s.status.is_terminal_ok())
                .count();
            entries.push(CalendarEntry {
                timestamp_ms: run.started_at_ms,
                local_dt: CivilDateTime::from_unix_ms(run.started_at_ms, tz_offset_secs),
                workflow_id: run.workflow_id,
                workflow_name: run.workflow_name.clone(),
                trigger: run.trigger,
                detail: run.trigger_detail.clone(),
                kind: CalendarEntryKind::ActualRun {
                    run_id: run.id,
                    mode: run.mode,
                    status: run.status,
                    duration_ms: run.duration_ms(),
                    step_count: run.steps.len(),
                    passed_steps,
                    cost_usd: run.total_cost_usd,
                },
            });
        }
    }

    if include_upcoming {
        let proj_start = range_start_ms.max(now_ms);
        if proj_start < range_end_ms {
            for wf in workflows {
                if let TriggerSpec::Schedule(sched_spec) = wf.trigger_spec()
                    && let Ok(cron) = CronSchedule::parse(&sched_spec.cron)
                {
                    let wf_tz = sched_spec
                        .timezone_offset_minutes
                        .map(|m| m * 60)
                        .unwrap_or(tz_offset_secs);
                    // Cap per-workflow projection so an every-minute cron doesn't overwhelm a Month view.
                    let max_items = 96;
                    for ts in cron.occurrences_in_range(proj_start, range_end_ms, wf_tz, max_items)
                    {
                        entries.push(CalendarEntry {
                            timestamp_ms: ts,
                            local_dt: CivilDateTime::from_unix_ms(ts, tz_offset_secs),
                            workflow_id: wf.id,
                            workflow_name: wf.name.clone(),
                            trigger: RunTriggerKind::Schedule,
                            detail: describe_cron_human(&sched_spec.cron),
                            kind: CalendarEntryKind::ScheduledUpcoming {
                                cron: sched_spec.cron.clone(),
                                enabled: wf.enabled,
                            },
                        });
                    }
                }
            }
        }
    }

    entries.sort_by_key(|e| e.timestamp_ms);
    entries
}

/// Checks if a schedule workflow is due at `now_ms` (matching the current minute and not
/// yet fired in `last_scheduled_minute`). Returns `Some(unix_minute)` when due.
pub fn schedule_due_minute(
    wf: &AutomationWorkflow,
    now_ms: u64,
    default_tz_offset_secs: i32,
) -> Option<i64> {
    if !wf.enabled {
        return None;
    }
    let TriggerSpec::Schedule(spec) = wf.trigger_spec() else {
        return None;
    };
    let unix_minute = (now_ms / 60_000) as i64;
    if wf.last_scheduled_minute == Some(unix_minute) {
        return None;
    }
    let cron = CronSchedule::parse(&spec.cron).ok()?;
    let tz = spec
        .timezone_offset_minutes
        .map(|m| m * 60)
        .unwrap_or(default_tz_offset_secs);
    let dt = CivilDateTime::from_unix_ms(now_ms, tz);
    if cron.matches(dt) {
        Some(unix_minute)
    } else {
        None
    }
}
