use crate::agent::AgentBackend;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const HOUR_MS: u64 = 60 * 60 * 1000;
const DAY_MS: u64 = 24 * HOUR_MS;
const WEEK_MS: u64 = 7 * DAY_MS;

/// Execution cadence for a workspace Coding Agent automation rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutomationSchedule {
    #[default]
    Manual,
    Hourly,
    Daily,
    Weekdays,
    Weekly,
}

impl AutomationSchedule {
    pub const ALL: &'static [Self] = &[
        Self::Manual,
        Self::Hourly,
        Self::Daily,
        Self::Weekdays,
        Self::Weekly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::Hourly => "Hourly",
            Self::Daily => "Daily",
            Self::Weekdays => "Weekdays",
            Self::Weekly => "Weekly",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Manual => "Runs only when triggered manually",
            Self::Hourly => "Runs automatically every hour",
            Self::Daily => "Runs automatically every 24 hours",
            Self::Weekdays => "Runs automatically on weekdays",
            Self::Weekly => "Runs automatically once every 7 days",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Manual => Self::Hourly,
            Self::Hourly => Self::Daily,
            Self::Daily => Self::Weekdays,
            Self::Weekdays => Self::Weekly,
            Self::Weekly => Self::Manual,
        }
    }

    /// Returns the recurring cadence interval in milliseconds, or `None` for manual rules.
    pub fn interval_ms(&self) -> Option<u64> {
        match self {
            Self::Manual => None,
            Self::Hourly => Some(HOUR_MS),
            Self::Daily | Self::Weekdays => Some(DAY_MS),
            Self::Weekly => Some(WEEK_MS),
        }
    }
}

/// Recorded execution log entry for a single run of an `AutomationRule`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRun {
    pub id: Uuid,
    pub started_ms: u64,
    pub status: String,
    pub summary: String,
}

/// Configurable recurring or on-demand agent automation stored per workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRule {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub schedule: AutomationSchedule,
    pub prompt: String,
    #[serde(default)]
    pub backend: AgentBackend,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub last_run_ms: Option<u64>,
    #[serde(default)]
    pub runs: Vec<AutomationRun>,
}

impl AutomationRule {
    /// Returns the unix timestamp in milliseconds when this rule is next due to execute.
    /// Returns `None` when the rule is paused or has a `Manual` schedule.
    /// Enabled recurring rules that have never run return `Some(0)` so they are immediately due.
    pub fn next_run_ms(&self) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        let interval = self.schedule.interval_ms()?;
        Some(match self.last_run_ms {
            Some(last) => last.saturating_add(interval),
            None => 0,
        })
    }

    /// Returns `true` when the rule is enabled, has a recurring schedule, and is due at `now_ms`.
    pub fn is_due(&self, now_ms: u64) -> bool {
        self.next_run_ms().is_some_and(|next| now_ms >= next)
    }

    /// Human-readable countdown or state label for UI badges (e.g. `"Due now"`, `"In 12m"`, `"Paused"`, `"Manual"`).
    pub fn next_run_label(&self, now_ms: u64) -> String {
        if !self.enabled {
            return "Paused".to_string();
        }
        let Some(next_ms) = self.next_run_ms() else {
            return "Manual".to_string();
        };
        if now_ms >= next_ms {
            return "Due now".to_string();
        }
        format_countdown(next_ms.saturating_sub(now_ms))
    }

    /// Appends a bounded run history entry and updates `last_run_ms`.
    pub fn record_run(
        &mut self,
        started_ms: u64,
        status: impl Into<String>,
        summary: impl Into<String>,
        max_runs: usize,
    ) {
        self.last_run_ms = Some(started_ms);
        self.runs.push(AutomationRun {
            id: Uuid::new_v4(),
            started_ms,
            status: status.into(),
            summary: summary.into(),
        });
        let cap = max_runs.max(1);
        if self.runs.len() > cap {
            let overflow = self.runs.len() - cap;
            self.runs.drain(0..overflow);
        }
    }
}

fn format_countdown(remaining_ms: u64) -> String {
    let remaining_secs = remaining_ms / 1000;
    if remaining_secs < 60 {
        format!("In {}s", remaining_secs.max(1))
    } else if remaining_secs < 3600 {
        format!("In {}m", remaining_secs / 60)
    } else if remaining_secs < 86_400 {
        let hours = remaining_secs / 3600;
        let mins = (remaining_secs % 3600) / 60;
        if mins == 0 {
            format!("In {hours}h")
        } else {
            format!("In {hours}h {mins}m")
        }
    } else {
        let days = remaining_secs / 86_400;
        let hours = (remaining_secs % 86_400) / 3600;
        if hours == 0 {
            format!("In {days}d")
        } else {
            format!("In {days}d {hours}h")
        }
    }
}

/// Returns the existing rule ID if a starter template with the same name is already installed.
pub fn find_installed_template_id(
    rules: &[AutomationRule],
    template: &AutomationRule,
) -> Option<Uuid> {
    let target = template.name.trim();
    rules
        .iter()
        .find(|rule| rule.name.trim().eq_ignore_ascii_case(target))
        .map(|rule| rule.id)
}

/// Returns `true` when a starter template is already present in the workspace's rule list.
pub fn template_already_installed(rules: &[AutomationRule], template: &AutomationRule) -> bool {
    find_installed_template_id(rules, template).is_some()
}

/// Returns the 5 curated starter automation templates shipped with `term-emu`.
pub fn default_automation_templates() -> Vec<AutomationRule> {
    vec![
        AutomationRule {
            id: Uuid::new_v4(),
            name: "Daily PR Triage".to_string(),
            description: "Review open pull requests, summarize failing CI checks, and prioritize review order.".to_string(),
            schedule: AutomationSchedule::Weekdays,
            prompt: "Inspect open pull requests in this repository, summarize status checks, highlight risky diffs or merge conflicts, and produce a concise review triage checklist.".to_string(),
            backend: AgentBackend::default(),
            enabled: false,
            last_run_ms: None,
            runs: Vec::new(),
        },
        AutomationRule {
            id: Uuid::new_v4(),
            name: "Flaky Test Investigator".to_string(),
            description: "Run the test suite, detect intermittent or slow tests, and diagnose root causes.".to_string(),
            schedule: AutomationSchedule::Daily,
            prompt: "Run the workspace test suite, identify any failing, flaky, or unusually slow tests, analyze likely race conditions or timing assumptions, and propose minimal fixes.".to_string(),
            backend: AgentBackend::default(),
            enabled: false,
            last_run_ms: None,
            runs: Vec::new(),
        },
        AutomationRule {
            id: Uuid::new_v4(),
            name: "Dependency & Security Audit".to_string(),
            description: "Audit lockfiles and manifests for vulnerable, outdated, or duplicated dependencies.".to_string(),
            schedule: AutomationSchedule::Weekly,
            prompt: "Audit project dependencies and lockfiles for known security advisories, major version drift, and redundant crates or packages, then summarize recommended upgrades.".to_string(),
            backend: AgentBackend::default(),
            enabled: false,
            last_run_ms: None,
            runs: Vec::new(),
        },
        AutomationRule {
            id: Uuid::new_v4(),
            name: "Release Notes Drafter".to_string(),
            description: "Synthesize recent git commits and merged PRs into grouped user-facing release notes.".to_string(),
            schedule: AutomationSchedule::Weekly,
            prompt: "Inspect git log since the latest tag or last 7 days, group changes into Features, Fixes, and Internal Improvements, and draft crisp release notes.".to_string(),
            backend: AgentBackend::default(),
            enabled: false,
            last_run_ms: None,
            runs: Vec::new(),
        },
        AutomationRule {
            id: Uuid::new_v4(),
            name: "Clippy & Dead-Code Sweep".to_string(),
            description: "Run clippy and static checks to surface lint warnings, dead code, and cleanup wins.".to_string(),
            schedule: AutomationSchedule::Daily,
            prompt: "Run cargo clippy --workspace --all-targets -- -D warnings (or project linter), report any warnings, dead code, or unwrap hotspots, and suggest clean refactors.".to_string(),
            backend: AgentBackend::default(),
            enabled: false,
            last_run_ms: None,
            runs: Vec::new(),
        },
    ]
}

fn automations_file_path(project_root: &Path) -> PathBuf {
    project_root.join(".term-emu").join("automations.json")
}

/// Loads saved automation rules from `<project>/.term-emu/automations.json`.
/// Returns `Ok(default_automation_templates())` only when the file does not exist yet;
/// surfaces IO and JSON parse errors so corrupt files are not silently overwritten.
pub fn try_load_automations(project_root: &Path) -> Result<Vec<AutomationRule>> {
    let path = automations_file_path(project_root);
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str::<Vec<AutomationRule>>(&raw)
            .with_context(|| format!("failed to parse automations file {}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(default_automation_templates())
        }
        Err(err) => Err(err)
            .with_context(|| format!("failed to read automations file {}", path.display())),
    }
}

/// Loads saved automation rules from `<project>/.term-emu/automations.json`,
/// falling back to `default_automation_templates()` if unavailable.
pub fn load_automations(project_root: &Path) -> Vec<AutomationRule> {
    try_load_automations(project_root).unwrap_or_else(|_| default_automation_templates())
}

/// Persists automation rules atomically to `<project>/.term-emu/automations.json`.
pub fn save_automations(project_root: &Path, rules: &[AutomationRule]) -> Result<()> {
    let path = automations_file_path(project_root);
    let parent = path
        .parent()
        .context("automations file path missing parent directory")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create {}", parent.display()))?;
    let json = serde_json::to_string_pretty(rules)
        .context("failed to serialize automation rules")?;
    let tmp_path = parent.join(format!(".automations.{}.tmp", Uuid::new_v4()));
    fs::write(&tmp_path, json)
        .with_context(|| format!("failed to write {}", tmp_path.display()))?;
    if let Err(err) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err)
            .with_context(|| format!("failed to move automations file to {}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rule(
        schedule: AutomationSchedule,
        enabled: bool,
        last_run_ms: Option<u64>,
    ) -> AutomationRule {
        AutomationRule {
            id: Uuid::new_v4(),
            name: "Sample Automation".to_string(),
            description: "Checks workspace health".to_string(),
            schedule,
            prompt: "Run cargo test".to_string(),
            backend: AgentBackend::default(),
            enabled,
            last_run_ms,
            runs: Vec::new(),
        }
    }

    #[test]
    fn schedule_intervals_match_expected_cadences() {
        assert_eq!(AutomationSchedule::Manual.interval_ms(), None);
        assert_eq!(AutomationSchedule::Hourly.interval_ms(), Some(3_600_000));
        assert_eq!(AutomationSchedule::Daily.interval_ms(), Some(86_400_000));
        assert_eq!(AutomationSchedule::Weekdays.interval_ms(), Some(86_400_000));
        assert_eq!(AutomationSchedule::Weekly.interval_ms(), Some(604_800_000));
    }

    #[test]
    fn next_run_ms_respects_enabled_schedule_and_last_run() {
        let disabled = sample_rule(AutomationSchedule::Hourly, false, Some(10_000));
        assert_eq!(disabled.next_run_ms(), None);

        let manual = sample_rule(AutomationSchedule::Manual, true, Some(10_000));
        assert_eq!(manual.next_run_ms(), None);

        let never_run = sample_rule(AutomationSchedule::Hourly, true, None);
        assert_eq!(never_run.next_run_ms(), Some(0));

        let hourly = sample_rule(AutomationSchedule::Hourly, true, Some(1_000_000));
        assert_eq!(hourly.next_run_ms(), Some(1_000_000 + 3_600_000));

        let saturating = sample_rule(AutomationSchedule::Weekly, true, Some(u64::MAX - 10));
        assert_eq!(saturating.next_run_ms(), Some(u64::MAX));
    }

    #[test]
    fn is_due_evaluates_boundaries_accurately() {
        let base = 1_750_000_000_000u64;
        let hourly_interval = AutomationSchedule::Hourly.interval_ms().unwrap_or(0);

        let disabled = sample_rule(AutomationSchedule::Hourly, false, Some(base));
        assert!(!disabled.is_due(base + hourly_interval + 1));

        let manual = sample_rule(AutomationSchedule::Manual, true, Some(base));
        assert!(!manual.is_due(base + hourly_interval + 1));

        let never_run = sample_rule(AutomationSchedule::Daily, true, None);
        assert!(never_run.is_due(base));

        let hourly = sample_rule(AutomationSchedule::Hourly, true, Some(base));
        assert!(!hourly.is_due(base));
        assert!(!hourly.is_due(base + hourly_interval - 1));
        assert!(hourly.is_due(base + hourly_interval));
        assert!(hourly.is_due(base + hourly_interval + 60_000));
    }

    #[test]
    fn next_run_label_formats_all_states_and_durations() {
        let base = 1_750_000_000_000u64;

        let paused = sample_rule(AutomationSchedule::Hourly, false, Some(base));
        assert_eq!(paused.next_run_label(base), "Paused");

        let paused_manual = sample_rule(AutomationSchedule::Manual, false, None);
        assert_eq!(paused_manual.next_run_label(base), "Paused");

        let manual = sample_rule(AutomationSchedule::Manual, true, None);
        assert_eq!(manual.next_run_label(base), "Manual");

        let due_never_run = sample_rule(AutomationSchedule::Hourly, true, None);
        assert_eq!(due_never_run.next_run_label(base), "Due now");

        let hourly = sample_rule(AutomationSchedule::Hourly, true, Some(base));
        assert_eq!(hourly.next_run_label(base + 3_600_000), "Due now");
        assert_eq!(hourly.next_run_label(base + 3_600_000 - 30_000), "In 30s");
        assert_eq!(
            hourly.next_run_label(base + 3_600_000 - 12 * 60_000),
            "In 12m"
        );

        let daily = sample_rule(AutomationSchedule::Daily, true, Some(base));
        assert_eq!(
            daily.next_run_label(base + 86_400_000 - 2 * 3_600_000),
            "In 2h"
        );
        assert_eq!(
            daily.next_run_label(base + 86_400_000 - (2 * 3_600_000 + 15 * 60_000)),
            "In 2h 15m"
        );

        let weekly = sample_rule(AutomationSchedule::Weekly, true, Some(base));
        assert_eq!(
            weekly.next_run_label(base + 604_800_000 - 3 * 86_400_000),
            "In 3d"
        );
        assert_eq!(
            weekly.next_run_label(base + 604_800_000 - (86_400_000 + 4 * 3_600_000)),
            "In 1d 4h"
        );
    }

    #[test]
    fn record_run_updates_last_run_and_caps_history() {
        let mut rule = sample_rule(AutomationSchedule::Manual, true, None);
        for i in 1..=5u64 {
            rule.record_run(i * 1000, "dispatched", format!("run {i}"), 3);
        }
        assert_eq!(rule.last_run_ms, Some(5000));
        assert_eq!(rule.runs.len(), 3);
        assert_eq!(rule.runs[0].summary, "run 3");
        assert_eq!(rule.runs[2].summary, "run 5");
    }

    #[test]
    fn template_deduplication_matches_trimmed_case_insensitive_name() {
        let templates = default_automation_templates();
        let mut installed = vec![templates[0].clone()];
        installed[0].name = "  daily pr triage ".to_string();

        assert!(template_already_installed(&installed, &templates[0]));
        assert!(!template_already_installed(&installed, &templates[1]));
        assert_eq!(
            find_installed_template_id(&installed, &templates[0]),
            Some(installed[0].id)
        );
    }
}
