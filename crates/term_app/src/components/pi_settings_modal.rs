use crate::components::text_area::{SubmitMode, TextArea};
use crate::components::text_input::TextInput;
use crate::theme::px;
use bezel::icons::{self as bicons, glyph};
use bezel::theme::Theme as BezelTheme;
use bezel::ui::popover;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, BoxShadow, ClickEvent, ElementId, Entity, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, hsla, point, relative,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use term_core::{
    AgentBackend, AgentHarnessSettings, AppSettings,
    DEFAULT_EMU_SYSTEM_PROMPT, EMU_TOOL_PROMPT_DEFAULTS, EmuToolPromptSpec, PiCustomProviderEntry,
    PiDoubleEscapeAction, PiProviderKind, PiProviderStatusSnapshot, PiQueueMode, PiQuietStartup,
    PiResourceDiscovery, PiSettings, PiSettingsCategory, PiThinkingLevel, PiTransport,
    global_pi_auth_path, global_pi_models_path, inspect_pi_providers_status, is_omp_binary,
    list_pi_custom_providers, remove_pi_auth_credential, remove_pi_custom_provider,
    resolve_agent_binary_with_config, save_pi_auth_api_key, save_pi_provider_base_url,
    upsert_pi_custom_provider,
};

#[derive(Debug, Clone)]
pub enum PiProviderModalAction {
    LaunchProviderLogin {
        provider_id: String,
        label: String,
        command: String,
    },
    RefreshModels,
}

type MutateFn = Rc<dyn Fn(Box<dyn FnOnce(&mut PiSettings)>, &mut Window, &mut App)>;
type OpenFileFn = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;
type ProviderActionFn = Rc<dyn Fn(PiProviderModalAction, &mut Window, &mut App)>;
type UiChangeFn = Rc<dyn Fn(&mut Window, &mut App)>;

// ---------------------------------------------------------------------------
// Transient Settings UI State (Dropdowns & Inline Text Editors)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ModalUiState {
    open_dropdown: Option<String>,
    editing_text: Option<(String, Entity<TextInput>)>,
    editing_multiline: Option<(String, Entity<TextArea>)>,
    expanded_system_prompt: bool,
    adding_package: Option<Entity<TextInput>>,
    expanded_providers: HashSet<String>,
    provider_notice: Option<(bool, String)>,
}

thread_local! {
    static MODAL_UI_STATE: RefCell<HashMap<u64, ModalUiState>> = RefCell::new(HashMap::new());
}

/// Closes any open dropdown menu or cancels an active inline text edit for `pane_key`.
/// Returns `true` if any transient UI state was open and cleared.
pub fn close_pi_settings_transient_ui(pane_key: u64) -> bool {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let Some(state) = map.get_mut(&pane_key) else {
            return false;
        };
        let had_any = state.open_dropdown.is_some()
            || state.editing_text.is_some()
            || state.editing_multiline.is_some()
            || state.adding_package.is_some();
        state.open_dropdown = None;
        state.editing_text = None;
        state.editing_multiline = None;
        state.adding_package = None;
        had_any
    })
}

/// Clears all transient UI state tracked for `pane_key` (e.g. on Studio close or context switch).
pub fn reset_pi_settings_transient_ui(pane_key: u64) {
    MODAL_UI_STATE.with(|map| {
        map.borrow_mut().remove(&pane_key);
    });
}

fn open_dropdown_id(pane_key: u64) -> Option<String> {
    MODAL_UI_STATE.with(|map| {
        map.borrow()
            .get(&pane_key)
            .and_then(|s| s.open_dropdown.clone())
    })
}

fn toggle_dropdown_for_pane(pane_key: u64, id: String) -> bool {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(pane_key).or_default();
        state.editing_text = None;
        state.editing_multiline = None;
        state.adding_package = None;
        if state.open_dropdown.as_deref() == Some(id.as_str()) {
            state.open_dropdown = None;
            false
        } else {
            state.open_dropdown = Some(id);
            true
        }
    })
}

fn close_dropdown_for_pane(pane_key: u64) -> bool {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let Some(state) = map.get_mut(&pane_key) else {
            return false;
        };
        state.open_dropdown.take().is_some()
    })
}

fn editing_text_input(pane_key: u64, id: &str) -> Option<Entity<TextInput>> {
    MODAL_UI_STATE.with(|map| {
        map.borrow().get(&pane_key).and_then(|s| {
            s.editing_text
                .as_ref()
                .filter(|(active_id, _)| active_id == id)
                .map(|(_, input)| input.clone())
        })
    })
}

fn start_editing_text(pane_key: u64, id: String, input: Entity<TextInput>) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(pane_key).or_default();
        state.open_dropdown = None;
        state.editing_multiline = None;
        state.adding_package = None;
        state.editing_text = Some((id, input));
    });
}

fn stop_editing_text(pane_key: u64, id: &str) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        if let Some(state) = map.get_mut(&pane_key)
            && state
                .editing_text
                .as_ref()
                .is_some_and(|(active_id, _)| active_id == id)
        {
            state.editing_text = None;
        }
    });
}

fn editing_multiline_area(pane_key: u64, id: &str) -> Option<Entity<TextArea>> {
    MODAL_UI_STATE.with(|map| {
        map.borrow().get(&pane_key).and_then(|s| {
            s.editing_multiline
                .as_ref()
                .filter(|(active_id, _)| active_id == id)
                .map(|(_, area)| area.clone())
        })
    })
}

fn start_editing_multiline(pane_key: u64, id: String, area: Entity<TextArea>) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(pane_key).or_default();
        state.open_dropdown = None;
        state.editing_text = None;
        state.adding_package = None;
        state.editing_multiline = Some((id, area));
    });
}

fn stop_editing_multiline(pane_key: u64, id: &str) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        if let Some(state) = map.get_mut(&pane_key)
            && state
                .editing_multiline
                .as_ref()
                .is_some_and(|(active_id, _)| active_id == id)
        {
            state.editing_multiline = None;
        }
    });
}

fn is_system_prompt_expanded(pane_key: u64) -> bool {
    MODAL_UI_STATE.with(|map| {
        map.borrow()
            .get(&pane_key)
            .is_some_and(|s| s.expanded_system_prompt)
    })
}

fn toggle_system_prompt_expanded(pane_key: u64) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(pane_key).or_default();
        state.expanded_system_prompt = !state.expanded_system_prompt;
    });
}

fn adding_package_input(pane_key: u64) -> Option<Entity<TextInput>> {
    MODAL_UI_STATE.with(|map| {
        map.borrow()
            .get(&pane_key)
            .and_then(|s| s.adding_package.clone())
    })
}

fn start_adding_package(pane_key: u64, input: Entity<TextInput>) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(pane_key).or_default();
        state.open_dropdown = None;
        state.editing_text = None;
        state.editing_multiline = None;
        state.adding_package = Some(input);
    });
}

fn stop_adding_package(pane_key: u64) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        if let Some(state) = map.get_mut(&pane_key) {
            state.adding_package = None;
        }
    });
}

fn is_provider_expanded(pane_key: u64, provider_id: &str) -> bool {
    MODAL_UI_STATE.with(|map| {
        map.borrow()
            .get(&pane_key)
            .is_some_and(|s| s.expanded_providers.contains(provider_id))
    })
}

fn toggle_provider_expanded(pane_key: u64, provider_id: &str) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        let state = map.entry(pane_key).or_default();
        if !state.expanded_providers.remove(provider_id) {
            state.expanded_providers.insert(provider_id.to_string());
        }
    });
}

fn expand_provider(pane_key: u64, provider_id: &str) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        map.entry(pane_key)
            .or_default()
            .expanded_providers
            .insert(provider_id.to_string());
    });
}

fn provider_notice_for_pane(pane_key: u64) -> Option<(bool, String)> {
    MODAL_UI_STATE.with(|map| {
        map.borrow()
            .get(&pane_key)
            .and_then(|s| s.provider_notice.clone())
    })
}

fn set_provider_notice(pane_key: u64, is_error: bool, message: impl Into<String>) {
    MODAL_UI_STATE.with(|map| {
        let mut map = map.borrow_mut();
        map.entry(pane_key).or_default().provider_notice = Some((is_error, message.into()));
    });
}

fn build_provider_login_command(provider_id: &str, config: &AgentHarnessSettings) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    if provider_id == "google-vertex" {
        return "gcloud auth application-default login".to_string();
    }
    let bin = resolve_agent_binary_with_config(AgentBackend::Emu, config)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "pi".to_string());
    if is_omp_binary(Path::new(&bin)) {
        format!("{} login {}", quote(&bin), quote(provider_id))
    } else {
        format!("{} auth login {}", quote(&bin), quote(provider_id))
    }
}

// ---------------------------------------------------------------------------
// Option catalogs
// ---------------------------------------------------------------------------

const DARK_THEMES: &[&str] = &[
    "titanium",
    "charcoal",
    "tokyo-night",
    "catppuccin-mocha",
    "rose-pine",
    "nord",
    "gruvbox-dark",
    "dracula",
    "dark",
];
const LIGHT_THEMES: &[&str] = &[
    "light",
    "catppuccin-latte",
    "rose-pine-dawn",
    "nord-light",
    "solarized-light",
    "github-light",
];
const SYMBOL_PRESETS: &[&str] = &["Unicode", "Nerd Font", "ASCII", "Minimal"];
const COMPOSER_SHAPES: &[&str] = &[
    "Status Band (Default)",
    "Floating Pill",
    "Minimal Bar",
    "Bordered Box",
];
const STATUS_LINE_PRESETS: &[&str] = &["Default", "Compact", "Detailed", "Minimal", "Powerline"];
const STATUS_LINE_SEPARATORS: &[&str] = &[
    "Thin chevron",
    "Dot",
    "Pipe",
    "Slash",
    "Powerline",
    "None",
];
const CONTEXT_REACTIVE_MODES: &[&str] = &["Embedded", "Top Bar", "Meter Only", "Off"];
const THINKING_CEILINGS: &[&str] = &["minimal", "low", "medium", "high", "xhigh", "max"];
const SERVICE_TIER_OPENAI: &[&str] = &[
    "None",
    "Auto",
    "Default",
    "Flex",
    "Scale",
    "Priority",
    "Ultrafast",
];
const SERVICE_TIER_ANTHROPIC: &[&str] = &["None", "Priority"];
const SERVICE_TIER_GOOGLE: &[&str] = &["None", "Flex", "Priority"];
const SERVICE_TIER_SUBAGENT: &[&str] = &[
    "Inherit",
    "None",
    "Auto",
    "Default",
    "Flex",
    "Scale",
    "Priority",
    "Ultrafast",
];
const PERSONALITIES: &[&str] = &["Default", "Concise", "Direct", "Mentor", "Pragmatic"];
const SESSION_TREE_FILTERS: &[&str] = &["default", "no-tools", "user-only", "labeled-only", "all"];
const TOOL_APPROVALS: &[&str] = &["Always ask", "Ask and remember", "Write", "Yolo"];
const MEMORY_BACKENDS: &[&str] = &["Markdown Graph", "Local SQLite", "Off"];
const EDIT_MODES: &[&str] = &["hashline", "replace", "patch", "apply_patch", "magic", "none"];
const TASK_RECURSION_MODES: &[&str] = &["Single", "Double", "Triple", "Unlimited"];
const CACHE_WARMING_MODES: &[&str] = &["Off", "Idle", "Streaming"];

// Discrete numeric step tables
const TOP_K_STEPS: &[u32] = &[1, 5, 10, 20, 40, 50, 80, 100, 200];
const RETRY_DELAY_MS_STEPS: &[u64] = &[250, 500, 1_000, 2_000, 3_000, 5_000, 10_000, 30_000];
const PROVIDER_RETRY_DELAY_MS_STEPS: &[u64] = &[5_000, 15_000, 30_000, 60_000, 120_000, 300_000];
const ASK_TIMEOUT_STEPS: &[u32] = &[0, 15, 30, 60, 120, 300];
const COMPACT_PCT_STEPS: &[u8] = &[0, 15, 20, 25, 30, 35, 40, 50, 60, 70, 80, 90, 95];
const INITIAL_COMPACT_TOKEN_LIMIT: u32 = 272_000;
const RESERVE_TOKEN_STEPS: &[u64] = &[
    4_096, 8_192, 12_288, 16_384, 24_576, 32_768, 49_152, 65_536, 100_000,
];
const KEEP_RECENT_STEPS: &[u64] = &[
    4_096, 8_192, 12_000, 20_000, 32_000, 48_000, 64_000, 100_000,
];
const READ_LIMIT_STEPS: &[u32] = &[100, 200, 300, 500, 800, 1_000, 2_000];
const TODO_CLEAR_MINS_STEPS: &[u16] = &[0, 1, 2, 5, 10, 30, 60];
const ARTIFACT_SPILL_KB_STEPS: &[u32] = &[0, 10, 25, 50, 100, 250, 500, 1_000];
const ARTIFACT_SLICE_KB_STEPS: &[u32] = &[5, 10, 20, 50, 100, 250];
const OUTPUT_COL_CAP_STEPS: &[u32] = &[0, 120, 256, 512, 768, 1_024, 2_048, 4_096];
const ARTIFACT_LINES_STEPS: &[u32] = &[100, 250, 500, 1_000, 2_000, 5_000];
const ARTIFACT_MB_STEPS: &[u32] = &[2, 4, 8, 16, 32, 64, 128];
const MAX_TOOL_TIMEOUT_STEPS: &[u32] = &[0, 30, 60, 120, 300, 600, 1_800];
const CONCURRENT_TASK_STEPS: &[u16] = &[1, 2, 4, 8, 16, 32, 64];
const SUBAGENT_RUNTIME_STEPS: &[u32] = &[0, 60, 120, 300, 600, 1_200, 3_600];
const REQUEST_BUDGET_STEPS: &[u16] = &[0, 25, 50, 100, 150, 200, 300, 500, 1_000];
const STREAM_IDLE_TIMEOUT_STEPS: &[i32] = &[-1, 0, 15, 30, 60, 120, 180, 300];

// ---------------------------------------------------------------------------
// Pure Helpers (Tested)
// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) fn cycle_str_option(current: &str, options: &[&'static str]) -> &'static str {
    if options.is_empty() {
        return "";
    }
    let idx = options
        .iter()
        .position(|&opt| opt == current)
        .or_else(|| options.iter().position(|&opt| opt.eq_ignore_ascii_case(current)));
    match idx {
        Some(i) => options[(i + 1) % options.len()],
        None => options[0],
    }
}

pub(crate) fn discrete_step_bounds<T: Copy + Ord>(current: T, steps: &[T]) -> (bool, bool) {
    let can_dec = steps.first().is_some_and(|&min| current > min);
    let can_inc = steps.last().is_some_and(|&max| current < max);
    (can_dec, can_inc)
}

pub(crate) fn discrete_prev<T: Copy + Ord>(current: T, steps: &[T]) -> T {
    steps
        .iter()
        .copied()
        .rev()
        .find(|&v| v < current)
        .or_else(|| steps.first().copied())
        .unwrap_or(current)
}

pub(crate) fn discrete_next<T: Copy + Ord>(current: T, steps: &[T]) -> T {
    steps
        .iter()
        .copied()
        .find(|&v| v > current)
        .or_else(|| steps.last().copied())
        .unwrap_or(current)
}

pub(crate) fn round_f32_2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

pub(crate) fn step_optional_f32(
    current: Option<f32>,
    min: f32,
    max: f32,
    step: f32,
    seed: f32,
) -> (bool, bool, Option<f32>, Option<f32>) {
    match current {
        None => (false, true, None, Some(round_f32_2(seed.clamp(min, max)))),
        Some(v) => {
            let dec = if v - step < min - 0.001 {
                None
            } else {
                Some(round_f32_2((v - step).clamp(min, max)))
            };
            let can_inc = v < max - 0.001;
            let inc = Some(round_f32_2((v + step).clamp(min, max)));
            (true, can_inc, dec, inc)
        }
    }
}

pub(crate) fn step_optional_u32(
    current: Option<u32>,
    steps: &[u32],
) -> (bool, bool, Option<u32>, Option<u32>) {
    match current {
        None => (false, !steps.is_empty(), None, steps.first().copied()),
        Some(v) => {
            let dec = steps.iter().copied().rev().find(|&s| s < v);
            let can_inc = steps.last().is_some_and(|&max| v < max);
            let inc = Some(discrete_next(v, steps));
            (true, can_inc, dec, inc)
        }
    }
}

pub(crate) fn matches_search_query(
    query: &str,
    category_label: &str,
    section_title: &str,
    title: &str,
    description: &str,
) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {}",
        category_label.to_ascii_lowercase(),
        section_title.to_ascii_lowercase(),
        title.to_ascii_lowercase(),
        description.to_ascii_lowercase()
    );
    trimmed
        .split_whitespace()
        .all(|token| haystack.contains(&token.to_ascii_lowercase()))
}

fn status_separator_glyph(preset: &str) -> &'static str {
    match preset {
        "Thin chevron" => "›",
        "Dot" => "·",
        "Pipe" => "|",
        "Slash" => "/",
        "Powerline" => "▸",
        "None" => " ",
        _ => "·",
    }
}

fn format_compact_tokens_u64(tokens: u64) -> String {
    if tokens >= 1_000 {
        if tokens.is_multiple_of(1_000) {
            format!("{}K", tokens / 1_000)
        } else {
            format!("{:.1}K", tokens as f64 / 1_000.0)
        }
    } else {
        tokens.to_string()
    }
}

fn format_tokens_human_u64(tokens: u64) -> String {
    format!("{} tokens", format_compact_tokens_u64(tokens))
}

fn compaction_unit(pi: &PiSettings) -> &'static str {
    if pi.context.compaction_token_limit > 0 {
        "tokens"
    } else {
        "percent"
    }
}

fn set_compaction_unit(pi: &mut PiSettings, unit: &str) {
    // A fixed limit takes precedence; keep the percentage for switching back.
    let limit = &mut pi.context.compaction_token_limit;
    match unit {
        "tokens" if *limit == 0 => *limit = INITIAL_COMPACT_TOKEN_LIMIT,
        "percent" => *limit = 0,
        _ => {}
    }
}

fn parse_compaction_tokens(value: &str) -> Option<u32> {
    let value = value.trim();
    if value.contains(',') {
        let mut groups = value.split(',');
        if !(1..=3).contains(&groups.next()?.len()) || groups.any(|g| g.len() != 3) {
            return None;
        }
    }
    value
        .replace(',', "")
        .parse::<u32>()
        .ok()
        .filter(|&n| n > 0)
}

fn format_count_unit(count: u64, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

fn format_i32_unit_or_auto(value: i32, unit: &str) -> String {
    if value < 0 {
        "Auto".to_string()
    } else {
        format!("{value} {unit}")
    }
}

fn format_u32_secs_or_unlimited(secs: u32, zero_label: &str) -> String {
    if secs == 0 {
        zero_label.to_string()
    } else if secs >= 60 && secs.is_multiple_of(60) {
        format_count_unit(u64::from(secs / 60), "minute", "minutes")
    } else {
        format_count_unit(u64::from(secs), "second", "seconds")
    }
}

fn format_u16_mins_or_off(mins: u16, zero_label: &str) -> String {
    if mins == 0 {
        zero_label.to_string()
    } else {
        format_count_unit(u64::from(mins), "minute", "minutes")
    }
}

fn f32_modified(a: f32, b: f32) -> bool {
    (a - b).abs() > 0.001
}

fn opt_f32_modified(a: Option<f32>, b: Option<f32>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => f32_modified(x, y),
        (None, None) => false,
        _ => true,
    }
}

fn resolve_static_option(target: &str, options: &'static [&'static str]) -> &'static str {
    options
        .iter()
        .copied()
        .find(|opt| *opt == target)
        .or_else(|| {
            options
                .iter()
                .copied()
                .find(|opt| opt.eq_ignore_ascii_case(target))
        })
        .or_else(|| options.first().copied())
        .unwrap_or("")
}

fn resolve_segmented_option(
    target: &str,
    options: &'static [(&'static str, &'static str)],
) -> &'static str {
    options
        .iter()
        .find(|(v, _)| *v == target)
        .or_else(|| options.iter().find(|(v, _)| v.eq_ignore_ascii_case(target)))
        .or_else(|| options.first())
        .map(|(v, _)| *v)
        .unwrap_or("")
}

#[cfg(test)]
fn compaction_method_subtitle(id: &str) -> &'static str {
    match id {
        "server_compaction" => {
            "Use provider-native server compaction (OpenAI Responses compact, Anthropic compaction beta) when supported"
        }
        "snapcompact" => {
            "Archive history onto dense bitmap images the active vision model reads back; no LLM call"
        }
        "handoff" => {
            "Generate a handoff document and continue from it as the compaction summary"
        }
        "shake" => "Drop recoverable heavy content in place without an LLM call",
        "soft_compaction" => {
            "Summarize in place with a compaction model without using server compaction"
        }
        _ => "Automatic context compaction strategy",
    }
}

fn has_modified_section(pi: &PiSettings, category: PiSettingsCategory, defaults: &PiSettings) -> bool {
    // The richer Studio controls own these shared settings and their resets.
    let studio_changes = match category {
        PiSettingsCategory::Appearance => {
            usize::from(pi.appearance.tight_layout != defaults.appearance.tight_layout)
                + usize::from(
                    pi.appearance.hide_tool_activity != defaults.appearance.hide_tool_activity,
                )
        }
        PiSettingsCategory::Model => {
            usize::from(pi.hide_thinking_block != defaults.hide_thinking_block)
                + usize::from(pi.model.expand_thinking_blocks != defaults.model.expand_thinking_blocks)
        }
        PiSettingsCategory::Providers => usize::from(pi.sync_to_pi_json != defaults.sync_to_pi_json),
        _ => 0,
    };
    pi.modified_count_for_category(category) > studio_changes
}

pub(crate) fn reset_category_to_default(s: &mut PiSettings, cat: PiSettingsCategory) {
    let mut def = PiSettings::default();
    match cat {
        PiSettingsCategory::Appearance => {
            def.appearance.tight_layout = s.appearance.tight_layout;
            def.appearance.hide_tool_activity = s.appearance.hide_tool_activity;
            s.appearance = def.appearance;
            s.theme = def.theme;
        }
        PiSettingsCategory::Model => {
            def.model.expand_thinking_blocks = s.model.expand_thinking_blocks;
            s.model = def.model;
            s.default_provider = def.default_provider;
            s.default_model = def.default_model;
            s.default_thinking_level = def.default_thinking_level;
            s.retry = def.retry;
        }
        PiSettingsCategory::Interaction => {
            s.interaction = def.interaction;
            s.steering_mode = def.steering_mode;
            s.follow_up_mode = def.follow_up_mode;
            s.quiet_startup = def.quiet_startup;
            s.double_escape_action = def.double_escape_action;
        }
        PiSettingsCategory::Context => {
            s.context = def.context;
            s.compaction = def.compaction;
        }
        PiSettingsCategory::Memory => {
            s.memory = def.memory;
        }
        PiSettingsCategory::Files => {
            s.files = def.files;
        }
        PiSettingsCategory::Shell => {
            s.shell = def.shell;
            s.shell_path = def.shell_path;
        }
        PiSettingsCategory::Tools => {
            s.tools = def.tools;
        }
        PiSettingsCategory::Tasks => {
            s.tasks = def.tasks;
        }
        PiSettingsCategory::Providers => {
            s.providers = def.providers;
            s.transport = def.transport;
        }
        PiSettingsCategory::InstalledPlugins => {
            s.packages = def.packages;
            s.disabled_packages = def.disabled_packages;
            s.extensions = def.extensions;
            s.skills = def.skills;
            s.prompts = def.prompts;
        }
    }
}

fn section_card_bg(bt: &BezelTheme) -> Hsla {
    if bt.appearance.is_dark() {
        bt.bg
    } else {
        bt.surface_card
    }
}

fn nested_card_bg(bt: &BezelTheme) -> Hsla {
    if bt.appearance.is_dark() {
        bt.surface.opacity(0.60)
    } else {
        bt.surface
    }
}

fn control_pill_bg(bt: &BezelTheme) -> Hsla {
    if bt.appearance.is_dark() {
        bt.surface
    } else {
        bt.surface_raised
    }
}

fn segment_active_bg(bt: &BezelTheme) -> Hsla {
    if bt.appearance.is_dark() {
        bt.surface_raised
    } else {
        bt.surface_card
    }
}

fn shorten_path_label(path: &Path) -> String {
    let raw = path.display().to_string();
    if let Some(home) = dirs::home_dir() {
        let home_str = home.display().to_string();
        if let Some(rest) = raw.strip_prefix(&home_str) {
            return format!("~{rest}");
        }
    }
    raw
}

// ---------------------------------------------------------------------------
// Settings Studio entry point
// ---------------------------------------------------------------------------

/// Builds one Emu preference page, or matching sections across all Emu pages.
/// The result count excludes UI chrome and previews.
#[allow(clippy::too_many_arguments)]
pub fn render_pi_settings_sections(
    pane_key: u64,
    active_category: PiSettingsCategory,
    search_query: &str,
    app_settings: &AppSettings,
    pi: &PiSettings,
    resources: &PiResourceDiscovery,
    cwd_label: &str,
    branch_label: Option<&str>,
    bt: &BezelTheme,
    on_mutate_pi: impl Fn(Box<dyn FnOnce(&mut PiSettings)>, &mut Window, &mut App) + 'static,
    on_open_file: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
    on_provider_action: impl Fn(PiProviderModalAction, &mut Window, &mut App) + 'static,
    on_ui_change: impl Fn(&mut Window, &mut App) + 'static,
) -> (Vec<AnyElement>, usize) {
    let open_dropdown = open_dropdown_id(pane_key);
    let ctx = RenderCtx {
        pane_key,
        query: search_query.trim(),
        open_dropdown: open_dropdown.as_deref(),
        bt,
        app_settings,
        mutate: Rc::new(on_mutate_pi),
        open_file: Rc::new(on_open_file),
        provider_action: Rc::new(on_provider_action),
        notify_ui: Rc::new(on_ui_change),
    };
    let defaults = PiSettings::default();
    let build_sections = |category, prefix_category| {
        build_category_sections(
            &ctx,
            category,
            pi,
            &defaults,
            resources,
            cwd_label,
            branch_label,
            prefix_category,
        )
    };

    if ctx.query.is_empty() {
        let (mut sections, hits) = build_sections(active_category, false);
        if has_modified_section(pi, active_category, &defaults) {
            let mutate = ctx.mutate.clone();
            let hover_bg = bt.element_hover;
            sections.insert(
                0,
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .id(("pi-settings-reset-section", pane_key))
                            .h(px(28.0))
                            .px(px(9.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(bt.border_faint)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text_muted)
                            .on_click(move |_, window, cx| {
                                reset_pi_settings_transient_ui(pane_key);
                                mutate(
                                    Box::new(move |s| reset_category_to_default(s, active_category)),
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            })
                            .child(bicons::icon(glyph::RotateCcw).size(px(11.5)))
                            .child("Reset section"),
                    )
                    .into_any_element(),
            );
        }
        (sections, hits)
    } else {
        let mut sections = Vec::new();
        let mut hits = 0;
        for &category in PiSettingsCategory::ALL {
            let (matching_sections, matching_rows) = build_sections(category, true);
            sections.extend(matching_sections);
            hits += matching_rows;
        }
        (sections, hits)
    }
}

// ---------------------------------------------------------------------------
// Core Reusable Tern Control Primitives
// ---------------------------------------------------------------------------

fn pi_section(title: impl Into<SharedString>, rows: Vec<AnyElement>, bt: &BezelTheme) -> AnyElement {
    let mut card = div()
        .w_full()
        .rounded(px(10.0))
        .bg(section_card_bg(bt))
        .border_1()
        .border_color(bt.border.opacity(0.65))
        .overflow_hidden()
        .flex()
        .flex_col();

    let total = rows.len();
    for (idx, row) in rows.into_iter().enumerate() {
        card = card.child(row);
        if idx + 1 < total {
            card = card.child(div().w_full().h(px(1.0)).bg(bt.border_faint));
        }
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .px(px(2.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_muted)
                .child(title.into()),
        )
        .child(card)
        .into_any_element()
}

fn row_label_block(
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    modified: bool,
    warning_note: Option<&'static str>,
    bt: &BezelTheme,
) -> AnyElement {
    let mut col = div()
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
                .when(modified, |el| {
                    el.child(
                        div()
                            .size(px(6.0))
                            .flex_none()
                            .rounded_full()
                            .bg(bt.accent),
                    )
                })
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child(title.into()),
                ),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(bt.text_muted)
                .child(desc.into()),
        );

    if let Some(note) = warning_note {
        col = col.child(
            div()
                .mt(px(4.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(bt.warning_muted)
                .border_1()
                .border_color(bt.warning.opacity(0.32))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    bicons::icon(glyph::TriangleAlert)
                        .size(px(11.5))
                        .text_color(bt.warning),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.warning)
                        .child(note),
                ),
        );
    }

    col.into_any_element()
}

fn pi_reset_btn(
    id: impl Into<ElementId>,
    bt: &BezelTheme,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    div()
        .id(id)
        .flex_none()
        .h(px(26.0))
        .px(px(7.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .justify_center()
        .on_click(move |ev, window, cx| {
            on_reset(ev, window, cx);
            window.refresh();
            cx.stop_propagation();
        })
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_muted)
                .child("Reset"),
        )
        .into_any_element()
}

fn pi_switch_pill(
    id: impl Into<ElementId>,
    checked: bool,
    bt: &BezelTheme,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let track_bg = if checked { bt.accent } else { bt.ink(0.16) };
    let thumb_left = if checked { 18.0 } else { 2.0 };
    let thumb_shadow = BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.25),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(2.0),
        spread_radius: px(0.0),
        inset: false,
    };

    div()
        .id(id)
        .flex_none()
        .w(px(36.0))
        .h(px(20.0))
        .rounded_full()
        .bg(track_bg)
        .relative()
        .cursor_pointer()
        .on_click(move |ev, window, cx| {
            on_toggle(ev, window, cx);
            cx.stop_propagation();
        })
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(thumb_left))
                .size(px(16.0))
                .rounded_full()
                .bg(gpui::white())
                .shadow(vec![thumb_shadow]),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn pi_toggle_row(
    id_prefix: SharedString,
    pane_key: u64,
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    checked: bool,
    modified: bool,
    bt: &BezelTheme,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    pi_toggle_row_with_note(
        id_prefix, pane_key, title, desc, checked, modified, None, bt, on_toggle, on_reset,
    )
}

#[allow(clippy::too_many_arguments)]
fn pi_toggle_row_with_note(
    id_prefix: SharedString,
    pane_key: u64,
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    checked: bool,
    modified: bool,
    warning_note: Option<&'static str>,
    bt: &BezelTheme,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let switch_id = SharedString::from(format!("{id_prefix}-{pane_key}"));
    let reset_id = SharedString::from(format!("{id_prefix}-reset-{pane_key}"));

    div()
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(row_label_block(title, desc, modified, warning_note, bt))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(modified, |el| el.child(pi_reset_btn(reset_id, bt, on_reset)))
                .child(pi_switch_pill(switch_id, checked, bt, on_toggle)),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn pi_dropdown_row(
    dropdown_key: String,
    pane_key: u64,
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    value_label: impl Into<SharedString>,
    options: &[(&'static str, &'static str)],
    selected_value: &str,
    modified: bool,
    is_open: bool,
    bt: &BezelTheme,
    notify_ui: UiChangeFn,
    on_select: impl Fn(&'static str, &mut Window, &mut App) + Clone + 'static,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let trigger_border = if is_open {
        bt.accent.opacity(0.65)
    } else {
        bt.border.opacity(0.75)
    };
    let toggle_key = dropdown_key.clone();
    let trigger_id = SharedString::from(format!("{dropdown_key}-trigger-{pane_key}"));
    let reset_id = SharedString::from(format!("{dropdown_key}-reset-{pane_key}"));
    let notify_toggle = notify_ui.clone();
    let notify_reset = notify_ui.clone();

    let trigger_btn = div()
        .id(trigger_id)
        .flex_none()
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .bg(control_pill_bg(bt))
        .border_1()
        .border_color(trigger_border)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .gap(px(6.0))
        // Outside-click handlers can run before the trigger's mouse-down handler.
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            if is_open {
                if close_dropdown_for_pane(pane_key) {
                    notify_toggle(window, cx);
                }
            } else {
                toggle_dropdown_for_pane(pane_key, toggle_key.clone());
                notify_toggle(window, cx);
            }
            cx.stop_propagation();
        })
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text)
                .child(value_label.into()),
        )
        .child(
            bicons::icon(if is_open {
                glyph::ChevronUp
            } else {
                glyph::ChevronDown
            })
            .size(px(12.0))
            .text_color(if is_open { bt.accent } else { bt.text_muted }),
        );

    let floating_menu: Option<AnyElement> = is_open.then(|| {
        let active_row_bg = bt.accent.opacity(0.14);
        let mut opt_els = Vec::with_capacity(options.len());
        for (idx, &(opt_val, opt_label)) in options.iter().enumerate() {
            let is_selected = opt_val.eq_ignore_ascii_case(selected_value);
            let cb = on_select.clone();
            let notify_opt = notify_ui.clone();
            opt_els.push(
                div()
                    .id(SharedString::from(format!(
                        "{dropdown_key}-opt-{idx}-{pane_key}"
                    )))
                    .w_full()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .when(is_selected, |el| el.bg(active_row_bg))
                    .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(move |_ev, window, cx| {
                        close_dropdown_for_pane(pane_key);
                        cb(opt_val, window, cx);
                        notify_opt(window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(if is_selected {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_selected { bt.text } else { bt.text_muted })
                            .whitespace_nowrap()
                            .child(opt_label),
                    )
                    .when(is_selected, |el| {
                        el.child(
                            bicons::icon(glyph::Check)
                                .size(px(12.5))
                                .text_color(bt.accent),
                        )
                    }),
            );
        }

        let menu_card = popover::popover_card(bt)
            .id(SharedString::from(format!("{dropdown_key}-menu-{pane_key}")))
            .min_w(px(196.0))
            .max_w(px(300.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_mouse_down_out(move |_, window, cx| {
                if close_dropdown_for_pane(pane_key) {
                    notify_ui(window, cx);
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .children(opt_els);

        popover::anchored_menu_below_end(
            SharedString::from(format!("{dropdown_key}-popover-{pane_key}")),
            menu_card.into_any_element(),
            None,
        )
    });

    div()
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(row_label_block(title, desc, modified, None, bt))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(modified, |el| {
                    let close_key_for_reset = pane_key;
                    let notify_r = notify_reset.clone();
                    el.child(pi_reset_btn(reset_id, bt, move |ev, window, cx| {
                        close_dropdown_for_pane(close_key_for_reset);
                        on_reset(ev, window, cx);
                        notify_r(window, cx);
                    }))
                })
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .child(trigger_btn)
                        .when_some(floating_menu, |el, menu| el.child(menu)),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn pi_segmented_row(
    id_prefix: SharedString,
    pane_key: u64,
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    options: &[(&'static str, &'static str)],
    selected: &str,
    modified: bool,
    bt: &BezelTheme,
    on_select: impl Fn(&'static str, &mut Window, &mut App) + Clone + 'static,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let active_bg = segment_active_bg(bt);
    let active_border = bt.border.opacity(0.75);
    let reset_id = SharedString::from(format!("{id_prefix}-reset-{pane_key}"));

    let mut segs = Vec::with_capacity(options.len());
    for (idx, &(value, label)) in options.iter().enumerate() {
        let is_active = value.eq_ignore_ascii_case(selected);
        let cb = on_select.clone();
        segs.push(
            div()
                .id(SharedString::from(format!("{id_prefix}-seg-{idx}-{pane_key}")))
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .when(is_active, |el| el.bg(active_bg).border_color(active_border))
                .when(!is_active, |el| {
                    el.border_color(gpui::transparent_black())
                        .hover(move |s| s.bg(hover_bg))
                })
                .on_click(move |_ev, window, cx| {
                    cb(value, window, cx);
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(if is_active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_active { bt.text } else { bt.text_muted })
                        .child(label),
                ),
        );
    }

    div()
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(row_label_block(title, desc, modified, None, bt))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(modified, |el| el.child(pi_reset_btn(reset_id, bt, on_reset)))
                .child(
                    div()
                        .flex_none()
                        .p(px(2.0))
                        .rounded(px(8.0))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .children(segs),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn pi_stepper_row(
    id_prefix: SharedString,
    pane_key: u64,
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    label: impl Into<SharedString>,
    can_dec: bool,
    can_inc: bool,
    modified: bool,
    bt: &BezelTheme,
    on_dec: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_inc: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let reset_id = SharedString::from(format!("{id_prefix}-reset-{pane_key}"));

    div()
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(row_label_block(title, desc, modified, None, bt))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(modified, |el| el.child(pi_reset_btn(reset_id, bt, on_reset)))
                .child(
                    div()
                        .flex_none()
                        .h(px(28.0))
                        .px(px(2.0))
                        .rounded(px(8.0))
                        .bg(control_pill_bg(bt))
                        .border_1()
                        .border_color(bt.border.opacity(0.70))
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("{id_prefix}-dec-{pane_key}")))
                                .size(px(24.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_dec, |el| {
                                    el.cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(move |ev, window, cx| {
                                            on_dec(ev, window, cx);
                                            cx.stop_propagation();
                                        })
                                })
                                .child(
                                    bicons::icon(glyph::Minus)
                                        .size(px(11.0))
                                        .text_color(if can_dec {
                                            bt.text_muted
                                        } else {
                                            bt.text_faint.opacity(0.55)
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .min_w(px(68.0))
                                .px(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.5))
                                .font_family(bt.font_mono.clone())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child(label.into()),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("{id_prefix}-inc-{pane_key}")))
                                .size(px(24.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_inc, |el| {
                                    el.cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(move |ev, window, cx| {
                                            on_inc(ev, window, cx);
                                            cx.stop_propagation();
                                        })
                                })
                                .child(
                                    bicons::icon(glyph::Plus)
                                        .size(px(11.0))
                                        .text_color(if can_inc {
                                            bt.text_muted
                                        } else {
                                            bt.text_faint.opacity(0.55)
                                        }),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn pi_text_row(
    edit_key: String,
    pane_key: u64,
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    current: &str,
    placeholder: &'static str,
    modified: bool,
    bt: &BezelTheme,
    notify_ui: UiChangeFn,
    on_save: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let reset_id = SharedString::from(format!("{edit_key}-reset-{pane_key}"));

    if let Some(input_entity) = editing_text_input(pane_key, &edit_key) {
        let save_input = input_entity.clone();
        let save_key_btn = edit_key.clone();
        let save_cb_btn = on_save.clone();
        let cancel_key_btn = edit_key.clone();
        let notify_kbd = notify_ui.clone();
        let notify_save = notify_ui.clone();
        let notify_cancel = notify_ui;

        let key_input = input_entity.clone();
        let save_key_kbd = edit_key.clone();
        let save_cb_kbd = on_save;
        let cancel_key_kbd = edit_key.clone();

        return div()
            .w_full()
            .px(px(14.0))
            .py(px(11.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(14.0))
            .child(row_label_block(title, desc, modified, None, bt))
            .child(
                div()
                    .id(SharedString::from(format!("{edit_key}-editor-{pane_key}")))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .capture_key_down(move |ev: &KeyDownEvent, window, cx| {
                        let ks = &ev.keystroke;
                        let plain = !ks.modifiers.platform
                            && !ks.modifiers.control
                            && !ks.modifiers.alt
                            && !ks.modifiers.shift;
                        if plain && ks.key.as_str() == "enter" {
                            let val = key_input.read(cx).value().trim().to_string();
                            stop_editing_text(pane_key, &save_key_kbd);
                            save_cb_kbd(val, window, cx);
                            notify_kbd(window, cx);
                            cx.stop_propagation();
                        } else if plain && ks.key.as_str() == "escape" {
                            stop_editing_text(pane_key, &cancel_key_kbd);
                            notify_kbd(window, cx);
                            cx.stop_propagation();
                        }
                    })
                    .child(
                        div()
                            .w(px(210.0))
                            .h(px(28.0))
                            .px(px(9.0))
                            .rounded(px(7.0))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.accent)
                            .flex()
                            .items_center()
                            .child(div().flex_1().min_w_0().child(input_entity)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{edit_key}-save-{pane_key}")))
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .bg(bt.accent)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(move |_ev, window, cx| {
                                let val = save_input.read(cx).value().trim().to_string();
                                stop_editing_text(pane_key, &save_key_btn);
                                save_cb_btn(val, window, cx);
                                notify_save(window, cx);
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.on_accent)
                                    .child("Save"),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{edit_key}-cancel-{pane_key}")))
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(move |_ev, window, cx| {
                                stop_editing_text(pane_key, &cancel_key_btn);
                                notify_cancel(window, cx);
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(bt.text_muted)
                                    .child("Cancel"),
                            ),
                    ),
            )
            .into_any_element();
    }

    let is_empty = current.trim().is_empty();
    let display_val = if is_empty {
        placeholder.to_string()
    } else {
        current.to_string()
    };
    let initial_val = current.to_string();
    let font_mono = bt.font_mono.clone();
    let open_key = edit_key.clone();
    let pill_id = SharedString::from(format!("{edit_key}-pill-{pane_key}"));
    let notify_open = notify_ui;

    div()
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(row_label_block(title, desc, modified, None, bt))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(modified, |el| el.child(pi_reset_btn(reset_id, bt, on_reset)))
                .child(
                    div()
                        .id(pill_id)
                        .min_w(px(164.0))
                        .max_w(px(240.0))
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(bt.border.opacity(0.65))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_click(move |_ev, window, cx| {
                            let val_for_input = initial_val.clone();
                            let mono = font_mono.clone();
                            let input = cx.new(move |cx| {
                                let mut i = TextInput::new(placeholder, cx)
                                    .with_font_size(px(12.0))
                                    .with_font_family(mono);
                                i.set_value(val_for_input, cx);
                                i
                            });
                            input.update(cx, |i, cx| {
                                i.select_all_text(cx);
                                i.focus(window, cx);
                            });
                            start_editing_text(pane_key, open_key.clone(), input);
                            notify_open(window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.5))
                                .font_family(bt.font_mono.clone())
                                .text_color(if is_empty { bt.text_faint } else { bt.text })
                                .child(display_val),
                        )
                        .child(
                            bicons::icon(glyph::Pencil)
                                .size(px(11.0))
                                .text_color(bt.text_faint),
                        ),
                ),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Search-Aware Section Collector
// ---------------------------------------------------------------------------

struct RenderCtx<'a> {
    pane_key: u64,
    query: &'a str,
    open_dropdown: Option<&'a str>,
    bt: &'a BezelTheme,
    app_settings: &'a AppSettings,
    mutate: MutateFn,
    open_file: OpenFileFn,
    provider_action: ProviderActionFn,
    notify_ui: UiChangeFn,
}

struct SectionCollector<'a> {
    ctx: &'a RenderCtx<'a>,
    category: PiSettingsCategory,
    section_title: &'static str,
    rows: Vec<AnyElement>,
}

impl<'a> SectionCollector<'a> {
    fn new(
        ctx: &'a RenderCtx<'a>,
        category: PiSettingsCategory,
        section_title: &'static str,
    ) -> Self {
        Self {
            ctx,
            category,
            section_title,
            rows: Vec::new(),
        }
    }

    fn matches(&self, title: &str, desc: &str) -> bool {
        matches_search_query(
            self.ctx.query,
            self.category.label(),
            self.section_title,
            title,
            desc,
        )
    }

    fn matches_with_extra(&self, title: &str, desc: &str, extra: &str) -> bool {
        if extra.is_empty() {
            return self.matches(title, desc);
        }
        let combined_desc = format!("{desc} {extra}");
        matches_search_query(
            self.ctx.query,
            self.category.label(),
            self.section_title,
            title,
            &combined_desc,
        )
    }

    fn toggle(
        &mut self,
        id: &str,
        title: &'static str,
        desc: &'static str,
        checked: bool,
        modified: bool,
        mutate_fn: impl Fn(&mut PiSettings) + 'static,
    ) {
        if !self.matches(title, desc) {
            return;
        }
        let mutate_tog = self.ctx.mutate.clone();
        let mutate_rst = self.ctx.mutate.clone();
        let mutate_fn = Rc::new(mutate_fn);
        let mutate_fn_rst = mutate_fn.clone();
        let id_prefix = SharedString::from(format!("pi-set-{}-{id}", self.category.code()));
        self.rows.push(pi_toggle_row(
            id_prefix,
            self.ctx.pane_key,
            title,
            desc,
            checked,
            modified,
            self.ctx.bt,
            move |_ev, window, cx| {
                let f = mutate_fn.clone();
                mutate_tog(Box::new(move |s| f(s)), window, cx);
            },
            move |_ev, window, cx| {
                // For a boolean toggle that is modified (`checked != default`),
                // flipping it restores the exact default value.
                let f = mutate_fn_rst.clone();
                mutate_rst(Box::new(move |s| f(s)), window, cx);
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn toggle_with_note(
        &mut self,
        id: &str,
        title: &'static str,
        desc: &'static str,
        checked: bool,
        modified: bool,
        warning_note: &'static str,
        mutate_fn: impl Fn(&mut PiSettings) + 'static,
    ) {
        if !self.matches(title, desc) {
            return;
        }
        let mutate_tog = self.ctx.mutate.clone();
        let mutate_rst = self.ctx.mutate.clone();
        let mutate_fn = Rc::new(mutate_fn);
        let mutate_fn_rst = mutate_fn.clone();
        let id_prefix = SharedString::from(format!("pi-set-{}-{id}", self.category.code()));
        self.rows.push(pi_toggle_row_with_note(
            id_prefix,
            self.ctx.pane_key,
            title,
            desc,
            checked,
            modified,
            Some(warning_note),
            self.ctx.bt,
            move |_ev, window, cx| {
                let f = mutate_fn.clone();
                mutate_tog(Box::new(move |s| f(s)), window, cx);
            },
            move |_ev, window, cx| {
                let f = mutate_fn_rst.clone();
                mutate_rst(Box::new(move |s| f(s)), window, cx);
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn dropdown(
        &mut self,
        id: &str,
        title: &'static str,
        desc: &'static str,
        current: &str,
        default_val: &str,
        options: &'static [&'static str],
        apply_fn: impl Fn(&mut PiSettings, &'static str) + 'static,
    ) {
        let extra = format!("{current} {}", options.join(" "));
        if !self.matches_with_extra(title, desc, &extra) {
            return;
        }
        let modified = !current.eq_ignore_ascii_case(default_val);
        let default_static = resolve_static_option(default_val, options);
        let dropdown_key = format!("pi-dd-{}-{id}", self.category.code());
        let is_open = self.ctx.open_dropdown == Some(dropdown_key.as_str());
        let mutate_sel = self.ctx.mutate.clone();
        let mutate_rst = self.ctx.mutate.clone();
        let apply_fn = Rc::new(apply_fn);
        let apply_fn_rst = apply_fn.clone();
        let pairs: Vec<(&'static str, &'static str)> = options.iter().map(|&o| (o, o)).collect();
        self.rows.push(pi_dropdown_row(
            dropdown_key,
            self.ctx.pane_key,
            title,
            desc,
            current.to_string(),
            &pairs,
            current,
            modified,
            is_open,
            self.ctx.bt,
            self.ctx.notify_ui.clone(),
            move |val, window, cx| {
                let f = apply_fn.clone();
                mutate_sel(Box::new(move |s| f(s, val)), window, cx);
            },
            move |_ev, window, cx| {
                let f = apply_fn_rst.clone();
                mutate_rst(Box::new(move |s| f(s, default_static)), window, cx);
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn segmented(
        &mut self,
        id: &str,
        title: &'static str,
        desc: &'static str,
        options: &'static [(&'static str, &'static str)],
        selected: &str,
        default_val: &str,
        apply_fn: impl Fn(&mut PiSettings, &'static str) + 'static,
    ) {
        let opt_labels: String = options
            .iter()
            .map(|(v, l)| format!("{v} {l}"))
            .collect::<Vec<_>>()
            .join(" ");
        if !self.matches_with_extra(title, desc, &format!("{selected} {opt_labels}")) {
            return;
        }
        let modified = !selected.eq_ignore_ascii_case(default_val);
        let default_static = resolve_segmented_option(default_val, options);
        let mutate_sel = self.ctx.mutate.clone();
        let mutate_rst = self.ctx.mutate.clone();
        let apply_fn = Rc::new(apply_fn);
        let apply_fn_rst = apply_fn.clone();
        let id_prefix = SharedString::from(format!("pi-set-{}-{id}", self.category.code()));
        self.rows.push(pi_segmented_row(
            id_prefix,
            self.ctx.pane_key,
            title,
            desc,
            options,
            selected,
            modified,
            self.ctx.bt,
            move |val, window, cx| {
                let f = apply_fn.clone();
                mutate_sel(Box::new(move |s| f(s, val)), window, cx);
            },
            move |_ev, window, cx| {
                let f = apply_fn_rst.clone();
                mutate_rst(Box::new(move |s| f(s, default_static)), window, cx);
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn stepper(
        &mut self,
        id: &str,
        title: &'static str,
        desc: &'static str,
        label: String,
        can_dec: bool,
        can_inc: bool,
        modified: bool,
        dec_fn: impl Fn(&mut PiSettings) + 'static,
        inc_fn: impl Fn(&mut PiSettings) + 'static,
        reset_fn: impl Fn(&mut PiSettings) + 'static,
    ) {
        if !self.matches(title, desc) {
            return;
        }
        let mutate_dec = self.ctx.mutate.clone();
        let mutate_inc = self.ctx.mutate.clone();
        let mutate_rst = self.ctx.mutate.clone();
        let dec_fn = Rc::new(dec_fn);
        let inc_fn = Rc::new(inc_fn);
        let reset_fn = Rc::new(reset_fn);
        let id_prefix = SharedString::from(format!("pi-set-{}-{id}", self.category.code()));
        self.rows.push(pi_stepper_row(
            id_prefix,
            self.ctx.pane_key,
            title,
            desc,
            label,
            can_dec,
            can_inc,
            modified,
            self.ctx.bt,
            move |_ev, window, cx| {
                let f = dec_fn.clone();
                mutate_dec(Box::new(move |s| f(s)), window, cx);
            },
            move |_ev, window, cx| {
                let f = inc_fn.clone();
                mutate_inc(Box::new(move |s| f(s)), window, cx);
            },
            move |_ev, window, cx| {
                let f = reset_fn.clone();
                mutate_rst(Box::new(move |s| f(s)), window, cx);
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        id: &str,
        title: &'static str,
        desc: &'static str,
        current: &str,
        default_val: &str,
        placeholder: &'static str,
        apply_fn: impl Fn(&mut PiSettings, String) + 'static,
    ) {
        if !self.matches_with_extra(title, desc, current) {
            return;
        }
        let modified = current != default_val;
        let default_owned = default_val.to_string();
        let edit_key = format!("pi-txt-{}-{id}", self.category.code());
        let mutate_save = self.ctx.mutate.clone();
        let mutate_rst = self.ctx.mutate.clone();
        let apply_fn = Rc::new(apply_fn);
        let apply_fn_rst = apply_fn.clone();
        self.rows.push(pi_text_row(
            edit_key,
            self.ctx.pane_key,
            title,
            desc,
            current,
            placeholder,
            modified,
            self.ctx.bt,
            self.ctx.notify_ui.clone(),
            move |val, window, cx| {
                let f = apply_fn.clone();
                mutate_save(Box::new(move |s| f(s, val)), window, cx);
            },
            move |_ev, window, cx| {
                let f = apply_fn_rst.clone();
                let def_v = default_owned.clone();
                mutate_rst(Box::new(move |s| f(s, def_v)), window, cx);
            },
        ));
    }

    fn custom(&mut self, title: &str, desc: &str, build: impl FnOnce() -> AnyElement) {
        if !self.matches(title, desc) {
            return;
        }
        self.rows.push(build());
    }

    fn custom_with_extra(
        &mut self,
        title: &str,
        desc: &str,
        extra: &str,
        build: impl FnOnce() -> AnyElement,
    ) {
        if !self.matches_with_extra(title, desc, extra) {
            return;
        }
        self.rows.push(build());
    }

    fn push_into(self, out: &mut Vec<AnyElement>, hits: &mut usize, prefix_category: bool) {
        if self.rows.is_empty() {
            return;
        }
        *hits += self.rows.len();
        let title = if prefix_category {
            format!("{} · {}", self.category.label(), self.section_title)
        } else {
            self.section_title.to_string()
        };
        out.push(pi_section(title, self.rows, self.ctx.bt));
    }
}

// ---------------------------------------------------------------------------
// Category Dispatcher
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn build_category_sections(
    ctx: &RenderCtx<'_>,
    category: PiSettingsCategory,
    pi: &PiSettings,
    def: &PiSettings,
    resources: &PiResourceDiscovery,
    cwd_label: &str,
    branch_label: Option<&str>,
    prefix_category: bool,
) -> (Vec<AnyElement>, usize) {
    match category {
        PiSettingsCategory::Appearance => {
            build_appearance_sections(ctx, pi, def, cwd_label, branch_label, prefix_category)
        }
        PiSettingsCategory::Model => build_model_sections(ctx, pi, def, prefix_category),
        PiSettingsCategory::Interaction => {
            build_interaction_sections(ctx, pi, def, prefix_category)
        }
        PiSettingsCategory::Context => build_context_sections(ctx, pi, def, prefix_category),
        PiSettingsCategory::Memory => build_memory_sections(ctx, pi, def, prefix_category),
        PiSettingsCategory::Files => build_files_sections(ctx, pi, def, prefix_category),
        PiSettingsCategory::Shell => build_shell_sections(ctx, pi, def, prefix_category),
        PiSettingsCategory::Tools => build_tools_sections(ctx, pi, def, prefix_category),
        PiSettingsCategory::Tasks => build_tasks_sections(ctx, pi, def, prefix_category),
        PiSettingsCategory::Providers => build_providers_sections(ctx, pi, def, prefix_category),
        PiSettingsCategory::InstalledPlugins => {
            build_installed_plugins_sections(ctx, pi, def, resources, prefix_category)
        }
    }
}

// ---------------------------------------------------------------------------
// 01 · Emu Appearance
// ---------------------------------------------------------------------------

fn build_appearance_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    cwd_label: &str,
    branch_label: Option<&str>,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let a = &pi.appearance;
    let d = &def.appearance;
    let cat = PiSettingsCategory::Appearance;

    // Agent Theme & Symbols
    let mut sec = SectionCollector::new(ctx, cat, "Emu Theme & Symbols");
    sec.dropdown(
        "dark-theme",
        "Dark Theme",
        "Theme used when the terminal has a dark background",
        &a.dark_theme,
        &d.dark_theme,
        DARK_THEMES,
        |s, v| {
            s.appearance.dark_theme = v.to_string();
            s.theme = v.to_string();
        },
    );
    sec.dropdown(
        "light-theme",
        "Light Theme",
        "Theme used when the terminal has a light background",
        &a.light_theme,
        &d.light_theme,
        LIGHT_THEMES,
        |s, v| s.appearance.light_theme = v.to_string(),
    );
    sec.dropdown(
        "symbol-preset",
        "Symbol Preset",
        "Glyph set for icons and symbols (Unicode, Nerd Font, or ASCII)",
        &a.symbol_preset,
        &d.symbol_preset,
        SYMBOL_PRESETS,
        |s, v| s.appearance.symbol_preset = v.to_string(),
    );
    sec.toggle(
        "color-blind",
        "Color-Blind Mode",
        "Use blue instead of green for diff additions",
        a.color_blind_mode,
        a.color_blind_mode != d.color_blind_mode,
        |s| s.appearance.color_blind_mode = !s.appearance.color_blind_mode,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Composer
    let mut sec = SectionCollector::new(ctx, cat, "Composer");
    sec.dropdown(
        "composer-shape",
        "Composer Shape",
        "Visual layout of the input editor and status line",
        &a.composer_shape,
        &d.composer_shape,
        COMPOSER_SHAPES,
        |s, v| s.appearance.composer_shape = v.to_string(),
    );
    sec.toggle(
        "generation-rate",
        "Generation Rate",
        "Show a live generation tok/s readout in the composer bar and status line",
        a.generation_rate,
        a.generation_rate != d.generation_rate,
        |s| s.appearance.generation_rate = !s.appearance.generation_rate,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Status Line
    let mut sec = SectionCollector::new(ctx, cat, "Status Line");
    sec.dropdown(
        "status-preset",
        "Status Line Preset",
        "Pre-built status line configurations",
        &a.status_line_preset,
        &d.status_line_preset,
        STATUS_LINE_PRESETS,
        |s, v| s.appearance.status_line_preset = v.to_string(),
    );
    sec.dropdown(
        "status-sep",
        "Status Line Separator",
        "Style of separators between segments",
        &a.status_line_separator,
        &d.status_line_separator,
        STATUS_LINE_SEPARATORS,
        |s, v| s.appearance.status_line_separator = v.to_string(),
    );
    sec.dropdown(
        "context-reactive",
        "Context-Reactive Line",
        "How the line between left and right segments reflects context usage",
        &a.context_reactive_line,
        &d.context_reactive_line,
        CONTEXT_REACTIVE_MODES,
        |s, v| s.appearance.context_reactive_line = v.to_string(),
    );
    sec.toggle(
        "session-accent",
        "Session Accent",
        "Use the session accent color for the editor border and status line gap",
        a.session_accent,
        a.session_accent != d.session_accent,
        |s| s.appearance.session_accent = !s.appearance.session_accent,
    );
    sec.toggle(
        "transparent-status",
        "Transparent Status Line",
        "Use the terminal's default background for the status line instead of a tinted bar",
        a.transparent_status_line,
        a.transparent_status_line != d.transparent_status_line,
        |s| s.appearance.transparent_status_line = !s.appearance.transparent_status_line,
    );
    sec.toggle(
        "compact-thinking",
        "Compact Thinking Level",
        "Show the thinking level as a compact suffix on the model name instead of a separate chip",
        a.compact_thinking_level,
        a.compact_thinking_level != d.compact_thinking_level,
        |s| s.appearance.compact_thinking_level = !s.appearance.compact_thinking_level,
    );
    sec.toggle(
        "show-hook-status",
        "Show Hook Status",
        "Display hook status messages below the status line",
        a.show_hook_status,
        a.show_hook_status != d.show_hook_status,
        |s| s.appearance.show_hook_status = !s.appearance.show_hook_status,
    );
    let had_status_rows = !sec.rows.is_empty();
    sec.push_into(&mut out, &mut hits, prefix);

    // Sleek Tern-style live status line preview right beneath Status Line card
    if had_status_rows {
        out.push(render_live_status_line_preview(
            pi,
            cwd_label,
            branch_label,
            ctx.bt,
        ));
    }

    // Display
    let mut sec = SectionCollector::new(ctx, cat, "Display");
    sec.toggle(
        "native-progress",
        "Native Terminal Progress",
        "Emit OSC 9;4 native terminal progress bars during long operations",
        a.native_terminal_progress,
        a.native_terminal_progress != d.native_terminal_progress,
        |s| s.appearance.native_terminal_progress = !s.appearance.native_terminal_progress,
    );
    sec.toggle(
        "large-headings",
        "Large Headings",
        "Render markdown top-level headings with elevated typography",
        a.large_headings,
        a.large_headings != d.large_headings,
        |s| s.appearance.large_headings = !s.appearance.large_headings,
    );
    sec.toggle(
        "colorful-md",
        "Colorful Markdown",
        "Syntax-highlight headings, links, and emphasis inside markdown replies",
        a.colorful_markdown,
        a.colorful_markdown != d.colorful_markdown,
        |s| s.appearance.colorful_markdown = !s.appearance.colorful_markdown,
    );
    sec.toggle(
        "render-mermaid",
        "Render Mermaid Diagrams",
        "Render fenced Mermaid code blocks as visual diagrams",
        a.render_mermaid,
        a.render_mermaid != d.render_mermaid,
        |s| s.appearance.render_mermaid = !s.appearance.render_mermaid,
    );
    sec.segmented(
        "term-hyperlinks",
        "Terminal Hyperlinks",
        "Emit OSC 8 clickable links for files, URLs, and symbols",
        &[("off", "off"), ("auto", "auto"), ("always", "always")],
        &a.terminal_hyperlinks,
        &d.terminal_hyperlinks,
        |s, v| s.appearance.terminal_hyperlinks = v.to_string(),
    );
    sec.toggle(
        "mouse-focus",
        "Mouse Click-to-Focus",
        "Focus the composer automatically when clicking inside the transcript",
        a.mouse_click_to_focus,
        a.mouse_click_to_focus != d.mouse_click_to_focus,
        |s| s.appearance.mouse_click_to_focus = !s.appearance.mouse_click_to_focus,
    );
    sec.segmented(
        "motion",
        "Motion",
        "Global animation intensity across drawers, spinners, and transitions",
        &[("Full", "Full"), ("Reduced", "Reduced"), ("Off", "Off")],
        &a.motion,
        &d.motion,
        |s, v| s.appearance.motion = v.to_string(),
    );
    sec.toggle(
        "subagent-preview",
        "Subagent Live Preview",
        "Stream real-time tool activity previews inside delegated subagent cards",
        a.subagent_live_preview,
        a.subagent_live_preview != d.subagent_live_preview,
        |s| s.appearance.subagent_live_preview = !s.appearance.subagent_live_preview,
    );
    sec.toggle(
        "show-token-usage",
        "Show Token Usage",
        "Display input, cached, and output token counts under each turn",
        a.show_token_usage,
        a.show_token_usage != d.show_token_usage,
        |s| s.appearance.show_token_usage = !s.appearance.show_token_usage,
    );
    sec.toggle(
        "show-turn-time",
        "Show Turn Time",
        "Display elapsed wall-clock latency next to completed turns",
        a.show_turn_time,
        a.show_turn_time != d.show_turn_time,
        |s| s.appearance.show_turn_time = !s.appearance.show_turn_time,
    );
    sec.toggle(
        "cache-miss-marker",
        "Cache Miss Marker",
        "Highlight turns that experienced a prompt cache miss",
        a.cache_miss_marker,
        a.cache_miss_marker != d.cache_miss_marker,
        |s| s.appearance.cache_miss_marker = !s.appearance.cache_miss_marker,
    );
    sec.toggle(
        "shell-viz",
        "Shell Visualization",
        "Render structured command headers and exit status pills for bash output",
        a.shell_visualization,
        a.shell_visualization != d.shell_visualization,
        |s| s.appearance.shell_visualization = !s.appearance.shell_visualization,
    );
    sec.toggle(
        "hw-cursor",
        "Show Hardware Cursor",
        "Expose native hardware cursor position for screen readers and IMEs",
        a.show_hardware_cursor,
        a.show_hardware_cursor != d.show_hardware_cursor,
        |s| s.appearance.show_hardware_cursor = !s.appearance.show_hardware_cursor,
    );
    sec.toggle(
        "resolved-model-badge",
        "Show Resolved Model Badge",
        "Display the concrete provider model snapshot ID returned by the API",
        a.show_resolved_model_badge,
        a.show_resolved_model_badge != d.show_resolved_model_badge,
        |s| s.appearance.show_resolved_model_badge = !s.appearance.show_resolved_model_badge,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Images
    let mut sec = SectionCollector::new(ctx, cat, "Images");
    sec.toggle(
        "inline-images",
        "Show Inline Images",
        "Render attached screenshots and generated images inline in the transcript",
        a.show_inline_images,
        a.show_inline_images != d.show_inline_images,
        |s| s.appearance.show_inline_images = !s.appearance.show_inline_images,
    );
    sec.toggle(
        "auto-resize-images",
        "Auto-Resize Images",
        "Downscale oversized screenshots before uploading to vision models",
        a.auto_resize_images,
        a.auto_resize_images != d.auto_resize_images,
        |s| s.appearance.auto_resize_images = !s.appearance.auto_resize_images,
    );
    sec.toggle(
        "block-images",
        "Block Images",
        "Prevent image payloads from being attached or sent to model providers",
        a.block_images,
        a.block_images != d.block_images,
        |s| s.appearance.block_images = !s.appearance.block_images,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

fn render_live_status_line_preview(
    pi: &PiSettings,
    cwd_label: &str,
    branch_label: Option<&str>,
    bt: &BezelTheme,
) -> AnyElement {
    let a = &pi.appearance;
    let sep = status_separator_glyph(&a.status_line_separator);
    let model = if pi.default_model.trim().is_empty() {
        "claude-sonnet-4-6"
    } else {
        pi.default_model.as_str()
    };
    let thinking = if a.compact_thinking_level {
        pi.default_thinking_level.cli_value()
    } else {
        pi.default_thinking_level.label()
    };
    let cwd = if cwd_label.trim().is_empty() {
        "~/workspace"
    } else {
        cwd_label
    };
    let branch = branch_label.unwrap_or("main");

    let is_minimal = a.status_line_preset.eq_ignore_ascii_case("minimal");
    let is_compact = a.status_line_preset.eq_ignore_ascii_case("compact");
    let is_detailed = a.status_line_preset.eq_ignore_ascii_case("detailed");
    let is_powerline = a.status_line_preset.eq_ignore_ascii_case("powerline");
    let show_top_reactive_bar = a.context_reactive_line.eq_ignore_ascii_case("top bar");
    let show_embedded_bar = a.context_reactive_line.eq_ignore_ascii_case("embedded");
    let reactive_off = a.context_reactive_line.eq_ignore_ascii_case("off");

    let strip_bg = if a.transparent_status_line {
        gpui::transparent_black()
    } else {
        section_card_bg(bt)
    };
    let strip_border = if a.session_accent {
        bt.accent.opacity(0.38)
    } else {
        bt.border.opacity(0.65)
    };
    let pi_color = if a.session_accent {
        bt.accent
    } else {
        bt.text_muted
    };
    let cwd_color = if bt.appearance.is_dark() {
        hsla(0.56, 0.72, 0.68, 1.0)
    } else {
        hsla(0.58, 0.72, 0.40, 1.0)
    };
    let branch_color = bt.success;
    let ctx_color = if reactive_off {
        bt.text_faint
    } else if a.session_accent {
        bt.text_muted
    } else {
        bt.text
    };
    let meter_fill = if a.session_accent {
        bt.accent
    } else {
        bt.success
    };

    let model_chip = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .when(is_powerline && !a.transparent_status_line, |el| {
            el.px(px(7.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .bg(bt.surface_raised)
        })
        .when(!is_compact && !is_minimal, |el| {
            el.child(
                bicons::icon(glyph::Sparkles)
                    .size(px(11.0))
                    .text_color(bt.text_faint),
            )
        })
        .child(div().text_color(bt.text_muted).child(model.to_string()))
        .when(a.compact_thinking_level, |el| {
            el.child(div().text_color(bt.text_faint).child("·"))
                .child(div().text_color(bt.text).child(thinking.to_string()))
        });

    let mut row = div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_wrap()
        .gap(px(8.0))
        .font_family(bt.font_mono.clone())
        .text_size(px(11.5))
        .child(
            bicons::icon(glyph::Sparkles)
                .size(px(12.0))
                .text_color(bt.accent),
        )
        .child(model_chip);

    if !a.compact_thinking_level && !is_minimal {
        row = row
            .child(div().text_color(bt.text_faint).child(sep))
            .child(
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(bt.surface_raised)
                    .text_size(px(10.5))
                    .text_color(pi_color)
                    .child(thinking.to_string()),
            );
    }

    if a.generation_rate {
        row = row
            .child(div().text_color(bt.text_faint).child(sep))
            .child(div().text_color(bt.text_muted).child("64 tok/s"));
    }

    row = row
        .child(div().text_color(bt.text_faint).child(sep))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .when(!is_compact && !is_minimal, |el| {
                    el.child(
                        bicons::icon(glyph::Folder)
                            .size(px(11.5))
                            .text_color(bt.text_faint),
                    )
                })
                .child(div().text_color(cwd_color).child(cwd.to_string())),
        );

    if !is_minimal {
        row = row
            .child(div().text_color(bt.text_faint).child(sep))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .when(!is_compact, |el| {
                        el.child(
                            bicons::icon(glyph::GitBranch)
                                .size(px(11.5))
                                .text_color(branch_color.opacity(0.85)),
                        )
                    })
                    .child(div().text_color(branch_color).child(branch.to_string())),
            );
    }

    row = row
        .child(div().text_color(bt.text_faint).child(sep))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(show_embedded_bar, |el| {
                    el.child(
                        div()
                            .w(px(28.0))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(bt.ink(0.14))
                            .overflow_hidden()
                            .child(div().w(px(6.0)).h_full().rounded_full().bg(meter_fill)),
                    )
                })
                .child(div().text_color(ctx_color).child("18.1%/200K")),
        );

    if is_detailed {
        row = row
            .child(div().text_color(bt.text_faint).child(sep))
            .child(div().text_color(bt.text_faint).child("$0.16"));
    }

    if a.show_hook_status && !is_minimal {
        row = row.child(
            div()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(bt.accent.opacity(0.14))
                .text_size(px(10.0))
                .text_color(bt.accent)
                .child("hooks:ok"),
        );
    }

    div()
        .w_full()
        .rounded(px(10.0))
        .bg(strip_bg)
        .border_1()
        .border_color(strip_border)
        .overflow_hidden()
        .flex()
        .flex_col()
        .when(show_top_reactive_bar, |el| {
            el.child(
                div()
                    .w_full()
                    .h(px(2.0))
                    .bg(bt.ink(0.08))
                    .child(div().w(relative(0.181)).h_full().bg(meter_fill)),
            )
        })
        .child(row)
        .into_any_element()
}

// ---------------------------------------------------------------------------
// 02 · Model
// ---------------------------------------------------------------------------

fn prompt_preview_lines(text: &str, max_lines: usize) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    if total <= max_lines {
        return (text.to_string(), total);
    }
    let mut out = lines[..max_lines].join("\n");
    out.push_str(&format!("\n… (+{} more lines)", total - max_lines));
    (out, total)
}

#[allow(clippy::too_many_arguments)]
fn build_inline_multiline_prompt_editor(
    edit_key: String,
    pane_key: u64,
    area: Entity<TextArea>,
    default_text: &'static str,
    modified: bool,
    bt: &BezelTheme,
    notify_ui: UiChangeFn,
    on_save: impl Fn(String, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let save_cb = Rc::new(on_save);
    let save_cb_kbd = save_cb.clone();
    let save_cb_btn = save_cb;
    let reset_cb = Rc::new(on_reset);

    let area_kbd = area.clone();
    let area_btn = area.clone();
    let key_save_kbd = edit_key.clone();
    let key_cancel_kbd = edit_key.clone();
    let key_save_btn = edit_key.clone();
    let key_cancel_btn = edit_key.clone();
    let key_reset_btn = edit_key.clone();
    let notify_kbd = notify_ui.clone();
    let notify_save = notify_ui.clone();
    let notify_cancel = notify_ui.clone();
    let notify_reset = notify_ui;
    let hover_bg = bt.surface_overlay;

    div()
        .id(SharedString::from(format!("{edit_key}-ml-editor-{pane_key}")))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .capture_key_down(move |ev: &KeyDownEvent, window, cx| {
            let ks = &ev.keystroke;
            let cmd_or_ctrl = ks.modifiers.platform || ks.modifiers.control;
            let plain = !ks.modifiers.platform
                && !ks.modifiers.control
                && !ks.modifiers.alt
                && !ks.modifiers.shift;
            if cmd_or_ctrl && ks.key.as_str() == "enter" {
                let val = area_kbd.read(cx).value().to_string();
                stop_editing_multiline(pane_key, &key_save_kbd);
                save_cb_kbd(val, window, cx);
                notify_kbd(window, cx);
                cx.stop_propagation();
            } else if plain && ks.key.as_str() == "escape" {
                stop_editing_multiline(pane_key, &key_cancel_kbd);
                notify_kbd(window, cx);
                cx.stop_propagation();
            }
        })
        .child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(bt.input_bg)
                .border_1()
                .border_color(bt.accent.opacity(0.85))
                .child(area),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(bt.text_faint)
                        .child("Enter for newline · ⌘↵ Save · Esc Cancel"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(modified || !default_text.is_empty(), |el| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "{edit_key}-ml-reset-{pane_key}"
                                    )))
                                    .h(px(26.0))
                                    .px(px(9.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(bt.border.opacity(0.65))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .on_click(move |_ev, window, cx| {
                                        stop_editing_multiline(pane_key, &key_reset_btn);
                                        reset_cb(window, cx);
                                        notify_reset(window, cx);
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
                                            .text_color(bt.text_muted)
                                            .child("Reset to Default"),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("{edit_key}-ml-cancel-{pane_key}")))
                                .h(px(26.0))
                                .px(px(9.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .on_click(move |_ev, window, cx| {
                                    stop_editing_multiline(pane_key, &key_cancel_btn);
                                    notify_cancel(window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(bt.text_muted)
                                        .child("Cancel"),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("{edit_key}-ml-save-{pane_key}")))
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(6.0))
                                .bg(bt.accent)
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .on_click(move |_ev, window, cx| {
                                    let val = area_btn.read(cx).value().to_string();
                                    stop_editing_multiline(pane_key, &key_save_btn);
                                    save_cb_btn(val, window, cx);
                                    notify_save(window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.on_accent)
                                        .child("Save"),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn build_system_prompt_card(ctx: &RenderCtx<'_>, pi: &PiSettings) -> AnyElement {
    let bt = ctx.bt;
    let pane_key = ctx.pane_key;
    let m = &pi.model;
    let is_custom = m.is_system_prompt_modified();
    let effective = m.effective_system_prompt().to_string();
    let edit_key = "pi-ml-emu-system-prompt".to_string();
    let active_area = editing_multiline_area(pane_key, &edit_key);
    let expanded = is_system_prompt_expanded(pane_key);
    let line_count = effective.lines().count();
    let char_count = effective.chars().count();
    let hover_bg = bt.surface_overlay;

    let mut card = div()
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .flex()
        .flex_col()
        .gap(px(10.0));

    // Header row
    let mut actions = div().flex_none().flex().items_center().gap(px(6.0));
    if active_area.is_none() {
        if is_custom {
            let mutate_reset = ctx.mutate.clone();
            actions = actions.child(pi_reset_btn(
                SharedString::from(format!("pi-sys-prompt-reset-{pane_key}")),
                bt,
                move |_ev, window, cx| {
                    mutate_reset(Box::new(|s| s.model.reset_system_prompt()), window, cx);
                },
            ));
        }
        if line_count > 6 {
            let notify_toggle = ctx.notify_ui.clone();
            actions = actions.child(
                div()
                    .id(SharedString::from(format!("pi-sys-prompt-expand-{pane_key}")))
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .on_click(move |_ev, window, cx| {
                        toggle_system_prompt_expanded(pane_key);
                        notify_toggle(window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child(if expanded { "Collapse" } else { "Expand" }),
                    ),
            );
        }
        let open_key = edit_key.clone();
        let initial_val = effective.clone();
        let notify_open = ctx.notify_ui.clone();
        actions = actions.child(
            div()
                .id(SharedString::from(format!("pi-sys-prompt-edit-{pane_key}")))
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .bg(bt.accent.opacity(0.14))
                .border_1()
                .border_color(bt.accent.opacity(0.35))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .gap(px(5.0))
                .on_click(move |_ev, window, cx| {
                    let seed = initial_val.clone();
                    let area = cx.new(move |cx| {
                        let mut ta = TextArea::new("Enter system prompt instructions…", cx)
                            .with_font_size(px(11.5))
                            .monospace(true)
                            .submit_mode(SubmitMode::CmdEnter)
                            .min_height(px(180.0))
                            .max_height(px(340.0));
                        ta.set_value_clean(seed, cx);
                        ta
                    });
                    area.update(cx, |ta, cx| ta.focus(window, cx));
                    start_editing_multiline(pane_key, open_key.clone(), area);
                    notify_open(window, cx);
                    cx.stop_propagation();
                })
                .child(bicons::icon(glyph::Pencil).size(px(11.0)).text_color(bt.accent))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.accent)
                        .child("Edit"),
                ),
        );
    }

    card = card.child(
        div()
            .w_full()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child("Master System Prompt"),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .bg(if is_custom {
                                        bt.accent.opacity(0.16)
                                    } else {
                                        bt.surface_overlay
                                    })
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_custom { bt.accent } else { bt.text_muted })
                                    .child(if is_custom {
                                        "Custom"
                                    } else {
                                        "Default · omp-inspired"
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(format!("{line_count} lines · {char_count} chars")),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child("Master instructions sent at the start of every Emu turn. Changes apply immediately on the next message."),
                    ),
            )
            .child(actions),
    );

    if let Some(area) = active_area {
        let mutate_save = ctx.mutate.clone();
        let mutate_reset = ctx.mutate.clone();
        card = card.child(build_inline_multiline_prompt_editor(
            edit_key,
            pane_key,
            area,
            DEFAULT_EMU_SYSTEM_PROMPT,
            is_custom,
            bt,
            ctx.notify_ui.clone(),
            move |val, window, cx| {
                mutate_save(Box::new(move |s| s.model.set_system_prompt(val)), window, cx);
            },
            move |window, cx| {
                mutate_reset(Box::new(|s| s.model.reset_system_prompt()), window, cx);
            },
        ));
    } else {
        let preview = if expanded {
            effective
        } else {
            prompt_preview_lines(&effective, 6).0
        };
        card = card.child(
            div()
                .w_full()
                .px(px(11.0))
                .py(px(9.0))
                .rounded(px(7.0))
                .bg(bt.input_bg.opacity(0.65))
                .border_1()
                .border_color(bt.border.opacity(0.45))
                .font_family(bt.font_mono.clone())
                .text_size(px(11.0))
                .line_height(relative(1.42))
                .text_color(bt.text_muted)
                .child(preview),
        );
    }

    card.into_any_element()
}

fn build_tool_prompt_row(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    spec: &'static EmuToolPromptSpec,
) -> AnyElement {
    let bt = ctx.bt;
    let pane_key = ctx.pane_key;
    let m = &pi.model;
    let is_custom = m.is_tool_prompt_modified(spec.id);
    let effective = m.effective_tool_prompt(spec.id).to_string();
    let edit_key = format!("pi-ml-emu-tool-{}", spec.id);
    let active_area = editing_multiline_area(pane_key, &edit_key);
    let hover_bg = bt.surface_overlay;
    let alias_hint = if spec.aliases.len() > 1 {
        Some(spec.aliases.join(", "))
    } else {
        None
    };

    let mut row = div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(7.0));

    let mut right_actions = div().flex_none().flex().items_center().gap(px(6.0));
    if active_area.is_none() {
        if is_custom {
            let mutate_reset = ctx.mutate.clone();
            let tid = spec.id;
            right_actions = right_actions.child(pi_reset_btn(
                SharedString::from(format!("pi-tool-prompt-reset-{tid}-{pane_key}")),
                bt,
                move |_ev, window, cx| {
                    mutate_reset(Box::new(move |s| s.model.reset_tool_prompt(tid)), window, cx);
                },
            ));
        }
        let open_key = edit_key.clone();
        let initial_val = effective.clone();
        let notify_open = ctx.notify_ui.clone();
        let tid = spec.id;
        right_actions = right_actions.child(
            div()
                .id(SharedString::from(format!("pi-tool-prompt-edit-{tid}-{pane_key}")))
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .bg(bt.input_bg)
                .border_1()
                .border_color(if is_custom {
                    bt.accent.opacity(0.45)
                } else {
                    bt.border.opacity(0.6)
                })
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .gap(px(4.0))
                .on_click(move |_ev, window, cx| {
                    let seed = initial_val.clone();
                    let area = cx.new(move |cx| {
                        let mut ta = TextArea::new("Enter tool call guidelines (one per line)…", cx)
                            .with_font_size(px(11.5))
                            .monospace(true)
                            .submit_mode(SubmitMode::CmdEnter)
                            .min_height(px(88.0))
                            .max_height(px(210.0));
                        ta.set_value_clean(seed, cx);
                        ta
                    });
                    area.update(cx, |ta, cx| ta.focus(window, cx));
                    start_editing_multiline(pane_key, open_key.clone(), area);
                    notify_open(window, cx);
                    cx.stop_propagation();
                })
                .child(bicons::icon(glyph::Pencil).size(px(10.5)).text_color(bt.text_muted))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.text)
                        .child("Edit"),
                ),
        );
    }

    row = row.child(
        div()
            .w_full()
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
                    .flex_wrap()
                    .gap(px(7.0))
                    .child(
                        div()
                            .px(px(6.5))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(if is_custom {
                                bt.accent.opacity(0.16)
                            } else {
                                bt.input_bg
                            })
                            .border_1()
                            .border_color(if is_custom {
                                bt.accent.opacity(0.45)
                            } else {
                                bt.border.opacity(0.55)
                            })
                            .font_family(bt.font_mono.clone())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_custom { bt.accent } else { bt.text })
                            .child(spec.id),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child(spec.label),
                    )
                    .when_some(alias_hint, |el, aliases| {
                        el.child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_faint)
                                .child(format!("({aliases})")),
                        )
                    })
                    .when(is_custom, |el| {
                        el.child(
                            div()
                                .px(px(5.5))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(bt.accent.opacity(0.14))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.accent)
                                .child("Custom"),
                        )
                    }),
            )
            .child(right_actions),
    );

    if let Some(area) = active_area {
        let mutate_save = ctx.mutate.clone();
        let mutate_reset = ctx.mutate.clone();
        let tid = spec.id;
        row = row.child(build_inline_multiline_prompt_editor(
            edit_key,
            pane_key,
            area,
            spec.default_prompt,
            is_custom,
            bt,
            ctx.notify_ui.clone(),
            move |val, window, cx| {
                mutate_save(Box::new(move |s| s.model.set_tool_prompt(tid, val)), window, cx);
            },
            move |window, cx| {
                mutate_reset(Box::new(move |s| s.model.reset_tool_prompt(tid)), window, cx);
            },
        ));
    } else {
        let (preview, _) = prompt_preview_lines(&effective, 2);
        row = row.child(
            div()
                .w_full()
                .font_family(bt.font_mono.clone())
                .text_size(px(10.5))
                .line_height(relative(1.4))
                .text_color(bt.text_muted)
                .child(preview),
        );
    }

    row.into_any_element()
}

fn build_model_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let m = &pi.model;
    let d = &def.model;
    let cat = PiSettingsCategory::Model;

    // Defaults for new sessions (independent of the current session's model picker).
    let mut sec = SectionCollector::new(ctx, cat, "Session Defaults");
    sec.text(
        "default-provider",
        "Default Provider",
        "Provider slug for new Emu sessions (leave blank for automatic selection)",
        &pi.default_provider,
        &def.default_provider,
        "anthropic",
        |s, v| s.default_provider = v,
    );
    sec.text(
        "default-model",
        "Default Model",
        "Model identifier for new Emu sessions (leave blank for provider default)",
        &pi.default_model,
        &def.default_model,
        "Auto",
        |s, v| s.default_model = v,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // System Prompt
    let mut sec = SectionCollector::new(ctx, cat, "System Prompt");
    sec.custom_with_extra(
        "Master System Prompt",
        "Customize Emu's default omp-inspired system prompt or reset back to default",
        m.effective_system_prompt(),
        || build_system_prompt_card(ctx, pi),
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Tool Call Prompts
    let mut sec = SectionCollector::new(ctx, cat, "Tool Call Prompts");
    {
        let total_tools = EMU_TOOL_PROMPT_DEFAULTS.len();
        let custom_tools = m.modified_tool_prompt_count();
        let bt = ctx.bt;
        let pane_key = ctx.pane_key;
        let mutate_reset_all = ctx.mutate.clone();
        let hover_bg = bt.surface_overlay;
        sec.custom(
            "Per-Tool Call Guidelines",
            "Customize call instructions injected for each built-in and Emu extension tool",
            move || {
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .child(if custom_tools > 0 {
                                        format!("{total_tools} tools · {custom_tools} customized")
                                    } else {
                                        format!("{total_tools} tools · using Emu defaults")
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(bt.text_muted)
                                    .child("Injected into <tool_call_prompts> for active tools on every turn."),
                            ),
                    )
                    .when(custom_tools > 0, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!(
                                    "pi-tool-prompts-reset-all-{pane_key}"
                                )))
                                .h(px(26.0))
                                .px(px(10.0))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(bt.border.opacity(0.65))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .on_click(move |_ev, window, cx| {
                                    mutate_reset_all(
                                        Box::new(|s| s.model.reset_all_tool_prompts()),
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
                                        .text_color(bt.text_muted)
                                        .child("Reset All Tools"),
                                ),
                        )
                    })
                    .into_any_element()
            },
        );
    }
    let mut last_group: Option<&'static str> = None;
    for spec in EMU_TOOL_PROMPT_DEFAULTS {
        let extra = format!(
            "{} {} {} {}",
            spec.id,
            spec.group,
            spec.aliases.join(" "),
            m.effective_tool_prompt(spec.id)
        );
        if sec.matches_with_extra(spec.label, "Tool call prompt instructions", &extra) {
            if !prefix && last_group != Some(spec.group) {
                last_group = Some(spec.group);
                let bt = ctx.bt;
                let grp = spec.group;
                sec.rows.push(
                    div()
                        .w_full()
                        .px(px(14.0))
                        .py(px(6.0))
                        .bg(bt.surface_overlay.opacity(0.45))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text_faint)
                        .child(grp.to_uppercase())
                        .into_any_element(),
                );
            }
            sec.rows.push(build_tool_prompt_row(ctx, pi, spec));
        }
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // Thinking
    let mut sec = SectionCollector::new(ctx, cat, "Thinking");
    {
        let level = pi.default_thinking_level;
        let is_mod = level != def.default_thinking_level;
        let dropdown_key = "pi-dd-02-thinking-level".to_string();
        let is_open = ctx.open_dropdown == Some(dropdown_key.as_str());
        let mutate_sel = ctx.mutate.clone();
        let mutate_reset = ctx.mutate.clone();
        let bt = ctx.bt;
        let pane_key = ctx.pane_key;
        let notify_thinking = ctx.notify_ui.clone();
        let thinking_opts: Vec<(&'static str, &'static str)> = PiThinkingLevel::ALL
            .iter()
            .map(|lvl| (lvl.cli_value(), lvl.label()))
            .collect();
        sec.custom(
            "Default Thinking Level",
            "Default reasoning effort level sent to thinking-capable models",
            move || {
                pi_dropdown_row(
                    dropdown_key,
                    pane_key,
                    "Default Thinking Level",
                    "Default reasoning effort level sent to thinking-capable models",
                    level.label(),
                    &thinking_opts,
                    level.cli_value(),
                    is_mod,
                    is_open,
                    bt,
                    notify_thinking,
                    move |val, window, cx| {
                        if let Some(parsed) = PiThinkingLevel::from_str_lossy(val) {
                            mutate_sel(
                                Box::new(move |s| {
                                    s.default_thinking_level = parsed;
                                }),
                                window,
                                cx,
                            );
                        }
                    },
                    move |_ev, window, cx| {
                        mutate_reset(
                            Box::new(|s| {
                                s.default_thinking_level = PiThinkingLevel::default();
                            }),
                            window,
                            cx,
                        );
                    },
                )
            },
        );
    }
    sec.toggle(
        "prose-only-thinking",
        "Prose Only Thinking [OMP only]",
        "Format reasoning blocks as clean prose without raw markdown fences (OMP harness only)",
        m.prose_only_thinking,
        m.prose_only_thinking != d.prose_only_thinking,
        |s| s.model.prose_only_thinking = !s.model.prose_only_thinking,
    );
    sec.toggle(
        "omit-thinking-summaries",
        "Omit Thinking Summaries",
        "Suppress reasoning summaries in the transcript and OpenAI Responses requests",
        m.omit_thinking_summaries,
        m.omit_thinking_summaries != d.omit_thinking_summaries,
        |s| s.model.omit_thinking_summaries = !s.model.omit_thinking_summaries,
    );
    sec.toggle_with_note(
        "external-thinking",
        "External Thinking [OMP only]",
        "Delegate scratchpad reasoning to a secondary reasoning model before answering (OMP harness only)",
        m.external_thinking,
        m.external_thinking != d.external_thinking,
        "OMP only · Experimental: increases token spend and turn latency when enabled.",
        |s| s.model.external_thinking = !s.model.external_thinking,
    );
    sec.toggle(
        "loop-guard",
        "Loop Guard",
        "Detect repetitive tool-call loops and intervene before burning context",
        m.loop_guard,
        m.loop_guard != d.loop_guard,
        |s| s.model.loop_guard = !s.model.loop_guard,
    );
    sec.toggle(
        "loop-guard-reminder",
        "Loop Guard Tool-Call Reminder",
        "Include a corrective hint when blocking repeated identical tool calls",
        m.loop_guard_tool_reminder,
        m.loop_guard_tool_reminder != d.loop_guard_tool_reminder,
        |s| s.model.loop_guard_tool_reminder = !s.model.loop_guard_tool_reminder,
    );
    sec.toggle(
        "tool-loop-guard",
        "Tool-Call Loop Guard",
        "Block identical tool calls repeated consecutively across steps",
        m.tool_call_loop_guard,
        m.tool_call_loop_guard != d.tool_call_loop_guard,
        |s| s.model.tool_call_loop_guard = !s.model.tool_call_loop_guard,
    );
    sec.dropdown(
        "thinking-ceiling",
        "Auto Thinking Ceiling",
        "Upper effort cap when adaptive thinking or ultrathink escalates automatically",
        &m.auto_thinking_ceiling,
        &d.auto_thinking_ceiling,
        THINKING_CEILINGS,
        |s, v| s.model.auto_thinking_ceiling = v.to_string(),
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Sampling
    let mut sec = SectionCollector::new(ctx, cat, "Sampling");
    {
        let (can_dec, can_inc, dec, inc) = step_optional_f32(m.temperature, 0.0, 2.0, 0.1, 0.7);
        let def_val = d.temperature;
        let lbl = m
            .temperature
            .map_or_else(|| "Default".to_string(), |v| format!("{v:.2}"));
        sec.stepper(
            "temperature",
            "Temperature",
            "Sampling randomness (0.0 deterministic to 2.0 exploratory)",
            lbl,
            can_dec,
            can_inc,
            opt_f32_modified(m.temperature, def_val),
            move |s| s.model.temperature = dec,
            move |s| s.model.temperature = inc,
            move |s| s.model.temperature = def_val,
        );
    }
    {
        let (can_dec, can_inc, dec, inc) = step_optional_f32(m.top_p, 0.0, 1.0, 0.05, 0.9);
        let def_val = d.top_p;
        let lbl = m
            .top_p
            .map_or_else(|| "Default".to_string(), |v| format!("{v:.2}"));
        sec.stepper(
            "top-p",
            "Top P",
            "Nucleus sampling probability mass cutoff",
            lbl,
            can_dec,
            can_inc,
            opt_f32_modified(m.top_p, def_val),
            move |s| s.model.top_p = dec,
            move |s| s.model.top_p = inc,
            move |s| s.model.top_p = def_val,
        );
    }
    {
        let (can_dec, can_inc, dec, inc) = step_optional_u32(m.top_k, TOP_K_STEPS);
        let def_val = d.top_k;
        let lbl = m
            .top_k
            .map_or_else(|| "Default".to_string(), |v| v.to_string());
        sec.stepper(
            "top-k",
            "Top K",
            "Limit candidate tokens sampled at each decoding step",
            lbl,
            can_dec,
            can_inc,
            m.top_k != def_val,
            move |s| s.model.top_k = dec,
            move |s| s.model.top_k = inc,
            move |s| s.model.top_k = def_val,
        );
    }
    {
        let (can_dec, can_inc, dec, inc) =
            step_optional_f32(m.presence_penalty, -2.0, 2.0, 0.1, 0.0);
        let def_val = d.presence_penalty;
        let lbl = m
            .presence_penalty
            .map_or_else(|| "Default".to_string(), |v| format!("{v:.2}"));
        sec.stepper(
            "presence-penalty",
            "Presence Penalty",
            "Penalize tokens that have already appeared to encourage topic diversity",
            lbl,
            can_dec,
            can_inc,
            opt_f32_modified(m.presence_penalty, def_val),
            move |s| s.model.presence_penalty = dec,
            move |s| s.model.presence_penalty = inc,
            move |s| s.model.presence_penalty = def_val,
        );
    }
    sec.segmented(
        "text-verbosity",
        "Text Verbosity",
        "Preferred prose detail level for model responses and OpenAI Responses text.verbosity",
        &[("Low", "Low"), ("Medium", "Medium"), ("High", "High")],
        &m.text_verbosity,
        &d.text_verbosity,
        |s, v| s.model.text_verbosity = v.to_string(),
    );
    sec.dropdown(
        "tier-openai",
        "Service Tier — OpenAI",
        "Routing tier requested on OpenAI API calls",
        &m.service_tier_openai,
        &d.service_tier_openai,
        SERVICE_TIER_OPENAI,
        |s, v| s.model.service_tier_openai = v.to_string(),
    );
    sec.dropdown(
        "tier-anthropic",
        "Service Tier — Anthropic",
        "Routing tier requested on Anthropic Messages API calls",
        &m.service_tier_anthropic,
        &d.service_tier_anthropic,
        SERVICE_TIER_ANTHROPIC,
        |s, v| s.model.service_tier_anthropic = v.to_string(),
    );
    sec.dropdown(
        "tier-google",
        "Service Tier — Google [OMP only]",
        "Routing tier requested on Gemini / Vertex API calls (OMP harness only)",
        &m.service_tier_google,
        &d.service_tier_google,
        SERVICE_TIER_GOOGLE,
        |s, v| s.model.service_tier_google = v.to_string(),
    );
    sec.dropdown(
        "tier-subagent",
        "Service Tier — Subagent [OMP only]",
        "Override provider service tier used by delegated subagents (OMP harness only)",
        &m.service_tier_subagent,
        &d.service_tier_subagent,
        SERVICE_TIER_SUBAGENT,
        |s, v| s.model.service_tier_subagent = v.to_string(),
    );
    sec.push_into(&mut out, &mut hits, prefix);

    let mut sec = SectionCollector::new(ctx, cat, "Prompt");
    sec.toggle(
        "include-model",
        "Include Model in Prompt",
        "Expose active model identity in the system prompt header",
        m.include_model_in_prompt,
        m.include_model_in_prompt != d.include_model_in_prompt,
        |s| s.model.include_model_in_prompt = !s.model.include_model_in_prompt,
    );
    sec.toggle(
        "include-tree",
        "Include Workspace Tree",
        "Attach a bounded project directory listing to initial session prompts",
        m.include_workspace_tree,
        m.include_workspace_tree != d.include_workspace_tree,
        |s| s.model.include_workspace_tree = !s.model.include_workspace_tree,
    );
    sec.toggle(
        "encourage-edits",
        "Encourage Edits",
        "Instruct the model to apply concrete file edits instead of only suggesting patches",
        m.encourage_edits,
        m.encourage_edits != d.encourage_edits,
        |s| s.model.encourage_edits = !s.model.encourage_edits,
    );
    sec.toggle(
        "list-skills",
        "List Skills in Prompt",
        "Include discovered SKILL.md manifests in the system prompt catalog",
        m.list_skills_in_prompt,
        m.list_skills_in_prompt != d.list_skills_in_prompt,
        |s| s.model.list_skills_in_prompt = !s.model.list_skills_in_prompt,
    );
    sec.dropdown(
        "personality",
        "Personality",
        "Communication tone preset applied to assistant responses",
        &m.personality,
        &d.personality,
        PERSONALITIES,
        |s, v| s.model.personality = v.to_string(),
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Retry
    let mut sec = SectionCollector::new(ctx, cat, "Retry");
    sec.toggle(
        "auto-retry",
        "Auto-Retry",
        "Automatically retry failed turns on transient provider or network errors",
        pi.retry.enabled,
        pi.retry.enabled != def.retry.enabled,
        |s| s.retry.enabled = !s.retry.enabled,
    );
    {
        let cur = pi.retry.max_retries;
        let def_val = def.retry.max_retries;
        let can_dec = cur > 0;
        let can_inc = cur < 20;
        sec.stepper(
            "retry-attempts",
            "Retry Attempts",
            "Maximum automatic retries after transient provider or network errors",
            format_count_unit(u64::from(cur), "retry", "retries"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.retry.max_retries = cur.saturating_sub(1),
            move |s| s.retry.max_retries = (cur + 1).min(20),
            move |s| s.retry.max_retries = def_val,
        );
    }
    {
        let cur = pi.retry.retry_base_delay_ms;
        let def_val = def.retry.retry_base_delay_ms;
        let (can_dec, can_inc) = discrete_step_bounds(cur, RETRY_DELAY_MS_STEPS);
        let prev = discrete_prev(cur, RETRY_DELAY_MS_STEPS);
        let next = discrete_next(cur, RETRY_DELAY_MS_STEPS);
        let lbl = if cur >= 1_000 && cur.is_multiple_of(1_000) {
            format_count_unit(cur / 1_000, "second", "seconds")
        } else {
            format!("{cur} ms")
        };
        sec.stepper(
            "retry-base-delay",
            "Base Retry Delay",
            "Initial exponential backoff delay before the first retry",
            lbl,
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.retry.retry_base_delay_ms = prev,
            move |s| s.retry.retry_base_delay_ms = next,
            move |s| s.retry.retry_base_delay_ms = def_val,
        );
    }
    {
        let cur = pi.retry.provider_max_retries;
        let def_val = def.retry.provider_max_retries;
        let can_dec = cur > 0;
        let can_inc = cur < 10;
        sec.stepper(
            "provider-retry-attempts",
            "Provider SDK Max Retries",
            "Inner provider SDK retry count for HTTP 429/5xx responses (retry.provider.maxRetries)",
            format_count_unit(u64::from(cur), "retry", "retries"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.retry.provider_max_retries = cur.saturating_sub(1),
            move |s| s.retry.provider_max_retries = (cur + 1).min(10),
            move |s| s.retry.provider_max_retries = def_val,
        );
    }
    {
        let cur = pi.retry.provider_max_retry_delay_ms;
        let def_val = def.retry.provider_max_retry_delay_ms;
        let (can_dec, can_inc) = discrete_step_bounds(cur, PROVIDER_RETRY_DELAY_MS_STEPS);
        let prev = discrete_prev(cur, PROVIDER_RETRY_DELAY_MS_STEPS);
        let next = discrete_next(cur, PROVIDER_RETRY_DELAY_MS_STEPS);
        let lbl = format_u32_secs_or_unlimited((cur / 1_000) as u32, "0 s");
        sec.stepper(
            "provider-retry-delay",
            "Provider Max Retry Delay",
            "Upper backoff delay ceiling for provider SDK retries (retry.provider.maxRetryDelayMs)",
            lbl,
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.retry.provider_max_retry_delay_ms = prev,
            move |s| s.retry.provider_max_retry_delay_ms = next,
            move |s| s.retry.provider_max_retry_delay_ms = def_val,
        );
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // OMP Extensions (Advisor & Prewalk)
    let mut sec = SectionCollector::new(ctx, cat, "Advisor & Prewalk [OMP only]");
    sec.toggle(
        "enable-advisor",
        "Enable Advisor [OMP only]",
        "Consult a senior advisor model during complex architectural decisions (OMP harness only)",
        m.enable_advisor,
        m.enable_advisor != d.enable_advisor,
        |s| s.model.enable_advisor = !s.model.enable_advisor,
    );
    sec.toggle(
        "enable-prewalk",
        "Enable Prewalk [OMP only]",
        "Run a fast repository prewalk to gather relevant files before main reasoning (OMP harness only)",
        m.enable_prewalk,
        m.enable_prewalk != d.enable_prewalk,
        |s| s.model.enable_prewalk = !s.model.enable_prewalk,
    );
    sec.text(
        "prewalk-target",
        "Prewalk Target Model [OMP only]",
        "Fast model role or ID executing parallel prewalk inspections (OMP harness only)",
        &m.prewalk_target,
        &d.prewalk_target,
        "@smol",
        |s, v| s.model.prewalk_target = v,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

// ---------------------------------------------------------------------------
// 03 · Interaction
// ---------------------------------------------------------------------------

fn build_interaction_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let i = &pi.interaction;
    let d = &def.interaction;
    let cat = PiSettingsCategory::Interaction;

    // Input
    let mut sec = SectionCollector::new(ctx, cat, "Input");
    sec.segmented(
        "steering-mode",
        "Steering Mode",
        "Deliver queued mid-turn steering prompts together or one at a time",
        &[("all", "all"), ("one-at-a-time", "one-at-a-time")],
        pi.steering_mode.json_value(),
        def.steering_mode.json_value(),
        |s, v| {
            if let Some(mode) = PiQueueMode::from_str_lossy(v) {
                s.steering_mode = mode;
            }
        },
    );
    sec.segmented(
        "followup-mode",
        "Follow-Up Mode",
        "Drain queued follow-up turns individually or combined in one batch",
        &[("all", "all"), ("one-at-a-time", "one-at-a-time")],
        pi.follow_up_mode.json_value(),
        def.follow_up_mode.json_value(),
        |s, v| {
            if let Some(mode) = PiQueueMode::from_str_lossy(v) {
                s.follow_up_mode = mode;
            }
        },
    );
    sec.toggle(
        "btw-steering",
        "/btw Steering Inject",
        "Inject /btw side-notes directly into the active turn without cancelling",
        i.btw_steering_inject,
        i.btw_steering_inject != d.btw_steering_inject,
        |s| s.interaction.btw_steering_inject = !s.interaction.btw_steering_inject,
    );
    sec.segmented(
        "double-escape",
        "Double-Escape Action",
        "Action triggered by pressing Escape twice in rapid succession",
        &[("tree", "tree"), ("fork", "fork"), ("none", "none")],
        pi.double_escape_action.json_value(),
        def.double_escape_action.json_value(),
        |s, v| {
            if let Some(act) = PiDoubleEscapeAction::from_str_lossy(v) {
                s.double_escape_action = act;
            }
        },
    );
    sec.dropdown(
        "session-tree-filter",
        "Session Tree Filter",
        "Default branch filter applied when opening the session tree browser",
        &i.session_tree_filter,
        &d.session_tree_filter,
        SESSION_TREE_FILTERS,
        |s, v| s.interaction.session_tree_filter = v.to_string(),
    );
    {
        let cur = i.autocomplete_items;
        let def_val = d.autocomplete_items;
        sec.stepper(
            "autocomplete-items",
            "Autocomplete Items",
            "Maximum visible rows in slash-command and @file completion popovers",
            format_count_unit(u64::from(cur), "item", "items"),
            cur > 3,
            cur < 20,
            cur != def_val,
            move |s| s.interaction.autocomplete_items = cur.saturating_sub(1).max(3),
            move |s| s.interaction.autocomplete_items = (cur + 1).min(20),
            move |s| s.interaction.autocomplete_items = def_val,
        );
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // Approvals
    let mut sec = SectionCollector::new(ctx, cat, "Approvals");
    sec.dropdown(
        "tool-approval",
        "Tool Approval",
        "Permission gate policy for mutating tools and shell commands",
        &i.tool_approval,
        &d.tool_approval,
        TOOL_APPROVALS,
        |s, v| s.interaction.tool_approval = v.to_string(),
    );
    sec.text(
        "tool-approval-policies",
        "Tool Approval Policies",
        "JSON map of per-tool overrides (e.g. {\"bash:cargo test\":\"allow\",\"bash:rm\":\"deny\"})",
        &i.tool_approval_policies,
        &d.tool_approval_policies,
        "{}",
        |s, v| s.interaction.tool_approval_policies = v,
    );
    sec.text(
        "restricted-folders",
        "Restricted Folders",
        "JSON list of protected directory paths blocked from write/edit access",
        &i.restricted_folders,
        &d.restricted_folders,
        "[]",
        |s, v| s.interaction.restricted_folders = v,
    );
    {
        let cur = i.ask_timeout_secs;
        let def_val = d.ask_timeout_secs;
        let (can_dec, can_inc) = discrete_step_bounds(cur, ASK_TIMEOUT_STEPS);
        let prev = discrete_prev(cur, ASK_TIMEOUT_STEPS);
        let next = discrete_next(cur, ASK_TIMEOUT_STEPS);
        sec.stepper(
            "ask-timeout",
            "Ask Timeout",
            "Auto-dismiss interactive ask dialogs after inactivity (0 for none)",
            format_u32_secs_or_unlimited(cur, "Off"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.interaction.ask_timeout_secs = prev,
            move |s| s.interaction.ask_timeout_secs = next,
            move |s| s.interaction.ask_timeout_secs = def_val,
        );
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // Magic Keywords
    let mut sec = SectionCollector::new(ctx, cat, "Magic Keywords");
    sec.toggle(
        "magic-keywords",
        "Magic Keywords",
        "Detect prompt trigger words that boost thinking or orchestration modes",
        i.magic_keywords,
        i.magic_keywords != d.magic_keywords,
        |s| s.interaction.magic_keywords = !s.interaction.magic_keywords,
    );
    sec.toggle(
        "kw-ultrathink",
        "Ultrathink",
        "Escalate reasoning budget (clamped to Auto Thinking Ceiling) when 'ultrathink' appears",
        i.ultrathink_keyword,
        i.ultrathink_keyword != d.ultrathink_keyword,
        |s| s.interaction.ultrathink_keyword = !s.interaction.ultrathink_keyword,
    );
    sec.toggle(
        "kw-chillax",
        "Chillax",
        "Lower reasoning effort for quick answers when 'chillax' is used",
        i.chillax_keyword,
        i.chillax_keyword != d.chillax_keyword,
        |s| s.interaction.chillax_keyword = !s.interaction.chillax_keyword,
    );
    sec.toggle(
        "kw-orchestrate",
        "Orchestrate",
        "Enable multi-agent delegation bias when 'orchestrate' is mentioned",
        i.orchestrate_keyword,
        i.orchestrate_keyword != d.orchestrate_keyword,
        |s| s.interaction.orchestrate_keyword = !s.interaction.orchestrate_keyword,
    );
    sec.toggle(
        "kw-workflow",
        "Workflow",
        "Trigger structured plan-and-execute flow when 'workflow' is mentioned",
        i.workflow_keyword,
        i.workflow_keyword != d.workflow_keyword,
        |s| s.interaction.workflow_keyword = !s.interaction.workflow_keyword,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Startup
    let mut sec = SectionCollector::new(ctx, cat, "Startup");
    sec.segmented(
        "quiet-startup",
        "Quiet Startup",
        "Control banner and session metadata printed when starting Emu",
        &[("off", "Off"), ("header", "Header"), ("quiet", "Quiet")],
        match pi.quiet_startup {
            PiQuietStartup::Off => "off",
            PiQuietStartup::Header => "header",
            PiQuietStartup::Quiet => "quiet",
        },
        match def.quiet_startup {
            PiQuietStartup::Off => "off",
            PiQuietStartup::Header => "header",
            PiQuietStartup::Quiet => "quiet",
        },
        |s, v| {
            s.quiet_startup = match v {
                "header" => PiQuietStartup::Header,
                "quiet" => PiQuietStartup::Quiet,
                _ => PiQuietStartup::Off,
            };
        },
    );
    sec.toggle(
        "startup-splash",
        "Show Startup Splash",
        "Display the welcome banner on brand-new interactive sessions",
        i.show_startup_splash,
        i.show_startup_splash != d.show_startup_splash,
        |s| s.interaction.show_startup_splash = !s.interaction.show_startup_splash,
    );
    sec.segmented(
        "startup-changelog",
        "Startup Changelog",
        "Collapse or display CLI release notes after upgrading (collapseChangelog)",
        &[
            ("Summary", "Summary"),
            ("Expanded", "Expanded"),
            ("Hidden", "Hidden"),
        ],
        &i.startup_changelog,
        &d.startup_changelog,
        |s, v| s.interaction.startup_changelog = v.to_string(),
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

// ---------------------------------------------------------------------------
// 04 · Context
// ---------------------------------------------------------------------------

fn build_context_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let c = &pi.context;
    let d = &def.context;
    let cat = PiSettingsCategory::Context;

    // General
    let mut sec = SectionCollector::new(ctx, cat, "General");
    sec.text(
        "extra-context-files",
        "Extra Context Files",
        "Extra instruction filenames loaded beside AGENTS.md as a JSON list (e.g. [\"AGENTS.local.md\"])",
        &c.extra_context_files,
        &d.extra_context_files,
        "[]",
        |s, v| s.context.extra_context_files = v,
    );
    sec.toggle(
        "branch-summaries",
        "Branch Summaries",
        "Prompt to summarize when leaving a branch (branchSummary.skipPrompt)",
        c.branch_summaries,
        c.branch_summaries != d.branch_summaries,
        |s| s.context.branch_summaries = !s.context.branch_summaries,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Compaction
    let mut sec = SectionCollector::new(ctx, cat, "Compaction");
    sec.toggle(
        "auto-compact",
        "Auto-Compact",
        "Automatically compact context when it gets too large",
        pi.compaction.enabled,
        pi.compaction.enabled != def.compaction.enabled,
        |s| s.compaction.enabled = !s.compaction.enabled,
    );
    let unit = compaction_unit(pi);
    sec.segmented(
        "compact-threshold-unit",
        "Compaction Threshold Unit",
        "Choose a percentage of the context window or a fixed token count",
        &[("percent", "%"), ("tokens", "Tokens")],
        unit,
        compaction_unit(def),
        set_compaction_unit,
    );
    if unit == "tokens" {
        sec.text(
            "compact-token-limit",
            "Compaction Threshold (Tokens)",
            "Enter a positive whole number of tokens, e.g. 272,000",
            &c.compaction_token_limit.to_string(),
            &INITIAL_COMPACT_TOKEN_LIMIT.to_string(),
            "272000",
            |s, value| {
                if let Some(limit) = parse_compaction_tokens(&value) {
                    s.context.compaction_token_limit = limit;
                }
            },
        );
    } else {
        let cur = c.compaction_threshold_pct;
        let def_val = d.compaction_threshold_pct;
        let (can_dec, can_inc) = discrete_step_bounds(cur, COMPACT_PCT_STEPS);
        let prev = discrete_prev(cur, COMPACT_PCT_STEPS);
        let next = discrete_next(cur, COMPACT_PCT_STEPS);
        sec.stepper(
            "compact-threshold-pct",
            "Compaction Threshold",
            "Percent of context window that triggers auto-compaction (0% uses Reserve Tokens only)",
            format!("{cur}%"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.context.compaction_threshold_pct = prev,
            move |s| s.context.compaction_threshold_pct = next,
            move |s| s.context.compaction_threshold_pct = def_val,
        );
    }
    {
        let cur = pi.compaction.reserve_tokens;
        let def_val = def.compaction.reserve_tokens;
        let (can_dec, can_inc) = discrete_step_bounds(cur, RESERVE_TOKEN_STEPS);
        let prev = discrete_prev(cur, RESERVE_TOKEN_STEPS);
        let next = discrete_next(cur, RESERVE_TOKEN_STEPS);
        sec.stepper(
            "reserve-tokens",
            "Reserve Tokens",
            "Headroom reserved for the model's reply and summary generation",
            format_tokens_human_u64(cur),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.compaction.reserve_tokens = prev,
            move |s| s.compaction.reserve_tokens = next,
            move |s| s.compaction.reserve_tokens = def_val,
        );
    }
    {
        let cur = pi.compaction.keep_recent_tokens;
        let def_val = def.compaction.keep_recent_tokens;
        let (can_dec, can_inc) = discrete_step_bounds(cur, KEEP_RECENT_STEPS);
        let prev = discrete_prev(cur, KEEP_RECENT_STEPS);
        let next = discrete_next(cur, KEEP_RECENT_STEPS);
        sec.stepper(
            "keep-recent-tokens",
            "Keep Recent Tokens",
            "Recent trailing conversation tokens preserved verbatim across compaction",
            format_tokens_human_u64(cur),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.compaction.keep_recent_tokens = prev,
            move |s| s.compaction.keep_recent_tokens = next,
            move |s| s.compaction.keep_recent_tokens = def_val,
        );
    }
    sec.toggle(
        "save-handoff",
        "Save Handoff Docs",
        "Save compaction summaries to .term-emu/handoffs/ markdown files automatically",
        c.save_handoff_docs,
        c.save_handoff_docs != d.save_handoff_docs,
        |s| s.context.save_handoff_docs = !s.context.save_handoff_docs,
    );
    sec.toggle(
        "supersede-reads",
        "Supersede Stale Reads",
        "Prune older read results when the same file is read again",
        c.supersede_stale_reads,
        c.supersede_stale_reads != d.supersede_stale_reads,
        |s| s.context.supersede_stale_reads = !s.context.supersede_stale_reads,
    );
    sec.toggle(
        "elide-uneventful",
        "Elide Uneventful Results",
        "Compact verbose older tool results once consumed by later turns",
        c.elide_uneventful_results,
        c.elide_uneventful_results != d.elide_uneventful_results,
        |s| s.context.elide_uneventful_results = !s.context.elide_uneventful_results,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Rules (TTSR) [OMP only]
    let mut sec = SectionCollector::new(ctx, cat, "Rules (TTSR) [OMP only]");
    sec.toggle(
        "ttsr-enabled",
        "TTSR [OMP only]",
        "Interrupt the agent mid-stream when output matches rule patterns (OMP harness only)",
        c.ttsr_enabled,
        c.ttsr_enabled != d.ttsr_enabled,
        |s| s.context.ttsr_enabled = !s.context.ttsr_enabled,
    );
    sec.toggle(
        "built-in-rules",
        "Built-in Rules [OMP only]",
        "Load the default rules shipped with the agent (OMP harness only)",
        c.built_in_rules,
        c.built_in_rules != d.built_in_rules,
        |s| s.context.built_in_rules = !s.context.built_in_rules,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

// ---------------------------------------------------------------------------
// 05 · Memory
// ---------------------------------------------------------------------------

fn build_memory_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let mem = &pi.memory;
    let d = &def.memory;
    let cat = PiSettingsCategory::Memory;

    let mut sec = SectionCollector::new(ctx, cat, "Memory");
    sec.dropdown(
        "memory-backend",
        "Memory Backend",
        "Storage engine for persistent cross-session facts (Markdown Graph, Local SQLite, or Off)",
        &mem.backend,
        &d.backend,
        MEMORY_BACKENDS,
        |s, v| s.memory.backend = v.to_string(),
    );
    sec.toggle(
        "auto-learn",
        "Auto-Learn (experimental)",
        "Instruct the agent to proactively save durable repo facts into long-term memory",
        mem.auto_learn,
        mem.auto_learn != d.auto_learn,
        |s| s.memory.auto_learn = !s.memory.auto_learn,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

// ---------------------------------------------------------------------------
// 06 · Files
// ---------------------------------------------------------------------------

fn build_files_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let f = &pi.files;
    let d = &def.files;
    let cat = PiSettingsCategory::Files;

    // Editing & Guardrails
    let mut sec = SectionCollector::new(ctx, cat, "Editing & Guardrails");
    sec.toggle(
        "block-auto-gen",
        "Block Auto-Generated Files",
        "Prevent edits to lockfiles and generated build artifacts",
        f.block_auto_generated,
        f.block_auto_generated != d.block_auto_generated,
        |s| s.files.block_auto_generated = !s.files.block_auto_generated,
    );
    sec.toggle(
        "seen-line-guard",
        "Enforce Seen-Line Guard",
        "Require files to be read before modifying them in the same session",
        f.enforce_seen_line_guard,
        f.enforce_seen_line_guard != d.enforce_seen_line_guard,
        |s| s.files.enforce_seen_line_guard = !s.files.enforce_seen_line_guard,
    );
    {
        let cur = f.default_read_limit;
        let def_val = d.default_read_limit;
        let (can_dec, can_inc) = discrete_step_bounds(cur, READ_LIMIT_STEPS);
        let prev = discrete_prev(cur, READ_LIMIT_STEPS);
        let next = discrete_next(cur, READ_LIMIT_STEPS);
        sec.stepper(
            "read-limit",
            "Default Read Limit",
            "Default maximum lines returned per file read call",
            format_count_unit(u64::from(cur), "line", "lines"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.files.default_read_limit = prev,
            move |s| s.files.default_read_limit = next,
            move |s| s.files.default_read_limit = def_val,
        );
    }
    sec.dropdown(
        "edit-mode",
        "Edit Mode [OMP only]",
        "Patch protocol (hashline, replace, patch, apply_patch, magic) used to edit files (OMP harness only)",
        &f.edit_mode,
        &d.edit_mode,
        EDIT_MODES,
        |s, v| s.files.edit_mode = v.to_string(),
    );
    sec.toggle(
        "fuzzy-match",
        "Fuzzy Match [OMP only]",
        "Allow whitespace- and indentation-tolerant matching when applying edits (OMP harness only)",
        f.fuzzy_match,
        f.fuzzy_match != d.fuzzy_match,
        |s| s.files.fuzzy_match = !s.files.fuzzy_match,
    );
    {
        let cur = f.fuzzy_match_threshold;
        let def_val = d.fuzzy_match_threshold;
        let can_dec = cur > 0.501;
        let can_inc = cur < 0.999;
        let dec = round_f32_2((cur - 0.05).clamp(0.50, 1.0));
        let inc = round_f32_2((cur + 0.05).clamp(0.50, 1.0));
        sec.stepper(
            "fuzzy-threshold",
            "Fuzzy Match Threshold [OMP only]",
            "Minimum similarity score required to accept a fuzzy edit hunk (OMP harness only)",
            format!("{:.0}%", cur * 100.0),
            can_dec,
            can_inc,
            f32_modified(cur, def_val),
            move |s| s.files.fuzzy_match_threshold = dec,
            move |s| s.files.fuzzy_match_threshold = inc,
            move |s| s.files.fuzzy_match_threshold = def_val,
        );
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // LSP [OMP only]
    let mut sec = SectionCollector::new(ctx, cat, "LSP [OMP only]");
    sec.toggle(
        "lsp-enabled",
        "LSP [OMP only]",
        "Enable language server diagnostics, symbol lookup, and formatting (OMP harness only)",
        f.lsp_enabled,
        f.lsp_enabled != d.lsp_enabled,
        |s| s.files.lsp_enabled = !s.files.lsp_enabled,
    );
    sec.toggle(
        "format-on-write",
        "Format on Write [OMP only]",
        "Run LSP document formatting automatically after writing a file (OMP harness only)",
        f.format_on_write,
        f.format_on_write != d.format_on_write,
        |s| s.files.format_on_write = !s.files.format_on_write,
    );
    sec.toggle(
        "diag-on-write",
        "Diagnostics on Write [OMP only]",
        "Attach compiler and lint diagnostics to file write tool responses (OMP harness only)",
        f.diagnostics_on_write,
        f.diagnostics_on_write != d.diagnostics_on_write,
        |s| s.files.diagnostics_on_write = !s.files.diagnostics_on_write,
    );
    sec.toggle(
        "diag-on-edit",
        "Diagnostics on Edit [OMP only]",
        "Attach live LSP diagnostics after every incremental file edit (OMP harness only)",
        f.diagnostics_on_edit,
        f.diagnostics_on_edit != d.diagnostics_on_edit,
        |s| s.files.diagnostics_on_edit = !s.files.diagnostics_on_edit,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

// ---------------------------------------------------------------------------
// 07 · Shell
// ---------------------------------------------------------------------------

fn build_shell_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let sh = &pi.shell;
    let d = &def.shell;
    let cat = PiSettingsCategory::Shell;

    // Bash
    let mut sec = SectionCollector::new(ctx, cat, "Bash");
    sec.toggle(
        "bash-enabled",
        "Bash",
        "Expose the interactive shell command execution tool to the agent",
        sh.bash_enabled,
        sh.bash_enabled != d.bash_enabled,
        |s| s.shell.bash_enabled = !s.shell.bash_enabled,
    );
    sec.text(
        "shell-path",
        "Shell Path",
        "Custom shell binary path used by Emu bash tools (leave blank for $SHELL)",
        pi.shell_path.as_deref().unwrap_or(""),
        def.shell_path.as_deref().unwrap_or(""),
        "Auto ($SHELL)",
        |s, v| {
            let trimmed = v.trim();
            s.shell_path = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
        },
    );
    sec.toggle(
        "compound-cmds",
        "Allow Compound Commands",
        "Permit chained shell operators (&&, ||, ;) without extra confirmation",
        sh.allow_compound_commands,
        sh.allow_compound_commands != d.allow_compound_commands,
        |s| s.shell.allow_compound_commands = !s.shell.allow_compound_commands,
    );
    sec.toggle(
        "git-guard",
        "Git Guard",
        "Block destructive git operations such as force-push or hard reset",
        sh.git_guard,
        sh.git_guard != d.git_guard,
        |s| s.shell.git_guard = !s.shell.git_guard,
    );
    sec.toggle(
        "bash-interceptor",
        "Bash Interceptor",
        "Redirect common grep/find/cat/ls shell calls to structured native tools",
        sh.bash_interceptor,
        sh.bash_interceptor != d.bash_interceptor,
        |s| s.shell.bash_interceptor = !s.shell.bash_interceptor,
    );
    sec.toggle(
        "shell-minimizer",
        "Shell Minimizer",
        "Strip ANSI control sequences and condense noisy bash logs before feeding to context",
        sh.shell_minimizer,
        sh.shell_minimizer != d.shell_minimizer,
        |s| s.shell.shell_minimizer = !s.shell.shell_minimizer,
    );
    sec.toggle(
        "bash-auto-bg",
        "Bash Auto-Background [OMP only]",
        "Move long-running dev servers or watchers into background jobs automatically (OMP harness only)",
        sh.bash_auto_background,
        sh.bash_auto_background != d.bash_auto_background,
        |s| s.shell.bash_auto_background = !s.shell.bash_auto_background,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

// ---------------------------------------------------------------------------
// 08 · Tools
// ---------------------------------------------------------------------------

fn build_tools_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let t = &pi.tools;
    let d = &def.tools;
    let cat = PiSettingsCategory::Tools;

    // Available Tools
    let mut sec = SectionCollector::new(ctx, cat, "Available Tools");
    sec.toggle(
        "tool-todos",
        "Todos",
        "Enable the todo tool for task tracking",
        t.todos,
        t.todos != d.todos,
        |s| s.tools.todos = !s.tools.todos,
    );
    sec.toggle(
        "tool-glob",
        "Glob / Find",
        "Enable the find/glob tool for pattern-based file lookup",
        t.glob,
        t.glob != d.glob,
        |s| s.tools.glob = !s.tools.glob,
    );
    sec.toggle(
        "tool-grep",
        "Grep",
        "Enable the grep tool for regex content search",
        t.grep,
        t.grep != d.grep,
        |s| s.tools.grep = !s.tools.grep,
    );
    sec.toggle(
        "tool-ask",
        "Ask",
        "Enable the ask tool for interactive user questions",
        t.ask,
        t.ask != d.ask,
        |s| s.tools.ask = !s.tools.ask,
    );
    sec.toggle(
        "tool-browser",
        "Browser",
        "Enable the browser tool for scripted browser automation",
        t.browser,
        t.browser != d.browser,
        |s| s.tools.browser = !s.tools.browser,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Todos
    let mut sec = SectionCollector::new(ctx, cat, "Todos");
    sec.toggle(
        "todo-reminders",
        "Todo Reminders",
        "Remind the agent to complete open todos before stopping",
        t.todo_reminders,
        t.todo_reminders != d.todo_reminders,
        |s| s.tools.todo_reminders = !s.tools.todo_reminders,
    );
    {
        let cur = t.todo_reminder_limit;
        let def_val = d.todo_reminder_limit;
        sec.stepper(
            "todo-reminder-limit",
            "Todo Reminder Limit",
            "Maximum number of todo reminders before giving up",
            format_count_unit(u64::from(cur), "reminder", "reminders"),
            cur > 0,
            cur < 10,
            cur != def_val,
            move |s| s.tools.todo_reminder_limit = cur.saturating_sub(1),
            move |s| s.tools.todo_reminder_limit = (cur + 1).min(10),
            move |s| s.tools.todo_reminder_limit = def_val,
        );
    }
    sec.segmented(
        "mid-run-nudges",
        "Mid-Run Todo Nudges",
        "How often turns are reminded to finish open todos before stopping",
        &[
            ("Off", "Off"),
            ("Capped", "Capped"),
            ("Unlimited", "Unlimited"),
        ],
        &t.mid_run_todo_nudges,
        &d.mid_run_todo_nudges,
        |s, v| s.tools.mid_run_todo_nudges = v.to_string(),
    );
    sec.segmented(
        "create-todos-auto",
        "Create Todos Automatically",
        "How strongly to instruct automatic todo-list creation",
        &[
            ("Never", "Never"),
            ("Default", "Default"),
            ("Always", "Always"),
        ],
        &t.create_todos_auto,
        &d.create_todos_auto,
        |s, v| s.tools.create_todos_auto = v.to_string(),
    );
    {
        let cur = t.todo_auto_clear_mins;
        let def_val = d.todo_auto_clear_mins;
        let (can_dec, can_inc) = discrete_step_bounds(cur, TODO_CLEAR_MINS_STEPS);
        let prev = discrete_prev(cur, TODO_CLEAR_MINS_STEPS);
        let next = discrete_next(cur, TODO_CLEAR_MINS_STEPS);
        sec.stepper(
            "todo-auto-clear",
            "Todo Auto-Clear Delay",
            "Delay before completed or abandoned todos are cleared from the todo widget",
            format_u16_mins_or_off(cur, "Off"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tools.todo_auto_clear_mins = prev,
            move |s| s.tools.todo_auto_clear_mins = next,
            move |s| s.tools.todo_auto_clear_mins = def_val,
        );
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // Grep
    let mut sec = SectionCollector::new(ctx, cat, "Grep");
    {
        let cur = t.grep_context_before;
        let def_val = d.grep_context_before;
        sec.stepper(
            "grep-before",
            "Grep Context Before",
            "Default lines of context before each grep match",
            format_count_unit(u64::from(cur), "line", "lines"),
            cur > 0,
            cur < 10,
            cur != def_val,
            move |s| s.tools.grep_context_before = cur.saturating_sub(1),
            move |s| s.tools.grep_context_before = (cur + 1).min(10),
            move |s| s.tools.grep_context_before = def_val,
        );
    }
    {
        let cur = t.grep_context_after;
        let def_val = d.grep_context_after;
        sec.stepper(
            "grep-after",
            "Grep Context After",
            "Default lines of context after each grep match",
            format_count_unit(u64::from(cur), "line", "lines"),
            cur > 0,
            cur < 10,
            cur != def_val,
            move |s| s.tools.grep_context_after = cur.saturating_sub(1),
            move |s| s.tools.grep_context_after = (cur + 1).min(10),
            move |s| s.tools.grep_context_after = def_val,
        );
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // Output Limits
    let mut sec = SectionCollector::new(ctx, cat, "Output Limits");
    {
        let cur = t.artifact_spill_kb;
        let def_val = d.artifact_spill_kb;
        let (can_dec, can_inc) = discrete_step_bounds(cur, ARTIFACT_SPILL_KB_STEPS);
        let prev = discrete_prev(cur, ARTIFACT_SPILL_KB_STEPS);
        let next = discrete_next(cur, ARTIFACT_SPILL_KB_STEPS);
        let lbl = if cur == 0 {
            "Off".to_string()
        } else {
            format!("{cur} KB")
        };
        sec.stepper(
            "artifact-spill",
            "Artifact Spill Threshold (KB)",
            "Tool output size above which full text spills into a temporary file (0 to disable)",
            lbl,
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tools.artifact_spill_kb = prev,
            move |s| s.tools.artifact_spill_kb = next,
            move |s| s.tools.artifact_spill_kb = def_val,
        );
    }
    {
        let cur = t.artifact_tail_kb;
        let def_val = d.artifact_tail_kb;
        let (can_dec, can_inc) = discrete_step_bounds(cur, ARTIFACT_SLICE_KB_STEPS);
        let prev = discrete_prev(cur, ARTIFACT_SLICE_KB_STEPS);
        let next = discrete_next(cur, ARTIFACT_SLICE_KB_STEPS);
        sec.stepper(
            "artifact-tail-kb",
            "Artifact Tail Size",
            "Trailing bytes kept inline when a tool output spills to disk",
            format!("{cur} KB"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tools.artifact_tail_kb = prev,
            move |s| s.tools.artifact_tail_kb = next,
            move |s| s.tools.artifact_tail_kb = def_val,
        );
    }
    {
        let cur = t.artifact_head_kb;
        let def_val = d.artifact_head_kb;
        let (can_dec, can_inc) = discrete_step_bounds(cur, ARTIFACT_SLICE_KB_STEPS);
        let prev = discrete_prev(cur, ARTIFACT_SLICE_KB_STEPS);
        let next = discrete_next(cur, ARTIFACT_SLICE_KB_STEPS);
        sec.stepper(
            "artifact-head-kb",
            "Artifact Head Size",
            "Leading bytes kept inline when a tool output spills to disk",
            format!("{cur} KB"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tools.artifact_head_kb = prev,
            move |s| s.tools.artifact_head_kb = next,
            move |s| s.tools.artifact_head_kb = def_val,
        );
    }
    {
        let cur = t.output_column_cap;
        let def_val = d.output_column_cap;
        let (can_dec, can_inc) = discrete_step_bounds(cur, OUTPUT_COL_CAP_STEPS);
        let prev = discrete_prev(cur, OUTPUT_COL_CAP_STEPS);
        let next = discrete_next(cur, OUTPUT_COL_CAP_STEPS);
        let lbl = if cur == 0 {
            "Off".to_string()
        } else {
            format!("{cur} cols")
        };
        sec.stepper(
            "output-col-cap",
            "Output Column Cap",
            "Maximum character width per output line before truncation (0 to disable)",
            lbl,
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tools.output_column_cap = prev,
            move |s| s.tools.output_column_cap = next,
            move |s| s.tools.output_column_cap = def_val,
        );
    }
    {
        let cur = t.artifact_tail_lines;
        let def_val = d.artifact_tail_lines;
        let (can_dec, can_inc) = discrete_step_bounds(cur, ARTIFACT_LINES_STEPS);
        let prev = discrete_prev(cur, ARTIFACT_LINES_STEPS);
        let next = discrete_next(cur, ARTIFACT_LINES_STEPS);
        sec.stepper(
            "artifact-tail-lines",
            "Artifact Tail Lines",
            "Maximum trailing lines retained inline for spilled command logs",
            format_count_unit(u64::from(cur), "line", "lines"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tools.artifact_tail_lines = prev,
            move |s| s.tools.artifact_tail_lines = next,
            move |s| s.tools.artifact_tail_lines = def_val,
        );
    }
    {
        let cur = t.artifact_file_cap_mb;
        let def_val = d.artifact_file_cap_mb;
        let (can_dec, can_inc) = discrete_step_bounds(cur, ARTIFACT_MB_STEPS);
        let prev = discrete_prev(cur, ARTIFACT_MB_STEPS);
        let next = discrete_next(cur, ARTIFACT_MB_STEPS);
        sec.stepper(
            "artifact-file-cap",
            "Artifact File Cap (MB)",
            "Hard size cap for any single written artifact file on disk",
            format!("{cur} MB"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tools.artifact_file_cap_mb = prev,
            move |s| s.tools.artifact_file_cap_mb = next,
            move |s| s.tools.artifact_file_cap_mb = def_val,
        );
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // Execution & MCP
    let mut sec = SectionCollector::new(ctx, cat, "Execution & MCP");
    {
        let cur = t.max_tool_timeout_secs;
        let def_val = d.max_tool_timeout_secs;
        let (can_dec, can_inc) = discrete_step_bounds(cur, MAX_TOOL_TIMEOUT_STEPS);
        let prev = discrete_prev(cur, MAX_TOOL_TIMEOUT_STEPS);
        let next = discrete_next(cur, MAX_TOOL_TIMEOUT_STEPS);
        sec.stepper(
            "max-tool-timeout",
            "Max Tool Timeout",
            "Hard timeout ceiling applied to bash tool invocations (0 for unlimited)",
            format_u32_secs_or_unlimited(cur, "Unlimited"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tools.max_tool_timeout_secs = prev,
            move |s| s.tools.max_tool_timeout_secs = next,
            move |s| s.tools.max_tool_timeout_secs = def_val,
        );
    }
    sec.toggle(
        "async-exec",
        "Async Execution",
        "Allow asynchronous background jobs via the bg_run tool",
        t.async_execution,
        t.async_execution != d.async_execution,
        |s| s.tools.async_execution = !s.tools.async_execution,
    );
    sec.toggle(
        "live-job-widgets",
        "Live Job Widgets",
        "Render live progress status strips for running background jobs and subagents",
        t.live_job_widgets,
        t.live_job_widgets != d.live_job_widgets,
        |s| s.tools.live_job_widgets = !s.tools.live_job_widgets,
    );
    sec.toggle(
        "mcp-project-cfg",
        "MCP Project Config",
        "Load project-scoped .mcp.json server definitions from the workspace",
        t.mcp_project_config,
        t.mcp_project_config != d.mcp_project_config,
        |s| s.tools.mcp_project_config = !s.tools.mcp_project_config,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

// ---------------------------------------------------------------------------
// 09 · Tasks
// ---------------------------------------------------------------------------

fn build_tasks_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let tk = &pi.tasks;
    let d = &def.tasks;
    let cat = PiSettingsCategory::Tasks;

    // Modes
    let mut sec = SectionCollector::new(ctx, cat, "Modes");
    sec.toggle(
        "start-in-plan",
        "Start in Plan Mode",
        "Begin every new agent pane in read-only Plan mode by default",
        tk.start_in_plan_mode,
        tk.start_in_plan_mode != d.start_in_plan_mode,
        |s| s.tasks.start_in_plan_mode = !s.tasks.start_in_plan_mode,
    );
    sec.toggle(
        "autosave-plans",
        "Autosave Plans",
        "Persist todo plans automatically to .term-emu/plans/current-plan.md",
        tk.autosave_plans,
        tk.autosave_plans != d.autosave_plans,
        |s| s.tasks.autosave_plans = !s.tasks.autosave_plans,
    );
    sec.toggle(
        "goal-mode",
        "Goal Mode",
        "Allow autonomous /goal verification loops until acceptance criteria pass",
        tk.goal_mode,
        tk.goal_mode != d.goal_mode,
        |s| s.tasks.goal_mode = !s.tasks.goal_mode,
    );
    sec.toggle(
        "goal-footer",
        "Goal Status in Footer",
        "Show active goal progress indicator in the session status bar",
        tk.goal_status_footer,
        tk.goal_status_footer != d.goal_status_footer,
        |s| s.tasks.goal_status_footer = !s.tasks.goal_status_footer,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Subagents
    let mut sec = SectionCollector::new(ctx, cat, "Subagents");
    sec.segmented(
        "prefer-delegation",
        "Prefer Task Delegation",
        "Bias the coordinator toward spawning specialized subagents for independent workstreams",
        &[
            ("Off", "Off"),
            ("Preferred", "Preferred"),
            ("Always", "Always"),
        ],
        &tk.prefer_delegation,
        &d.prefer_delegation,
        |s, v| s.tasks.prefer_delegation = v.to_string(),
    );
    sec.segmented(
        "auto-parallel",
        "Auto Parallel",
        "Fan out independent subtasks concurrently without waiting",
        &[("Off", "Off"), ("Auto", "Auto"), ("Always", "Always")],
        &tk.auto_parallel,
        &d.auto_parallel,
        |s, v| s.tasks.auto_parallel = v.to_string(),
    );
    sec.toggle(
        "batch-task-calls",
        "Batch Task Calls",
        "Allow issuing multiple subagent task calls in a single assistant turn",
        tk.batch_task_calls,
        tk.batch_task_calls != d.batch_task_calls,
        |s| s.tasks.batch_task_calls = !s.tasks.batch_task_calls,
    );
    sec.toggle(
        "seq-task-steps",
        "Sequential Task Steps",
        "Serialize dependent subagent waves strictly one stage at a time",
        tk.sequential_task_steps,
        tk.sequential_task_steps != d.sequential_task_steps,
        |s| s.tasks.sequential_task_steps = !s.tasks.sequential_task_steps,
    );
    sec.toggle(
        "structured-task-res",
        "Structured Task Results",
        "Require concise structured Markdown summaries from completed subagent workers",
        tk.structured_task_results,
        tk.structured_task_results != d.structured_task_results,
        |s| s.tasks.structured_task_results = !s.tasks.structured_task_results,
    );
    sec.segmented(
        "per-call-model",
        "Per-Call Model",
        "Allow overriding the model on each delegated task call",
        &[("Off", "Off"), ("Allow", "Allow")],
        &tk.per_call_model,
        &d.per_call_model,
        |s, v| s.tasks.per_call_model = v.to_string(),
    );
    {
        let cur = tk.max_concurrent_tasks;
        let def_val = d.max_concurrent_tasks;
        let (can_dec, can_inc) = discrete_step_bounds(cur, CONCURRENT_TASK_STEPS);
        let prev = discrete_prev(cur, CONCURRENT_TASK_STEPS);
        let next = discrete_next(cur, CONCURRENT_TASK_STEPS);
        sec.stepper(
            "max-concurrent-tasks",
            "Max Concurrent Tasks",
            "Maximum active subagents running simultaneously",
            format_count_unit(u64::from(cur), "task", "tasks"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tasks.max_concurrent_tasks = prev,
            move |s| s.tasks.max_concurrent_tasks = next,
            move |s| s.tasks.max_concurrent_tasks = def_val,
        );
    }
    sec.dropdown(
        "max-task-recursion",
        "Max Task Recursion",
        "Maximum nested subagent delegation depth",
        &tk.max_task_recursion,
        &d.max_task_recursion,
        TASK_RECURSION_MODES,
        |s, v| s.tasks.max_task_recursion = v.to_string(),
    );
    {
        let cur = tk.max_subagent_runtime_secs;
        let def_val = d.max_subagent_runtime_secs;
        let (can_dec, can_inc) = discrete_step_bounds(cur, SUBAGENT_RUNTIME_STEPS);
        let prev = discrete_prev(cur, SUBAGENT_RUNTIME_STEPS);
        let next = discrete_next(cur, SUBAGENT_RUNTIME_STEPS);
        sec.stepper(
            "max-subagent-runtime",
            "Max Subagent Runtime",
            "Wall-clock timeout applied to each spawned subagent",
            format_u32_secs_or_unlimited(cur, "Unlimited"),
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tasks.max_subagent_runtime_secs = prev,
            move |s| s.tasks.max_subagent_runtime_secs = next,
            move |s| s.tasks.max_subagent_runtime_secs = def_val,
        );
    }
    {
        let cur = tk.soft_request_budget;
        let def_val = d.soft_request_budget;
        let (can_dec, can_inc) = discrete_step_bounds(cur, REQUEST_BUDGET_STEPS);
        let prev = discrete_prev(cur, REQUEST_BUDGET_STEPS);
        let next = discrete_next(cur, REQUEST_BUDGET_STEPS);
        let lbl = if cur == 0 {
            "Unlimited".to_string()
        } else {
            format_count_unit(u64::from(cur), "request", "requests")
        };
        sec.stepper(
            "soft-req-budget",
            "Soft Subagent Request Budget",
            "Target maximum tool steps per subagent before steering it to wrap up (0 for unlimited)",
            lbl,
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.tasks.soft_request_budget = prev,
            move |s| s.tasks.soft_request_budget = next,
            move |s| s.tasks.soft_request_budget = def_val,
        );
    }
    sec.toggle(
        "soft-budget-notice",
        "Soft Request Budget Notice",
        "Steer subagents to wrap up when they reach their soft step budget",
        tk.soft_request_budget_notice,
        tk.soft_request_budget_notice != d.soft_request_budget_notice,
        |s| s.tasks.soft_request_budget_notice = !s.tasks.soft_request_budget_notice,
    );
    sec.dropdown(
        "max-spawn-effort",
        "Maximum Per-Spawn Effort",
        "Upper thinking level ceiling granted to spawned subagents",
        &tk.max_per_spawn_effort,
        &d.max_per_spawn_effort,
        THINKING_CEILINGS,
        |s, v| s.tasks.max_per_spawn_effort = v.to_string(),
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Isolation & Commands
    let mut sec = SectionCollector::new(ctx, cat, "Isolation & Commands");
    sec.toggle(
        "allow-isolated",
        "Allow Isolated Subagents",
        "Permit subagents to run inside dedicated git worktrees when requested",
        tk.allow_isolated_subagents,
        tk.allow_isolated_subagents != d.allow_isolated_subagents,
        |s| s.tasks.allow_isolated_subagents = !s.tasks.allow_isolated_subagents,
    );
    sec.segmented(
        "wt-on-exit",
        "Worktree on Exit",
        "Keep or remove isolated subagent git worktrees after the worker exits",
        &[("Keep", "Keep"), ("Remove", "Remove")],
        &tk.worktree_on_exit,
        &d.worktree_on_exit,
        |s, v| s.tasks.worktree_on_exit = v.to_string(),
    );
    sec.text(
        "worktree-base-dir",
        "Worktree Base Directory",
        "Custom parent directory where isolated git worktrees are created",
        &tk.worktree_base_dir,
        &d.worktree_base_dir,
        "Not set (.worktrees/emu-subagents)",
        |s, v| s.tasks.worktree_base_dir = v,
    );
    sec.toggle(
        "skill-commands",
        "Skill Commands",
        "Register discovered SKILL.md entries as invokable /skill commands (enableSkillCommands)",
        tk.skill_commands,
        tk.skill_commands != d.skill_commands,
        |s| s.tasks.skill_commands = !s.tasks.skill_commands,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

// ---------------------------------------------------------------------------
// 10 · Providers (Multi-Provider Accounts, API Keys, Cloud & Custom Endpoints)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn pi_provider_inline_field(
    edit_key: String,
    pane_key: u64,
    label: impl Into<SharedString>,
    display_value: &str,
    initial_edit_value: String,
    placeholder: &'static str,
    is_empty: bool,
    bt: &BezelTheme,
    notify_ui: UiChangeFn,
    on_save: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    if let Some(input_entity) = editing_text_input(pane_key, &edit_key) {
        let save_input = input_entity.clone();
        let save_key_btn = edit_key.clone();
        let save_cb_btn = on_save.clone();
        let cancel_key_btn = edit_key.clone();
        let notify_kbd = notify_ui.clone();
        let notify_save = notify_ui.clone();
        let notify_cancel = notify_ui;
        let key_input = input_entity.clone();
        let save_key_kbd = edit_key.clone();
        let save_cb_kbd = on_save;
        let cancel_key_kbd = edit_key.clone();

        return div()
            .w_full()
            .py(px(5.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(bt.text_muted)
                    .child(label.into()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{edit_key}-ed-{pane_key}")))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .capture_key_down(move |ev: &KeyDownEvent, window, cx| {
                        let ks = &ev.keystroke;
                        let plain = !ks.modifiers.platform
                            && !ks.modifiers.control
                            && !ks.modifiers.alt
                            && !ks.modifiers.shift;
                        if plain && ks.key.as_str() == "enter" {
                            let val = key_input.read(cx).value().trim().to_string();
                            stop_editing_text(pane_key, &save_key_kbd);
                            save_cb_kbd(val, window, cx);
                            notify_kbd(window, cx);
                            cx.stop_propagation();
                        } else if plain && ks.key.as_str() == "escape" {
                            stop_editing_text(pane_key, &cancel_key_kbd);
                            notify_kbd(window, cx);
                            cx.stop_propagation();
                        }
                    })
                    .child(
                        div()
                            .w(px(230.0))
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.accent)
                            .flex()
                            .items_center()
                            .child(div().flex_1().min_w_0().child(input_entity)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{edit_key}-ok-{pane_key}")))
                            .h(px(26.0))
                            .px(px(9.0))
                            .rounded(px(6.0))
                            .bg(bt.accent)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .on_click(move |_ev, window, cx| {
                                let val = save_input.read(cx).value().trim().to_string();
                                stop_editing_text(pane_key, &save_key_btn);
                                save_cb_btn(val, window, cx);
                                notify_save(window, cx);
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.on_accent)
                                    .child("Save"),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{edit_key}-no-{pane_key}")))
                            .h(px(26.0))
                            .px(px(7.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .on_click(move |_ev, window, cx| {
                                stop_editing_text(pane_key, &cancel_key_btn);
                                notify_cancel(window, cx);
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(bt.text_muted)
                                    .child("Cancel"),
                            ),
                    ),
            )
            .into_any_element();
    }

    let font_mono = bt.font_mono.clone();
    let open_key = edit_key.clone();
    let pill_id = SharedString::from(format!("{edit_key}-pill-{pane_key}"));
    let display_str = if is_empty {
        placeholder.to_string()
    } else {
        display_value.to_string()
    };

    div()
        .w_full()
        .py(px(5.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_muted)
                .child(label.into()),
        )
        .child(
            div()
                .id(pill_id)
                .w(px(250.0))
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .bg(bt.input_bg)
                .border_1()
                .border_color(bt.border.opacity(0.65))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .on_click(move |_ev, window, cx| {
                    let val_for_input = initial_edit_value.clone();
                    let mono = font_mono.clone();
                    let input = cx.new(move |cx| {
                        let mut i = TextInput::new(placeholder, cx)
                            .with_font_size(px(11.5))
                            .with_font_family(mono);
                        i.set_value(val_for_input, cx);
                        i
                    });
                    input.update(cx, |i, cx| {
                        i.select_all_text(cx);
                        i.focus(window, cx);
                    });
                    start_editing_text(pane_key, open_key.clone(), input);
                    notify_ui(window, cx);
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.0))
                        .font_family(bt.font_mono.clone())
                        .text_color(if is_empty { bt.text_faint } else { bt.text })
                        .child(display_str),
                )
                .child(
                    bicons::icon(glyph::Pencil)
                        .size(px(10.5))
                        .text_color(bt.text_faint),
                ),
        )
        .into_any_element()
}

fn render_builtin_provider_row(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    prov: &PiProviderStatusSnapshot,
) -> AnyElement {
    let bt = ctx.bt;
    let pane_key = ctx.pane_key;
    let hover_bg = bt.element_hover;
    let prov_id = prov.id;
    let prov_name = prov.name;
    let expanded = is_provider_expanded(pane_key, prov_id);
    let is_default = pi.default_provider.eq_ignore_ascii_case(prov_id);

    let status_text = if prov.configured {
        match &prov.masked_credential {
            Some(hint) if !hint.is_empty() => format!("{} · {hint}", prov.source.badge_label()),
            _ => prov.source.badge_label().to_string(),
        }
    } else {
        "Not configured".to_string()
    };

    let dot_color = if prov.configured {
        bt.success
    } else {
        bt.text_faint.opacity(0.45)
    };

    let notify_toggle = ctx.notify_ui.clone();
    let header_oauth_btn: Option<AnyElement> = prov.oauth_label.map(|label| {
        let action_cb = ctx.provider_action.clone();
        let login_cmd = build_provider_login_command(prov_id, &ctx.app_settings.agent_config);
        div()
            .id(SharedString::from(format!(
                "pi-prov-oauth-{prov_id}-{pane_key}"
            )))
            .flex_none()
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .bg(if prov.configured {
                control_pill_bg(bt)
            } else {
                bt.accent.opacity(0.14)
            })
            .border_1()
            .border_color(if prov.configured {
                bt.border.opacity(0.70)
            } else {
                bt.accent.opacity(0.45)
            })
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .on_click(move |_ev, window, cx| {
                action_cb(
                    PiProviderModalAction::LaunchProviderLogin {
                        provider_id: prov_id.to_string(),
                        label: format!("{label} ({prov_id})"),
                        command: login_cmd.clone(),
                    },
                    window,
                    cx,
                );
                cx.stop_propagation();
            })
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if prov.configured { bt.text_muted } else { bt.accent })
                    .child(if prov.configured { "Re-auth" } else { label }),
            )
            .into_any_element()
    });

    let header = div()
        .id(SharedString::from(format!("pi-prov-hdr-{prov_id}-{pane_key}")))
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg.opacity(0.55)))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .on_click(move |_ev, window, cx| {
            toggle_provider_expanded(pane_key, prov_id);
            notify_toggle(window, cx);
            cx.stop_propagation();
        })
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
                        .gap(px(7.0))
                        .child(div().size(px(7.0)).rounded_full().bg(dot_color))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child(prov_name),
                        )
                        .child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(bt.surface_raised.opacity(0.65))
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_faint)
                                .child(prov_id),
                        )
                        .when(is_default, |el| {
                            el.child(
                                div()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(bt.accent.opacity(0.16))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.accent)
                                    .child("Default"),
                            )
                        }),
                )
                .child(
                    div()
                        .pl(px(14.0))
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .truncate()
                        .child(prov.description),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(if prov.configured {
                            bt.success.opacity(0.12)
                        } else {
                            bt.surface_raised.opacity(0.45)
                        })
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(if prov.configured {
                            bt.success
                        } else {
                            bt.text_faint
                        })
                        .child(status_text),
                )
                .when_some(header_oauth_btn, |el, btn| el.child(btn))
                .child(
                    bicons::icon(if expanded {
                        glyph::ChevronUp
                    } else {
                        glyph::ChevronDown
                    })
                    .size(px(12.0))
                    .text_color(bt.text_faint),
                ),
        );

    let drawer: Option<AnyElement> = expanded.then(|| {
        let mut fields: Vec<AnyElement> = Vec::new();

        // API key field for API-key & cloud providers
        if prov.kind != PiProviderKind::OAuthOnly {
            let key_label = match prov.kind {
                PiProviderKind::GoogleVertex => "Vertex API Key (optional)",
                PiProviderKind::AmazonBedrock => "Bedrock Bearer Token (optional)",
                _ => "API Key (~/.pi/agent/auth.json)",
            };
            let masked_display = if prov.has_stored_auth {
                prov.masked_credential
                    .as_deref()
                    .unwrap_or("Stored")
                    .to_string()
            } else {
                String::new()
            };
            let action_save = ctx.provider_action.clone();
            fields.push(pi_provider_inline_field(
                format!("pi-prov-key-{prov_id}"),
                pane_key,
                key_label,
                &masked_display,
                String::new(), // Never prefill raw secrets
                prov.key_placeholder,
                !prov.has_stored_auth,
                bt,
                ctx.notify_ui.clone(),
                move |val, window, cx| {
                    match save_pi_auth_api_key(prov_id, &val) {
                        Ok(_) => {
                            let msg = if val.trim().is_empty() {
                                format!("Cleared stored key for {prov_name}.")
                            } else {
                                format!("Saved credential for {prov_name} in ~/.pi/agent/auth.json (0600).")
                            };
                            set_provider_notice(pane_key, false, msg);
                            action_save(PiProviderModalAction::RefreshModels, window, cx);
                        }
                        Err(e) => {
                            set_provider_notice(pane_key, true, format!("Failed saving {prov_name}: {e}"));
                        }
                    }
                },
            ));
        }

        // Cloud-specific non-secret configuration fields
        match prov.kind {
            PiProviderKind::GoogleVertex => {
                let mut_proj = ctx.mutate.clone();
                let act_proj = ctx.provider_action.clone();
                fields.push(pi_provider_inline_field(
                    "pi-prov-vertex-project".to_string(),
                    pane_key,
                    "GCP Project ID (GOOGLE_CLOUD_PROJECT)",
                    &pi.providers.vertex_project,
                    pi.providers.vertex_project.clone(),
                    "my-gcp-project",
                    pi.providers.vertex_project.trim().is_empty(),
                    bt,
                    ctx.notify_ui.clone(),
                    move |val, window, cx| {
                        mut_proj(
                            Box::new(move |s| s.providers.vertex_project = val),
                            window,
                            cx,
                        );
                        set_provider_notice(pane_key, false, "Updated Google Vertex AI project ID.");
                        act_proj(PiProviderModalAction::RefreshModels, window, cx);
                    },
                ));

                let mut_loc = ctx.mutate.clone();
                let act_loc = ctx.provider_action.clone();
                fields.push(pi_provider_inline_field(
                    "pi-prov-vertex-location".to_string(),
                    pane_key,
                    "Location / Region (GOOGLE_CLOUD_LOCATION)",
                    &pi.providers.vertex_location,
                    pi.providers.vertex_location.clone(),
                    "us-central1 or global",
                    pi.providers.vertex_location.trim().is_empty(),
                    bt,
                    ctx.notify_ui.clone(),
                    move |val, window, cx| {
                        mut_loc(
                            Box::new(move |s| s.providers.vertex_location = val),
                            window,
                            cx,
                        );
                        set_provider_notice(pane_key, false, "Updated Google Vertex AI location.");
                        act_loc(PiProviderModalAction::RefreshModels, window, cx);
                    },
                ));

                let mut_sa = ctx.mutate.clone();
                let act_sa = ctx.provider_action.clone();
                fields.push(pi_provider_inline_field(
                    "pi-prov-vertex-sa".to_string(),
                    pane_key,
                    "Service Account JSON (optional)",
                    &pi.providers.vertex_credentials_path,
                    pi.providers.vertex_credentials_path.clone(),
                    "~/path/to/service-account.json",
                    pi.providers.vertex_credentials_path.trim().is_empty(),
                    bt,
                    ctx.notify_ui.clone(),
                    move |val, window, cx| {
                        mut_sa(
                            Box::new(move |s| s.providers.vertex_credentials_path = val),
                            window,
                            cx,
                        );
                        set_provider_notice(
                            pane_key,
                            false,
                            "Updated Google Vertex AI credentials path.",
                        );
                        act_sa(PiProviderModalAction::RefreshModels, window, cx);
                    },
                ));
            }
            PiProviderKind::AmazonBedrock => {
                let mut_prof = ctx.mutate.clone();
                let act_prof = ctx.provider_action.clone();
                fields.push(pi_provider_inline_field(
                    "pi-prov-bedrock-profile".to_string(),
                    pane_key,
                    "AWS Profile (AWS_PROFILE)",
                    &pi.providers.bedrock_profile,
                    pi.providers.bedrock_profile.clone(),
                    "default or work-sso",
                    pi.providers.bedrock_profile.trim().is_empty(),
                    bt,
                    ctx.notify_ui.clone(),
                    move |val, window, cx| {
                        mut_prof(
                            Box::new(move |s| s.providers.bedrock_profile = val),
                            window,
                            cx,
                        );
                        set_provider_notice(pane_key, false, "Updated Amazon Bedrock AWS profile.");
                        act_prof(PiProviderModalAction::RefreshModels, window, cx);
                    },
                ));

                let mut_reg = ctx.mutate.clone();
                let act_reg = ctx.provider_action.clone();
                fields.push(pi_provider_inline_field(
                    "pi-prov-bedrock-region".to_string(),
                    pane_key,
                    "AWS Region (AWS_REGION)",
                    &pi.providers.bedrock_region,
                    pi.providers.bedrock_region.clone(),
                    "us-east-1 or us-west-2",
                    pi.providers.bedrock_region.trim().is_empty(),
                    bt,
                    ctx.notify_ui.clone(),
                    move |val, window, cx| {
                        mut_reg(
                            Box::new(move |s| s.providers.bedrock_region = val),
                            window,
                            cx,
                        );
                        set_provider_notice(pane_key, false, "Updated Amazon Bedrock region.");
                        act_reg(PiProviderModalAction::RefreshModels, window, cx);
                    },
                ));
            }
            PiProviderKind::AzureOpenAi => {
                let mut_url = ctx.mutate.clone();
                let act_url = ctx.provider_action.clone();
                fields.push(pi_provider_inline_field(
                    "pi-prov-azure-base".to_string(),
                    pane_key,
                    "Endpoint URL or Resource Name",
                    &pi.providers.azure_base_url,
                    pi.providers.azure_base_url.clone(),
                    "https://your-resource.ai.azure.com",
                    pi.providers.azure_base_url.trim().is_empty(),
                    bt,
                    ctx.notify_ui.clone(),
                    move |val, window, cx| {
                        mut_url(
                            Box::new(move |s| s.providers.azure_base_url = val),
                            window,
                            cx,
                        );
                        set_provider_notice(pane_key, false, "Updated Azure OpenAI endpoint.");
                        act_url(PiProviderModalAction::RefreshModels, window, cx);
                    },
                ));

                let mut_ver = ctx.mutate.clone();
                let act_ver = ctx.provider_action.clone();
                fields.push(pi_provider_inline_field(
                    "pi-prov-azure-ver".to_string(),
                    pane_key,
                    "API Version (optional)",
                    &pi.providers.azure_api_version,
                    pi.providers.azure_api_version.clone(),
                    "v1",
                    pi.providers.azure_api_version.trim().is_empty(),
                    bt,
                    ctx.notify_ui.clone(),
                    move |val, window, cx| {
                        mut_ver(
                            Box::new(move |s| s.providers.azure_api_version = val),
                            window,
                            cx,
                        );
                        set_provider_notice(pane_key, false, "Updated Azure OpenAI API version.");
                        act_ver(PiProviderModalAction::RefreshModels, window, cx);
                    },
                ));

                let mut_map = ctx.mutate.clone();
                let act_map = ctx.provider_action.clone();
                fields.push(pi_provider_inline_field(
                    "pi-prov-azure-map".to_string(),
                    pane_key,
                    "Deployment Map (optional)",
                    &pi.providers.azure_deployment_map,
                    pi.providers.azure_deployment_map.clone(),
                    "gpt-5.4=my-deployment",
                    pi.providers.azure_deployment_map.trim().is_empty(),
                    bt,
                    ctx.notify_ui.clone(),
                    move |val, window, cx| {
                        mut_map(
                            Box::new(move |s| s.providers.azure_deployment_map = val),
                            window,
                            cx,
                        );
                        set_provider_notice(
                            pane_key,
                            false,
                            "Updated Azure deployment name map.",
                        );
                        act_map(PiProviderModalAction::RefreshModels, window, cx);
                    },
                ));
            }
            _ => {}
        }

        // Optional base URL / proxy override stored in ~/.pi/agent/models.json
        if prov.supports_base_url {
            let act_url = ctx.provider_action.clone();
            fields.push(pi_provider_inline_field(
                format!("pi-prov-url-{prov_id}"),
                pane_key,
                "Proxy / Base URL Override (models.json)",
                &prov.base_url,
                prov.base_url.clone(),
                "Provider default",
                prov.base_url.trim().is_empty(),
                bt,
                ctx.notify_ui.clone(),
                move |val, window, cx| match save_pi_provider_base_url(prov_id, &val) {
                    Ok(_) => {
                        let msg = if val.trim().is_empty() {
                            format!("Reset Base URL override for {prov_name}.")
                        } else {
                            format!("Saved Base URL for {prov_name} in ~/.pi/agent/models.json.")
                        };
                        set_provider_notice(pane_key, false, msg);
                        act_url(PiProviderModalAction::RefreshModels, window, cx);
                    }
                    Err(e) => {
                        set_provider_notice(
                            pane_key,
                            true,
                            format!("Failed saving Base URL for {prov_name}: {e}"),
                        );
                    }
                },
            ));
        }

        // Footer actions inside drawer
        let mut actions: Vec<AnyElement> = Vec::new();
        if prov.configured && !is_default {
            let mut_def = ctx.mutate.clone();
            let act_def = ctx.provider_action.clone();
            let notify_def = ctx.notify_ui.clone();
            actions.push(
                div()
                    .id(SharedString::from(format!(
                        "pi-prov-setdef-{prov_id}-{pane_key}"
                    )))
                    .h(px(24.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .bg(bt.accent.opacity(0.14))
                    .border_1()
                    .border_color(bt.accent.opacity(0.40))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .on_click(move |_ev, window, cx| {
                        mut_def(
                            Box::new(move |s| {
                                s.default_provider = prov_id.to_string();
                                s.default_model.clear();
                            }),
                            window,
                            cx,
                        );
                        set_provider_notice(
                            pane_key,
                            false,
                            format!("Set {prov_name} as default provider."),
                        );
                        act_def(PiProviderModalAction::RefreshModels, window, cx);
                        notify_def(window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.accent)
                            .child("Set as Default"),
                    )
                    .into_any_element(),
            );
        }

        if prov.has_stored_auth {
            let act_rm = ctx.provider_action.clone();
            let notify_rm = ctx.notify_ui.clone();
            actions.push(
                div()
                    .id(SharedString::from(format!(
                        "pi-prov-clear-{prov_id}-{pane_key}"
                    )))
                    .h(px(24.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .bg(bt.danger.opacity(0.10))
                    .border_1()
                    .border_color(bt.danger.opacity(0.32))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .on_click(move |_ev, window, cx| {
                        match remove_pi_auth_credential(prov_id) {
                            Ok(_) => {
                                set_provider_notice(
                                    pane_key,
                                    false,
                                    format!("Removed stored credential for {prov_name}."),
                                );
                                act_rm(PiProviderModalAction::RefreshModels, window, cx);
                            }
                            Err(e) => {
                                set_provider_notice(
                                    pane_key,
                                    true,
                                    format!("Failed removing {prov_name}: {e}"),
                                );
                            }
                        }
                        notify_rm(window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.danger)
                            .child("Sign out / Clear key"),
                    )
                    .into_any_element(),
            );
        }

        div()
            .w_full()
            .px(px(14.0))
            .pb(px(12.0))
            .pt(px(2.0))
            .child(
                div()
                    .w_full()
                    .pl(px(12.0))
                    .pr(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(nested_card_bg(bt))
                    .border_l_2()
                    .border_color(if prov.configured {
                        bt.success.opacity(0.55)
                    } else {
                        bt.accent.opacity(0.45)
                    })
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .children(fields)
                    .when(!actions.is_empty(), |el| {
                        el.child(
                            div()
                                .pt(px(6.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .children(actions),
                        )
                    }),
            )
            .into_any_element()
    });

    div()
        .w_full()
        .flex()
        .flex_col()
        .child(header)
        .when_some(drawer, |el, d| el.child(d))
        .into_any_element()
}

fn render_custom_provider_row(
    ctx: &RenderCtx<'_>,
    entry: &PiCustomProviderEntry,
) -> AnyElement {
    let bt = ctx.bt;
    let pane_key = ctx.pane_key;
    let hover_bg = bt.element_hover;
    let custom_key = format!("custom:{}", entry.id);
    let expanded = is_provider_expanded(pane_key, &custom_key);

    let id_for_toggle = custom_key.clone();
    let notify_toggle = ctx.notify_ui.clone();
    let id_for_rm = entry.id.clone();
    let act_rm = ctx.provider_action.clone();
    let notify_rm = ctx.notify_ui.clone();

    let header = div()
        .id(SharedString::from(format!(
            "pi-cprov-hdr-{}-{pane_key}",
            entry.id
        )))
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg.opacity(0.55)))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .on_click(move |_ev, window, cx| {
            toggle_provider_expanded(pane_key, &id_for_toggle);
            notify_toggle(window, cx);
            cx.stop_propagation();
        })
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
                        .gap(px(7.0))
                        .child(div().size(px(7.0)).rounded_full().bg(bt.accent))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child(entry.id.clone()),
                        )
                        .child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(bt.surface_raised.opacity(0.65))
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_faint)
                                .child(entry.api.clone()),
                        ),
                )
                .child(
                    div()
                        .pl(px(14.0))
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text_muted)
                        .truncate()
                        .child(if entry.base_url.is_empty() {
                            "No base URL set".to_string()
                        } else {
                            entry.base_url.clone()
                        }),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(bt.surface_raised.opacity(0.55))
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text_muted)
                        .child(format!(
                            "{} model{}",
                            entry.models.len(),
                            if entry.models.len() == 1 { "" } else { "s" }
                        )),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "pi-cprov-rm-{}-{pane_key}",
                            entry.id
                        )))
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(bt.danger.opacity(0.10))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .on_click(move |_ev, window, cx| {
                            match remove_pi_custom_provider(&id_for_rm) {
                                Ok(_) => {
                                    set_provider_notice(
                                        pane_key,
                                        false,
                                        format!("Removed custom endpoint `{id_for_rm}`."),
                                    );
                                    act_rm(PiProviderModalAction::RefreshModels, window, cx);
                                }
                                Err(e) => {
                                    set_provider_notice(
                                        pane_key,
                                        true,
                                        format!("Failed removing `{id_for_rm}`: {e}"),
                                    );
                                }
                            }
                            notify_rm(window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(bt.danger)
                                .child("Remove"),
                        ),
                )
                .child(
                    bicons::icon(if expanded {
                        glyph::ChevronUp
                    } else {
                        glyph::ChevronDown
                    })
                    .size(px(12.0))
                    .text_color(bt.text_faint),
                ),
        );

    let drawer: Option<AnyElement> = expanded.then(|| {
        let id_url = entry.id.clone();
        let api_url = entry.api.clone();
        let models_url = entry.models.clone();
        let act_url = ctx.provider_action.clone();
        let url_field = pi_provider_inline_field(
            format!("pi-cprov-url-{}", entry.id),
            pane_key,
            "Base URL",
            &entry.base_url,
            entry.base_url.clone(),
            "http://localhost:11434/v1",
            entry.base_url.trim().is_empty(),
            bt,
            ctx.notify_ui.clone(),
            move |val, window, cx| {
                match upsert_pi_custom_provider(&id_url, &val, &api_url, None, &models_url) {
                    Ok(_) => {
                        set_provider_notice(pane_key, false, format!("Updated `{id_url}` Base URL."));
                        act_url(PiProviderModalAction::RefreshModels, window, cx);
                    }
                    Err(e) => set_provider_notice(pane_key, true, e),
                }
            },
        );

        let id_key = entry.id.clone();
        let url_key = entry.base_url.clone();
        let api_key_proto = entry.api.clone();
        let models_key = entry.models.clone();
        let act_key = ctx.provider_action.clone();
        let key_display = entry.masked_api_key.as_deref().unwrap_or("");
        let key_field = pi_provider_inline_field(
            format!("pi-cprov-key-{}", entry.id),
            pane_key,
            "API Key ($ENV, !cmd, or literal)",
            key_display,
            String::new(),
            "ollama or $API_KEY",
            !entry.has_api_key,
            bt,
            ctx.notify_ui.clone(),
            move |val, window, cx| {
                match upsert_pi_custom_provider(
                    &id_key,
                    &url_key,
                    &api_key_proto,
                    Some(&val),
                    &models_key,
                ) {
                    Ok(_) => {
                        set_provider_notice(pane_key, false, format!("Updated `{id_key}` API key."));
                        act_key(PiProviderModalAction::RefreshModels, window, cx);
                    }
                    Err(e) => set_provider_notice(pane_key, true, e),
                }
            },
        );

        let models_csv = entry.models.join(", ");
        let id_mod = entry.id.clone();
        let url_mod = entry.base_url.clone();
        let api_mod = entry.api.clone();
        let act_mod = ctx.provider_action.clone();
        let models_field = pi_provider_inline_field(
            format!("pi-cprov-models-{}", entry.id),
            pane_key,
            "Models (comma-separated IDs)",
            &models_csv,
            models_csv.clone(),
            "qwen2.5-coder:7b, llama3.3:70b",
            models_csv.trim().is_empty(),
            bt,
            ctx.notify_ui.clone(),
            move |val, window, cx| {
                let parsed: Vec<String> = val
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                match upsert_pi_custom_provider(&id_mod, &url_mod, &api_mod, None, &parsed) {
                    Ok(_) => {
                        set_provider_notice(pane_key, false, format!("Updated `{id_mod}` models."));
                        act_mod(PiProviderModalAction::RefreshModels, window, cx);
                    }
                    Err(e) => set_provider_notice(pane_key, true, e),
                }
            },
        );

        // API Protocol selector pills
        const CUSTOM_APIS: &[(&str, &str)] = &[
            ("openai-completions", "OpenAI Chat"),
            ("openai-responses", "OpenAI Responses"),
            ("anthropic-messages", "Anthropic"),
            ("google-generative-ai", "Google Gemini"),
        ];
        let mut proto_pills = Vec::new();
        for &(api_val, api_label) in CUSTOM_APIS {
            let active = entry.api.eq_ignore_ascii_case(api_val);
            let id_p = entry.id.clone();
            let url_p = entry.base_url.clone();
            let models_p = entry.models.clone();
            let act_p = ctx.provider_action.clone();
            let notify_p = ctx.notify_ui.clone();
            proto_pills.push(
                div()
                    .id(SharedString::from(format!(
                        "pi-cprov-api-{}-{api_val}-{pane_key}",
                        entry.id
                    )))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .bg(if active {
                        bt.accent.opacity(0.18)
                    } else {
                        control_pill_bg(bt)
                    })
                    .border_1()
                    .border_color(if active {
                        bt.accent.opacity(0.55)
                    } else {
                        bt.border.opacity(0.65)
                    })
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .on_click(move |_ev, window, cx| {
                        match upsert_pi_custom_provider(&id_p, &url_p, api_val, None, &models_p) {
                            Ok(_) => {
                                set_provider_notice(
                                    pane_key,
                                    false,
                                    format!("Switched `{id_p}` API protocol to {api_val}."),
                                );
                                act_p(PiProviderModalAction::RefreshModels, window, cx);
                            }
                            Err(e) => set_provider_notice(pane_key, true, e),
                        }
                        notify_p(window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { bt.accent } else { bt.text_muted })
                            .child(api_label),
                    ),
            );
        }

        div()
            .w_full()
            .px(px(14.0))
            .pb(px(12.0))
            .pt(px(2.0))
            .child(
                div()
                    .w_full()
                    .pl(px(12.0))
                    .pr(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(nested_card_bg(bt))
                    .border_l_2()
                    .border_color(bt.accent.opacity(0.5))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(url_field)
                    .child(
                        div()
                            .w_full()
                            .py(px(4.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text_muted)
                                    .child("API Protocol"),
                            )
                            .child(div().flex().flex_wrap().gap(px(5.0)).children(proto_pills)),
                    )
                    .child(key_field)
                    .child(models_field),
            )
            .into_any_element()
    });

    div()
        .w_full()
        .flex()
        .flex_col()
        .child(header)
        .when_some(drawer, |el, d| el.child(d))
        .into_any_element()
}

fn build_connected_providers_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    out: &mut Vec<AnyElement>,
    hits: &mut usize,
    prefix: bool,
) {
    let bt = ctx.bt;
    let pane_key = ctx.pane_key;
    let hover_bg = bt.element_hover;
    let cat = PiSettingsCategory::Providers;

    let statuses = inspect_pi_providers_status(pi);
    let ready_count = statuses.iter().filter(|s| s.configured).count();
    let total_count = statuses.len();

    // Overview bar + feedback banner (shown in non-search Providers tab)
    if !prefix {
        let act_refresh = ctx.provider_action.clone();
        let notify_refresh = ctx.notify_ui.clone();
        let open_auth_cb = ctx.open_file.clone();
        let open_models_cb = ctx.open_file.clone();

        out.push(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(10.0))
                .bg(section_card_bg(bt))
                .border_1()
                .border_color(bt.border.opacity(0.65))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child(format!("{ready_count} of {total_count} providers connected")),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child("Configure multiple providers simultaneously — keys save to ~/.pi/agent/auth.json (0600)"),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("pi-prov-refresh-{pane_key}")))
                                .h(px(26.0))
                                .px(px(9.0))
                                .rounded(px(6.0))
                                .bg(bt.accent.opacity(0.14))
                                .border_1()
                                .border_color(bt.accent.opacity(0.40))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .on_click(move |_ev, window, cx| {
                                    set_provider_notice(
                                        pane_key,
                                        false,
                                        "Refreshing available models across all connected providers…",
                                    );
                                    act_refresh(PiProviderModalAction::RefreshModels, window, cx);
                                    notify_refresh(window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    bicons::icon(glyph::RefreshCw)
                                        .size(px(11.0))
                                        .text_color(bt.accent),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.accent)
                                        .child("Refresh Models"),
                                ),
                        )
                        .when_some(global_pi_auth_path(), |el, path| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!("pi-open-auth-{pane_key}")))
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(control_pill_bg(bt))
                                    .border_1()
                                    .border_color(bt.border.opacity(0.70))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .on_click(move |_ev, window, cx| {
                                        open_auth_cb(path.clone(), window, cx);
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(bt.text_muted)
                                            .child("auth.json"),
                                    ),
                            )
                        })
                        .when_some(global_pi_models_path(), |el, path| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!("pi-open-models-{pane_key}")))
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(control_pill_bg(bt))
                                    .border_1()
                                    .border_color(bt.border.opacity(0.70))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .on_click(move |_ev, window, cx| {
                                        open_models_cb(path.clone(), window, cx);
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(bt.text_muted)
                                            .child("models.json"),
                                    ),
                            )
                        }),
                )
                .into_any_element(),
        );
    }
    let notice_index = out.len();

    // Built-in providers list
    let mut provider_rows = Vec::new();
    for prov in &statuses {
        let search_extra = format!(
            "{} {} {} {}",
            prov.id,
            prov.source.badge_label(),
            prov.oauth_label.unwrap_or(""),
            prov.base_url
        );
        if !matches_search_query(
            ctx.query,
            cat.label(),
            "Connected Providers",
            prov.name,
            &format!("{} {search_extra}", prov.description),
        ) {
            continue;
        }
        provider_rows.push(render_builtin_provider_row(ctx, pi, prov));
    }
    if !provider_rows.is_empty() {
        *hits += provider_rows.len();
        let title = if prefix {
            format!("{} · Connected Providers", cat.label())
        } else {
            "Connected Providers".to_string()
        };
        out.push(pi_section(title, provider_rows, bt));
    }

    // Custom Compatible Endpoints (~/.pi/agent/models.json)
    let custom_providers = list_pi_custom_providers();
    let custom_matches_search = ctx.query.is_empty()
        || matches_search_query(
            ctx.query,
            cat.label(),
            "Custom Endpoints",
            "Ollama LM Studio vLLM LiteLLM Custom OpenAI Anthropic Google Endpoint",
            "models.json local compatible proxy baseUrl",
        )
        || custom_providers.iter().any(|c| {
            matches_search_query(
                ctx.query,
                cat.label(),
                "Custom Endpoints",
                &c.id,
                &format!("{} {} {}", c.base_url, c.api, c.models.join(" ")),
            )
        });

    if custom_matches_search {
        let mut custom_rows: Vec<AnyElement> = Vec::new();

        struct CustomProviderPreset {
            btn_label: &'static str,
            id: &'static str,
            url: &'static str,
            api: &'static str,
            key: &'static str,
            models: &'static [&'static str],
        }
        const PRESETS: &[CustomProviderPreset] = &[
            CustomProviderPreset {
                btn_label: "+ Ollama",
                id: "ollama",
                url: "http://localhost:11434/v1",
                api: "openai-completions",
                key: "ollama",
                models: &["qwen2.5-coder:7b"],
            },
            CustomProviderPreset {
                btn_label: "+ LM Studio",
                id: "lm-studio",
                url: "http://localhost:1234/v1",
                api: "openai-completions",
                key: "lm-studio",
                models: &["local-model"],
            },
            CustomProviderPreset {
                btn_label: "+ Custom Endpoint",
                id: "custom-openai",
                url: "https://api.example.com/v1",
                api: "openai-completions",
                key: "$CUSTOM_API_KEY",
                models: &["model-id"],
            },
        ];
        let mut preset_btns = Vec::new();
        for preset in PRESETS {
            let btn_label = preset.btn_label;
            let preset_id = preset.id;
            let preset_url = preset.url;
            let preset_api = preset.api;
            let preset_key = preset.key;
            let preset_models = preset.models;
            let act_add = ctx.provider_action.clone();
            let notify_add = ctx.notify_ui.clone();
            let existing_ids: Vec<String> = custom_providers.iter().map(|c| c.id.clone()).collect();
            preset_btns.push(
                div()
                    .id(SharedString::from(format!(
                        "pi-cprov-add-{preset_id}-{pane_key}"
                    )))
                    .h(px(25.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .bg(control_pill_bg(bt))
                    .border_1()
                    .border_color(bt.border.opacity(0.75))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .on_click(move |_ev, window, cx| {
                        let mut target_id = preset_id.to_string();
                        if existing_ids.iter().any(|x| x == &target_id) {
                            let mut n = 2usize;
                            while existing_ids.iter().any(|x| x == &format!("{preset_id}-{n}")) {
                                n += 1;
                            }
                            target_id = format!("{preset_id}-{n}");
                        }
                        let models_vec: Vec<String> =
                            preset_models.iter().map(|s| (*s).to_string()).collect();
                        match upsert_pi_custom_provider(
                            &target_id,
                            preset_url,
                            preset_api,
                            Some(preset_key),
                            &models_vec,
                        ) {
                            Ok(_) => {
                                expand_provider(pane_key, &format!("custom:{target_id}"));
                                set_provider_notice(
                                    pane_key,
                                    false,
                                    format!("Added `{target_id}` to ~/.pi/agent/models.json."),
                                );
                                act_add(PiProviderModalAction::RefreshModels, window, cx);
                            }
                            Err(e) => set_provider_notice(pane_key, true, e),
                        }
                        notify_add(window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child(btn_label),
                    ),
            );
        }

        custom_rows.push(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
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
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("Add OpenAI-, Anthropic-, or Google-compatible endpoint"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child("Connect Ollama, LM Studio, vLLM, LiteLLM, or private gateways via ~/.pi/agent/models.json"),
                        ),
                )
                .child(div().flex_none().flex().items_center().gap(px(6.0)).children(preset_btns))
                .into_any_element(),
        );

        for entry in &custom_providers {
            custom_rows.push(render_custom_provider_row(ctx, entry));
        }

        *hits += custom_rows.len();
        let title = if prefix {
            format!("{} · Custom Endpoints (models.json)", cat.label())
        } else {
            "Custom Endpoints (models.json)".to_string()
        };
        out.push(pi_section(title, custom_rows, bt));
    }
    if (!prefix || out.len() > notice_index)
        && let Some((is_err, msg)) = provider_notice_for_pane(pane_key)
    {
        out.insert(
            notice_index,
            div()
                .w_full()
                .px(px(12.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .bg(if is_err {
                    bt.danger.opacity(0.12)
                } else {
                    bt.success.opacity(0.10)
                })
                .border_1()
                .border_color(if is_err {
                    bt.danger.opacity(0.35)
                } else {
                    bt.success.opacity(0.30)
                })
                .text_size(px(11.5))
                .text_color(if is_err { bt.danger } else { bt.text })
                .child(msg)
                .into_any_element(),
        );
    }
}

fn build_providers_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let p = &pi.providers;
    let d = &def.providers;
    let cat = PiSettingsCategory::Providers;

    build_connected_providers_sections(ctx, pi, &mut out, &mut hits, prefix);

    // Protocol & Cache
    let mut sec = SectionCollector::new(ctx, cat, "Protocol & Cache");
    sec.segmented(
        "transport",
        "Transport",
        "Streaming wire transport negotiated with compatible LLM providers",
        &[
            ("auto", "Auto"),
            ("sse", "SSE"),
            ("websocket", "WS"),
            ("websocket-cached", "WS Cached"),
        ],
        pi.transport.json_value(),
        def.transport.json_value(),
        |s, v| {
            if let Some(tr) = PiTransport::from_str_lossy(v) {
                s.transport = tr;
            }
        },
    );
    sec.dropdown(
        "cache-warming",
        "Cache Warming",
        "Keep provider prompt caches hot during pauses (Off, Idle, or Streaming)",
        &p.cache_warming,
        &d.cache_warming,
        CACHE_WARMING_MODES,
        |s, v| s.providers.cache_warming = v.to_string(),
    );
    sec.push_into(&mut out, &mut hits, prefix);

    // Timeouts & Privacy
    let mut sec = SectionCollector::new(ctx, cat, "Timeouts & Privacy");
    {
        let cur = p.stream_idle_timeout_secs;
        let def_val = d.stream_idle_timeout_secs;
        let (can_dec, can_inc) = discrete_step_bounds(cur, STREAM_IDLE_TIMEOUT_STEPS);
        let prev = discrete_prev(cur, STREAM_IDLE_TIMEOUT_STEPS);
        let next = discrete_next(cur, STREAM_IDLE_TIMEOUT_STEPS);
        let lbl = if cur == 0 {
            "Disabled".to_string()
        } else {
            format_i32_unit_or_auto(cur, "s")
        };
        sec.stepper(
            "stream-idle-timeout",
            "Stream Idle Timeout",
            "Maximum gap between consecutive stream chunks before reconnecting (httpIdleTimeoutMs)",
            lbl,
            can_dec,
            can_inc,
            cur != def_val,
            move |s| s.providers.stream_idle_timeout_secs = prev,
            move |s| s.providers.stream_idle_timeout_secs = next,
            move |s| s.providers.stream_idle_timeout_secs = def_val,
        );
    }
    sec.toggle(
        "hide-secrets",
        "Hide Secrets",
        "Redact API keys, tokens, and private keys from tool output results",
        p.hide_secrets,
        p.hide_secrets != d.hide_secrets,
        |s| s.providers.hide_secrets = !s.providers.hide_secrets,
    );
    sec.push_into(&mut out, &mut hits, prefix);

    (out, hits)
}

// ---------------------------------------------------------------------------
// Plugins -> Installed
// ---------------------------------------------------------------------------

fn add_configured_packages(settings: &mut PiSettings, specs: &str) {
    for spec in specs.split(',') {
        let spec = spec.trim().trim_start_matches('!').trim();
        if spec.is_empty() {
            continue;
        }
        settings.disabled_packages.retain(|p| p != spec);
        if !settings.packages.iter().any(|p| p == spec) {
            settings.packages.push(spec.to_owned());
        }
    }
}

fn build_installed_plugins_sections(
    ctx: &RenderCtx<'_>,
    pi: &PiSettings,
    def: &PiSettings,
    resources: &PiResourceDiscovery,
    prefix: bool,
) -> (Vec<AnyElement>, usize) {
    let mut out = Vec::new();
    let mut hits = 0usize;
    let cat = PiSettingsCategory::InstalledPlugins;
    let bt = ctx.bt;
    let pane_key = ctx.pane_key;

    // Resource Overview Bar (only in non-search view)
    if !prefix {
        let stats = [
            ("Packages", pi.packages.len() + pi.disabled_packages.len()),
            ("Extensions", resources.extensions.len()),
            ("Skills", resources.skills.len()),
            ("Prompts", resources.prompts.len()),
            ("Themes", resources.themes.len()),
        ];
        let stat_pills: Vec<AnyElement> = stats
            .into_iter()
            .map(|(label, count)| {
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(9.0))
                    .bg(section_card_bg(bt))
                    .border_1()
                    .border_color(bt.border.opacity(0.65))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_family(bt.font_mono.clone())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if count > 0 { bt.text } else { bt.text_faint })
                            .child(count.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child(label),
                    )
                    .into_any_element()
            })
            .collect();

        out.push(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .children(stat_pills)
                .into_any_element(),
        );
    }

    // Existing files are listed in Studio's Discovered Configs.
    let mut sec = SectionCollector::new(ctx, cat, "Unavailable Settings Files");
    for (title, path) in [
        (
            "Global Emu Settings",
            resources
                .global_settings_path
                .as_deref()
                .filter(|_| !resources.global_settings_exists),
        ),
        (
            "Project Emu Settings",
            (!resources.project_settings_exists
                && !resources.project_settings_path.as_os_str().is_empty())
            .then_some(resources.project_settings_path.as_path()),
        ),
    ] {
        if let Some(path) = path {
            let label = shorten_path_label(path);
            sec.custom(title, &label, || {
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .child(row_label_block(title, label.as_str(), false, Some("Not created"), bt))
                    .into_any_element()
            });
        }
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // Actionable Configured Packages (add, enable/disable cleanly without `!` prefix, remove)
    {
        let mut sec = SectionCollector::new(ctx, cat, "Configured Packages");
        let hover_bg = bt.element_hover;

        let mut combined_pkgs: Vec<(String, bool)> = Vec::new();
        for pkg in &pi.packages {
            if let Some(rest) = pkg.strip_prefix('!') {
                if !rest.is_empty() {
                    combined_pkgs.push((rest.to_string(), true));
                }
            } else if !pkg.is_empty() {
                combined_pkgs.push((pkg.clone(), false));
            }
        }
        for pkg in &pi.disabled_packages {
            let clean = pkg.trim_start_matches('!').trim();
            if !clean.is_empty() && !combined_pkgs.iter().any(|(name, _)| name == clean) {
                combined_pkgs.push((clean.to_string(), true));
            }
        }

        for (idx, (display_name, is_disabled)) in combined_pkgs.iter().enumerate() {
            let is_disabled = *is_disabled;
            let display_name_for_row = display_name.clone();
            let mutate_tog = ctx.mutate.clone();
            let mutate_rm = ctx.mutate.clone();
            let pkg_for_tog = display_name.clone();
            let pkg_for_rm = display_name.clone();
            sec.custom(display_name, "Configured Emu package", move || {
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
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
                                bicons::icon(glyph::Plug)
                                    .size(px(13.0))
                                    .text_color(if is_disabled {
                                        bt.text_faint
                                    } else {
                                        bt.accent
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_family(bt.font_mono.clone())
                                    .text_color(if is_disabled {
                                        bt.text_faint
                                    } else {
                                        bt.text
                                    })
                                    .child(display_name_for_row),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(pi_switch_pill(
                                SharedString::from(format!("pi-pkg-tog-{idx}-{pane_key}")),
                                !is_disabled,
                                bt,
                                move |_ev, window, cx| {
                                    let target = pkg_for_tog.clone();
                                    mutate_tog(
                                        Box::new(move |s| {
                                            if is_disabled {
                                                s.disabled_packages.retain(|p| p != &target);
                                                s.packages.retain(|p| {
                                                    p.trim_start_matches('!') != target
                                                });
                                                if !s.packages.contains(&target) {
                                                    s.packages.push(target);
                                                }
                                            } else {
                                                s.packages.retain(|p| {
                                                    p.trim_start_matches('!') != target
                                                });
                                                if !s.disabled_packages.contains(&target) {
                                                    s.disabled_packages.push(target);
                                                }
                                            }
                                        }),
                                        window,
                                        cx,
                                    );
                                },
                            ))
                            .child(
                                div()
                                    .id(SharedString::from(format!("pi-pkg-rm-{idx}-{pane_key}")))
                                    .size(px(26.0))
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(move |_ev, window, cx| {
                                        let target = pkg_for_rm.clone();
                                        mutate_rm(
                                            Box::new(move |s| {
                                                s.packages.retain(|p| {
                                                    p.trim_start_matches('!') != target
                                                });
                                                s.disabled_packages.retain(|p| p != &target);
                                            }),
                                            window,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        bicons::icon(glyph::Trash)
                                            .size(px(12.5))
                                            .text_color(bt.text_muted),
                                    ),
                            ),
                    )
                    .into_any_element()
            });
        }

        // Inline Add Package row
        let has_any_pkgs = !combined_pkgs.is_empty();
        let mutate_add = ctx.mutate.clone();
        let notify_pkg = ctx.notify_ui.clone();
        sec.custom(
            "Add Package",
            "Add comma-separated npm packages, git repositories, or local plugin paths",
            move || {
                if let Some(input_entity) = adding_package_input(pane_key) {
                    let save_input = input_entity.clone();
                    let key_input = input_entity.clone();
                    let mutate_btn = mutate_add.clone();
                    let mutate_kbd = mutate_add;
                    let notify_kbd = notify_pkg.clone();
                    let notify_save = notify_pkg.clone();
                    let notify_cancel = notify_pkg;
                    div()
                        .id(("pi-pkg-add-editor", pane_key))
                        .w_full()
                        .px(px(14.0))
                        .py(px(10.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .capture_key_down(move |ev: &KeyDownEvent, window, cx| {
                            let ks = &ev.keystroke;
                            let plain = !ks.modifiers.platform
                                && !ks.modifiers.control
                                && !ks.modifiers.alt
                                && !ks.modifiers.shift;
                            if plain && ks.key.as_str() == "enter" {
                                let val = key_input.read(cx).value().trim().to_string();
                                stop_adding_package(pane_key);
                                if !val.is_empty() {
                                    mutate_kbd(
                                        Box::new(move |s| add_configured_packages(s, &val)),
                                        window,
                                        cx,
                                    );
                                }
                                notify_kbd(window, cx);
                                cx.stop_propagation();
                            } else if plain && ks.key.as_str() == "escape" {
                                stop_adding_package(pane_key);
                                notify_kbd(window, cx);
                                cx.stop_propagation();
                            }
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(7.0))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.accent)
                                .flex()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(input_entity)),
                        )
                        .child(
                            div()
                                .id(("pi-pkg-add-save", pane_key))
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(7.0))
                                .bg(bt.accent)
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(move |_ev, window, cx| {
                                    let val = save_input.read(cx).value().trim().to_string();
                                    stop_adding_package(pane_key);
                                    if !val.is_empty() {
                                        mutate_btn(
                                            Box::new(move |s| add_configured_packages(s, &val)),
                                            window,
                                            cx,
                                        );
                                    }
                                    notify_save(window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.on_accent)
                                        .child("Add"),
                                ),
                        )
                        .child(
                            div()
                                .id(("pi-pkg-add-cancel", pane_key))
                                .h(px(28.0))
                                .px(px(8.0))
                                .rounded(px(7.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(move |_ev, window, cx| {
                                    stop_adding_package(pane_key);
                                    notify_cancel(window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(bt.text_muted)
                                        .child("Cancel"),
                                ),
                        )
                        .into_any_element()
                } else {
                    let mono = bt.font_mono.clone();
                    let notify_open = notify_pkg;
                    div()
                        .w_full()
                        .px(px(14.0))
                        .py(px(10.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(bt.text_muted)
                                .child(if !has_any_pkgs {
                                    "No packages configured in settings.json"
                                } else {
                                    "Add more npm, git, or local packages"
                                }),
                        )
                        .child(
                            div()
                                .id(("pi-pkg-add-open", pane_key))
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(7.0))
                                .bg(control_pill_bg(bt))
                                .border_1()
                                .border_color(bt.border.opacity(0.75))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .on_click(move |_ev, window, cx| {
                                    let font = mono.clone();
                                    let input = cx.new(move |cx| {
                                        TextInput::new("npm:@scope/pkg, ./local-plugin", cx)
                                            .with_font_size(px(12.0))
                                            .with_font_family(font)
                                    });
                                    input.update(cx, |i, cx| i.focus(window, cx));
                                    start_adding_package(pane_key, input);
                                    notify_open(window, cx);
                                    cx.stop_propagation();
                                })
                                .child(
                                    bicons::icon(glyph::Plus)
                                        .size(px(12.0))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .child("Add package"),
                                ),
                        )
                        .into_any_element()
                }
            },
        );
        sec.push_into(&mut out, &mut hits, prefix);
    }

    let mut sec = SectionCollector::new(ctx, cat, "Configured Resource Paths");
    for (id, title, description, values, defaults, assign) in [
        (
            "extension-paths",
            "Extension Paths",
            "Comma-separated TypeScript extension paths or package specs Emu loads",
            &pi.extensions,
            &def.extensions,
            (|s: &mut PiSettings, values| s.extensions = values) as fn(&mut PiSettings, Vec<String>),
        ),
        (
            "skill-paths",
            "Skill Paths",
            "Comma-separated directories Emu loads skills from",
            &pi.skills,
            &def.skills,
            |s, values| s.skills = values,
        ),
        (
            "prompt-paths",
            "Prompt Paths",
            "Comma-separated slash prompt template paths Emu loads",
            &pi.prompts,
            &def.prompts,
            |s, values| s.prompts = values,
        ),
    ] {
        sec.text(
            id,
            title,
            description,
            &values.join(", "),
            &defaults.join(", "),
            "None configured",
            move |s, value| {
                assign(
                    s,
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|part| !part.is_empty())
                        .map(str::to_owned)
                        .collect(),
                );
            },
        );
    }
    sec.push_into(&mut out, &mut hits, prefix);

    // Discovered resource groups
    push_discovered_resource_section(
        ctx,
        &mut out,
        &mut hits,
        prefix,
        "Extensions",
        "ext",
        glyph::Puzzle,
        &resources.extensions,
        "No extensions discovered in ~/.pi/agent/extensions or .pi/extensions",
    );
    push_discovered_resource_section(
        ctx,
        &mut out,
        &mut hits,
        prefix,
        "Skills",
        "skill",
        glyph::Sparkles,
        &resources.skills,
        "No skills discovered in ~/.pi/agent/skills or .pi/skills",
    );
    push_discovered_resource_section(
        ctx,
        &mut out,
        &mut hits,
        prefix,
        "Prompts",
        "prompt",
        glyph::BookOpen,
        &resources.prompts,
        "No prompts discovered in ~/.pi/agent/prompts or .pi/prompts",
    );
    push_discovered_resource_section(
        ctx,
        &mut out,
        &mut hits,
        prefix,
        "Themes",
        "theme",
        glyph::Palette,
        &resources.themes,
        "No custom themes discovered in ~/.pi/agent/themes or .pi/themes",
    );

    (out, hits)
}

#[allow(clippy::too_many_arguments)]
fn push_discovered_resource_section(
    ctx: &RenderCtx<'_>,
    out: &mut Vec<AnyElement>,
    hits: &mut usize,
    prefix: bool,
    section_title: &'static str,
    key_prefix: &'static str,
    icon_bytes: &'static [u8],
    paths: &[PathBuf],
    empty_message: &'static str,
) {
    let mut sec = SectionCollector::new(ctx, PiSettingsCategory::InstalledPlugins, section_title);
    if paths.is_empty() {
        if prefix {
            return;
        }
        let bt = ctx.bt;
        sec.custom(section_title, empty_message, move || {
            div()
                .w_full()
                .px(px(14.0))
                .py(px(12.0))
                .text_size(px(12.0))
                .text_color(bt.text_faint)
                .child(empty_message)
                .into_any_element()
        });
    } else {
        for (idx, path) in paths.iter().enumerate() {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("resource")
                .to_string();
            let subtitle = shorten_path_label(path);
            let target = path.clone();
            let open = ctx.open_file.clone();
            let bt = ctx.bt;
            let pane_key = ctx.pane_key;
            let name_for_row = name.clone();
            let subtitle_for_row = subtitle.clone();
            sec.custom(&name, &subtitle, move || {
                resource_file_row(
                    SharedString::from(format!("pi-res-{key_prefix}-{idx}")),
                    pane_key,
                    icon_bytes,
                    name_for_row,
                    subtitle_for_row,
                    None,
                    true,
                    bt,
                    move |_ev, window, cx| {
                        open(target.clone(), window, cx);
                        cx.stop_propagation();
                    },
                )
            });
        }
    }
    if sec.rows.is_empty() {
        return;
    }
    *hits += sec.rows.len();
    let heading = if prefix {
        format!("{} · {}", sec.category.label(), sec.section_title)
    } else if paths.is_empty() {
        sec.section_title.to_string()
    } else {
        format!("{} ({})", sec.section_title, paths.len())
    };
    out.push(pi_section(heading, sec.rows, sec.ctx.bt));
}

#[allow(clippy::too_many_arguments)]
fn resource_file_row(
    id_prefix: SharedString,
    pane_key: u64,
    icon_bytes: &'static [u8],
    title: impl Into<SharedString>,
    path_label: impl Into<SharedString>,
    status_badge: Option<&'static str>,
    accent_status: bool,
    bt: &BezelTheme,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;

    div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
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
                .gap(px(10.0))
                .child(
                    bicons::icon(icon_bytes)
                        .size(px(14.0))
                        .text_color(bt.text_muted),
                )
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
                                        .text_color(bt.text)
                                        .truncate()
                                        .child(title.into()),
                                )
                                .when_some(status_badge, |el, badge| {
                                    el.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(if accent_status {
                                                bt.accent.opacity(0.14)
                                            } else {
                                                bt.input_bg
                                            })
                                            .text_size(px(10.5))
                                            .font_family(bt.font_mono.clone())
                                            .text_color(if accent_status {
                                                bt.accent
                                            } else {
                                                bt.text_faint
                                            })
                                            .child(badge),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_family(bt.font_mono.clone())
                                .text_color(bt.text_faint)
                                .truncate()
                                .child(path_label.into()),
                        ),
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id_prefix}-{pane_key}")))
                .flex_none()
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .bg(control_pill_bg(bt))
                .border_1()
                .border_color(bt.border.opacity(0.75))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .gap(px(5.0))
                .on_click(on_open)
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child("Open"),
                )
                .child(
                    bicons::icon(glyph::ExternalLink)
                        .size(px(11.0))
                        .text_color(bt.text_muted),
                ),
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
    fn cycle_str_option_wraps_and_handles_case_and_unknown() {
        let opts = &["hashline", "replace", "patch", "none"];
        assert_eq!(cycle_str_option("hashline", opts), "replace");
        assert_eq!(cycle_str_option("replace", opts), "patch");
        assert_eq!(cycle_str_option("none", opts), "hashline");
        assert_eq!(cycle_str_option("PATCH", opts), "none");
        assert_eq!(cycle_str_option("unknown", opts), "hashline");
        assert_eq!(cycle_str_option("anything", &[]), "");
    }

    #[test]
    fn dropdown_and_transient_ui_state_toggle_switch_and_close_cleanly() {
        let pane_a = 9_100_001;
        let pane_b = 9_100_002;
        reset_pi_settings_transient_ui(pane_a);
        reset_pi_settings_transient_ui(pane_b);

        assert_eq!(open_dropdown_id(pane_a), None);
        assert!(!close_pi_settings_transient_ui(pane_a));

        // Opening a dropdown marks it active
        assert!(toggle_dropdown_for_pane(pane_a, "pi-dd-01-dark-theme".into()));
        assert_eq!(
            open_dropdown_id(pane_a).as_deref(),
            Some("pi-dd-01-dark-theme")
        );
        assert_eq!(open_dropdown_id(pane_b), None);

        // Opening a different dropdown replaces the previous one
        assert!(toggle_dropdown_for_pane(pane_a, "pi-dd-01-light-theme".into()));
        assert_eq!(
            open_dropdown_id(pane_a).as_deref(),
            Some("pi-dd-01-light-theme")
        );

        // Toggling the same dropdown closes it
        assert!(!toggle_dropdown_for_pane(pane_a, "pi-dd-01-light-theme".into()));
        assert_eq!(open_dropdown_id(pane_a), None);

        // close_pi_settings_transient_ui closes an open dropdown and reports true once
        assert!(toggle_dropdown_for_pane(pane_a, "pi-dd-02-thinking-level".into()));
        assert!(close_pi_settings_transient_ui(pane_a));
        assert_eq!(open_dropdown_id(pane_a), None);
        assert!(!close_pi_settings_transient_ui(pane_a));

        // reset removes state completely
        assert!(toggle_dropdown_for_pane(pane_b, "pi-dd-06-edit-mode".into()));
        reset_pi_settings_transient_ui(pane_b);
        assert_eq!(open_dropdown_id(pane_b), None);
    }

    #[test]
    fn reset_category_to_default_clears_modified_counts_for_every_category() {
        let mut s = PiSettings::default();
        s.appearance.dark_theme = "nord".to_string();
        s.appearance.color_blind_mode = true;
        assert!(s.modified_count_for_category(PiSettingsCategory::Appearance) >= 2);
        reset_category_to_default(&mut s, PiSettingsCategory::Appearance);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Appearance), 0);

        s.default_thinking_level = PiThinkingLevel::XHigh;
        s.model.prewalk_planning_model = "gpt-5".to_string();
        s.model.set_system_prompt("Custom master system prompt");
        s.model.set_tool_prompt("bash", "Always run targeted cargo tests.");
        assert!(s.modified_count_for_category(PiSettingsCategory::Model) >= 4);
        reset_category_to_default(&mut s, PiSettingsCategory::Model);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Model), 0);
        assert!(!s.model.is_system_prompt_modified());
        assert_eq!(s.model.modified_tool_prompt_count(), 0);

        s.context.extra_context_files = "[\"AGENTS.local.md\"]".to_string();
        s.context.move_method_down(0);
        s.compaction.enabled = false;
        assert!(s.modified_count_for_category(PiSettingsCategory::Context) >= 3);
        reset_category_to_default(&mut s, PiSettingsCategory::Context);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Context), 0);

        s.memory.sharpshooter_model = "claude-haiku".to_string();
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Memory), 1);
        reset_category_to_default(&mut s, PiSettingsCategory::Memory);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Memory), 0);

        s.shell_path = Some("/opt/homebrew/bin/zsh".to_string());
        s.shell.git_guard = true;
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Shell), 2);
        reset_category_to_default(&mut s, PiSettingsCategory::Shell);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Shell), 0);

        s.tools.browser_cdp_url = "http://127.0.0.1:9222".to_string();
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Tools), 1);
        reset_category_to_default(&mut s, PiSettingsCategory::Tools);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Tools), 0);

        s.tasks.worktree_base_dir = "/tmp/wt".to_string();
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Tasks), 1);
        reset_category_to_default(&mut s, PiSettingsCategory::Tasks);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Tasks), 0);

        s.providers.searxng_endpoint = "https://search.example.com".to_string();
        s.transport = PiTransport::WebSocket;
        assert!(s.modified_count_for_category(PiSettingsCategory::Providers) >= 2);
        reset_category_to_default(&mut s, PiSettingsCategory::Providers);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Providers), 0);

        s.packages.push("npm:@example/plugin".to_string());
        assert_eq!(
            s.modified_count_for_category(PiSettingsCategory::InstalledPlugins),
            1
        );
        reset_category_to_default(&mut s, PiSettingsCategory::InstalledPlugins);
        assert_eq!(
            s.modified_count_for_category(PiSettingsCategory::InstalledPlugins),
            0
        );
    }

    #[test]
    fn emu_section_reset_preserves_preferences_owned_by_studio() {
        let defaults = PiSettings::default();
        let mut pi = PiSettings::default();
        pi.appearance.tight_layout = !defaults.appearance.tight_layout;
        pi.appearance.hide_tool_activity = !defaults.appearance.hide_tool_activity;
        pi.hide_thinking_block = !defaults.hide_thinking_block;
        pi.model.expand_thinking_blocks = !defaults.model.expand_thinking_blocks;
        pi.sync_to_pi_json = !defaults.sync_to_pi_json;
        pi.appearance.dark_theme = "nord".into();
        pi.default_model = "custom-model".into();
        pi.transport = PiTransport::WebSocket;

        for category in [
            PiSettingsCategory::Appearance,
            PiSettingsCategory::Model,
            PiSettingsCategory::Providers,
        ] {
            assert!(has_modified_section(&pi, category, &defaults));
            reset_category_to_default(&mut pi, category);
            assert!(!has_modified_section(&pi, category, &defaults));
        }
        assert_ne!(pi.appearance.tight_layout, defaults.appearance.tight_layout);
        assert_ne!(pi.appearance.hide_tool_activity, defaults.appearance.hide_tool_activity);
        assert_ne!(pi.hide_thinking_block, defaults.hide_thinking_block);
        assert_ne!(pi.model.expand_thinking_blocks, defaults.model.expand_thinking_blocks);
        assert_ne!(pi.sync_to_pi_json, defaults.sync_to_pi_json);
    }

    #[test]
    fn adding_package_specs_preserves_existing_entries_and_reenables_requested_packages() {
        let mut pi = PiSettings {
            packages: vec!["./keep".into()],
            disabled_packages: vec!["./restore".into(), "./stay-disabled".into()],
            ..PiSettings::default()
        };
        add_configured_packages(&mut pi, "npm:@demo/plugin, ./restore, ./keep, ,");
        assert_eq!(pi.packages, ["./keep", "npm:@demo/plugin", "./restore"]);
        assert_eq!(pi.disabled_packages, ["./stay-disabled"]);
    }

    #[test]
    fn emu_preferences_are_searchable_in_their_inline_sections() {
        let app = AppSettings::default();
        let pi = &app.agent_config.pi;
        let defaults = PiSettings::default();
        let resources = PiResourceDiscovery::default();
        let bt = BezelTheme::dark();
        for (category, query, expected) in [
            (PiSettingsCategory::Model, "default provider slug", 1),
            (PiSettingsCategory::Context, "compaction reserve headroom", 1),
            (PiSettingsCategory::Model, "base retry delay", 1),
            (PiSettingsCategory::Interaction, "steering mode", 1),
            (PiSettingsCategory::Interaction, "follow-up mode", 1),
            (PiSettingsCategory::Interaction, "double escape", 1),
            (PiSettingsCategory::Interaction, "quiet startup", 1),
            (PiSettingsCategory::InstalledPlugins, "configured packages", 1),
            (PiSettingsCategory::Model, "default provider double escape", 0),
        ] {
            let ctx = RenderCtx {
                pane_key: 9_100_003,
                query,
                open_dropdown: None,
                bt: &bt,
                app_settings: &app,
                mutate: Rc::new(|_, _, _| {}),
                open_file: Rc::new(|_, _, _| {}),
                provider_action: Rc::new(|_, _, _| {}),
                notify_ui: Rc::new(|_, _| {}),
            };
            let (_, hits) = build_category_sections(
                &ctx, category, pi, &defaults, &resources, "", None, true,
            );
            assert_eq!(hits, expected, "{query}");
        }
    }

    #[test]
    fn discrete_stepping_handles_exact_and_intermediate_values() {
        let steps: &[u16] = &[5, 10, 30, 60, 120];
        assert_eq!(discrete_step_bounds(5, steps), (false, true));
        assert_eq!(discrete_step_bounds(30, steps), (true, true));
        assert_eq!(discrete_step_bounds(120, steps), (true, false));

        assert_eq!(discrete_prev(30, steps), 10);
        assert_eq!(discrete_next(30, steps), 60);
        // Intermediate custom value smoothly snaps to nearest lower/higher step
        assert_eq!(discrete_prev(45, steps), 30);
        assert_eq!(discrete_next(45, steps), 60);
        assert_eq!(discrete_prev(5, steps), 5);
        assert_eq!(discrete_next(120, steps), 120);
    }

    #[test]
    fn optional_f32_stepper_cycles_from_default_and_back_to_none() {
        let (can_dec, can_inc, dec, inc) = step_optional_f32(None, 0.0, 2.0, 0.1, 0.7);
        assert!(!can_dec);
        assert!(can_inc);
        assert_eq!(dec, None);
        assert_eq!(inc, Some(0.7));

        let (can_dec, can_inc, dec, inc) = step_optional_f32(Some(0.0), 0.0, 2.0, 0.1, 0.7);
        assert!(can_dec);
        assert!(can_inc);
        assert_eq!(dec, None);
        assert_eq!(inc, Some(0.1));

        let (can_dec, can_inc, dec, inc) = step_optional_f32(Some(2.0), 0.0, 2.0, 0.1, 0.7);
        assert!(can_dec);
        assert!(!can_inc);
        assert_eq!(dec, Some(1.9));
        assert_eq!(inc, Some(2.0));
    }

    #[test]
    fn optional_u32_stepper_transitions_cleanly() {
        let (can_dec, can_inc, dec, inc) = step_optional_u32(None, TOP_K_STEPS);
        assert!(!can_dec);
        assert!(can_inc);
        assert_eq!(dec, None);
        assert_eq!(inc, Some(1));

        let (can_dec, can_inc, dec, inc) = step_optional_u32(Some(1), TOP_K_STEPS);
        assert!(can_dec);
        assert!(can_inc);
        assert_eq!(dec, None);
        assert_eq!(inc, Some(5));

        let (can_dec, can_inc, dec, inc) = step_optional_u32(Some(40), TOP_K_STEPS);
        assert!(can_dec);
        assert!(can_inc);
        assert_eq!(dec, Some(20));
        assert_eq!(inc, Some(50));
    }

    #[test]
    fn search_query_matching_supports_case_insensitive_multi_token_queries() {
        assert!(matches_search_query(
            "",
            "Context",
            "Compaction",
            "Auto-Compact",
            "Automatically summarize older turns"
        ));
        assert!(matches_search_query(
            "compaction",
            "Context",
            "Compaction",
            "Auto-Compact",
            "Automatically summarize older turns"
        ));
        assert!(matches_search_query(
            "lsp write",
            "Files",
            "LSP",
            "Diagnostics on Write",
            "Attach compiler diagnostics after write"
        ));
        assert!(matches_search_query(
            "HASHLINE",
            "Files",
            "Editing",
            "Edit Mode",
            "Patch protocol such as hashline or replace"
        ));
        assert!(!matches_search_query(
            "vim browser",
            "Interaction",
            "Input",
            "Vim Editing Mode",
            "Enable modal Vim navigation"
        ));
    }

    #[test]
    fn fixed_compaction_limit_wins_until_percent_is_selected() {
        let mut pi = PiSettings::default();
        assert_eq!(compaction_unit(&pi), "percent");
        set_compaction_unit(&mut pi, "tokens");
        assert_eq!(pi.context.compaction_token_limit, 272_000);
        assert_eq!(compaction_unit(&pi), "tokens");
        pi.context.compaction_token_limit = 123_456;
        set_compaction_unit(&mut pi, "tokens");
        assert_eq!(pi.context.compaction_token_limit, 123_456);
        pi.context.compaction_threshold_pct = 0;
        set_compaction_unit(&mut pi, "percent");
        assert_eq!(pi.context.compaction_token_limit, 0);
        assert_eq!(pi.context.compaction_threshold_pct, 0);
        assert_eq!(discrete_prev(15, COMPACT_PCT_STEPS), 0);
    }

    #[test]
    fn compaction_token_input_accepts_exact_positive_counts() {
        assert_eq!(parse_compaction_tokens("272,000"), Some(272_000));
        assert_eq!(parse_compaction_tokens("272001"), Some(272_001));
        for invalid in ["", "0", "-1", "272,00", "272K", "4294967296"] {
            assert_eq!(parse_compaction_tokens(invalid), None);
        }
    }

    #[test]
    fn formatting_helpers_produce_natural_human_readable_labels() {
        assert_eq!(format_compact_tokens_u64(16_384), "16.4K");
        assert_eq!(format_compact_tokens_u64(20_000), "20K");
        assert_eq!(format_tokens_human_u64(200_000), "200K tokens");
        assert_eq!(format_count_unit(1, "reminder", "reminders"), "1 reminder");
        assert_eq!(format_count_unit(3, "reminder", "reminders"), "3 reminders");
        assert_eq!(format_count_unit(10, "message", "messages"), "10 messages");
        assert_eq!(format_u16_mins_or_off(1, "Off"), "1 minute");
        assert_eq!(format_u16_mins_or_off(5, "Off"), "5 minutes");
        assert_eq!(format_u16_mins_or_off(0, "Never"), "Never");
        assert_eq!(format_i32_unit_or_auto(-1, "ms"), "Auto");
        assert_eq!(format_i32_unit_or_auto(80, "ms"), "80 ms");
        assert_eq!(format_u32_secs_or_unlimited(0, "Unlimited"), "Unlimited");
        assert_eq!(format_u32_secs_or_unlimited(120, "Unlimited"), "2 minutes");
        assert_eq!(format_u32_secs_or_unlimited(45, "Unlimited"), "45 seconds");
        assert_eq!(status_separator_glyph("Thin chevron"), "›");
        assert_eq!(status_separator_glyph("Dot"), "·");
        assert_eq!(resolve_static_option("NORD", DARK_THEMES), "nord");
        assert!(!compaction_method_subtitle("server_compaction").is_empty());
        assert!(!compaction_method_subtitle("snapcompact").is_empty());
    }

    #[test]
    fn service_tier_and_tool_approval_options_match_omp_v19_1_1_schema() {
        assert_eq!(
            SERVICE_TIER_OPENAI,
            &["None", "Auto", "Default", "Flex", "Scale", "Priority", "Ultrafast"]
        );
        assert_eq!(SERVICE_TIER_ANTHROPIC, &["None", "Priority"]);
        assert_eq!(SERVICE_TIER_GOOGLE, &["None", "Flex", "Priority"]);
        assert_eq!(
            SERVICE_TIER_SUBAGENT,
            &[
                "Inherit",
                "None",
                "Auto",
                "Default",
                "Flex",
                "Scale",
                "Priority",
                "Ultrafast",
            ]
        );
        assert!(TOOL_APPROVALS.contains(&"Ask and remember"));
    }

    #[test]
    fn reset_category_covers_retry_in_model_and_disabled_packages_in_plugins() {
        let mut s = PiSettings::default();
        s.retry.max_retries = 9;
        s.retry.provider_max_retries = 7;
        assert!(s.modified_count_for_category(PiSettingsCategory::Model) >= 2);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Providers), 0);
        reset_category_to_default(&mut s, PiSettingsCategory::Model);
        assert_eq!(s.modified_count_for_category(PiSettingsCategory::Model), 0);
        assert_eq!(s.retry, PiSettings::default().retry);

        s.disabled_packages.push("npm:@demo/disabled".to_string());
        assert_eq!(
            s.modified_count_for_category(PiSettingsCategory::InstalledPlugins),
            1
        );
        reset_category_to_default(&mut s, PiSettingsCategory::InstalledPlugins);
        assert_eq!(
            s.modified_count_for_category(PiSettingsCategory::InstalledPlugins),
            0
        );
        assert!(s.disabled_packages.is_empty());
    }

    #[test]
    fn build_provider_login_command_honors_custom_pi_and_omp_binaries() {
        let dir = std::env::temp_dir().join(format!(
            "term-emu-login-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let fake_pi = dir.join("pi");
        let fake_omp = dir.join("omp");
        std::fs::write(&fake_pi, "#!/bin/sh\n").unwrap();
        std::fs::write(&fake_omp, "#!/bin/sh\n").unwrap();

        let mut cfg = AgentHarnessSettings {
            custom_pi_binary: Some(fake_pi.display().to_string()),
            ..AgentHarnessSettings::default()
        };
        let pi_cmd = build_provider_login_command("anthropic", &cfg);
        assert!(pi_cmd.contains("auth login 'anthropic'"), "got {pi_cmd}");
        assert!(pi_cmd.contains(&fake_pi.display().to_string()));

        cfg.custom_pi_binary = Some(fake_omp.display().to_string());
        let omp_cmd = build_provider_login_command("openai", &cfg);
        assert!(omp_cmd.contains(" login 'openai'"), "got {omp_cmd}");
        assert!(!omp_cmd.contains("auth login"), "got {omp_cmd}");

        let vertex_cmd = build_provider_login_command("google-vertex", &cfg);
        assert_eq!(vertex_cmd, "gcloud auth application-default login");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
