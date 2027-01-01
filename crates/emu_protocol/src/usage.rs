//! Canonical token usage & cost telemetry records shared between `emu_core`'s SQLite WAL
//! database (`~/.emu/emu.db`) and `term_core`'s `UsageInsights` aggregator.

use serde::{Deserialize, Serialize};

/// One LLM completion usage record persisted in SQLite and streamed over `_emu/usage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageEventRecord {
    pub id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// Days since Unix epoch (UTC), matching `term_core::omp_usage::OmpUsageEvent.day_epoch`.
    pub day_epoch: i64,
    pub created_ms: u64,
    pub project_key: String,
    pub project_label: String,
    pub provider: String,
    pub model: String,
    #[serde(default = "default_role_name")]
    pub role: String,
    #[serde(default = "default_harness_name")]
    pub harness: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
}

fn default_role_name() -> String {
    "default".to_string()
}

fn default_harness_name() -> String {
    "emu".to_string()
}

/// Live step + cumulative token breakdown streamed over `_emu/usage`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailedUsageBreakdown {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub context_tokens: u64,
    pub context_window: u64,
    pub cost_usd: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

impl DetailedUsageBreakdown {
    pub fn accumulate(&mut self, delta: &DetailedUsageBreakdown) {
        self.input_tokens = self.input_tokens.saturating_add(delta.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(delta.output_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(delta.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(delta.cache_write_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(delta.reasoning_tokens);
        self.total_tokens = self.total_tokens.saturating_add(delta.total_tokens);
        if delta.context_tokens > 0 {
            self.context_tokens = delta.context_tokens;
        }
        if delta.context_window > 0 {
            self.context_window = delta.context_window;
        }
        self.cost_usd += delta.cost_usd;
        if delta.provider.is_some() {
            self.provider = delta.provider.clone();
        }
        if delta.model.is_some() {
            self.model = delta.model.clone();
        }
        if delta.role.is_some() {
            self.role = delta.role.clone();
        }
    }
}
