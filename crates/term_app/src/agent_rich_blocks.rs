//! Interactive inline charts, diagrams, collapsible syntax-highlighted script/code cards,
//! and live inline script execution — all rendered strictly in TermEmu's active theme
//! palette (`ThemeTokens` + `cx.theme()`).

use crate::agent_canvas::render_working_ring;
use crate::agent_pane::{AgentPaneEvent, AgentPaneView};
use crate::provider_assets::render_brand_svg_path;
use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, px, rgb_hex};
use gpui_kit::component::chart::{
    AreaChart, BarChart, LineChart, PieChart, RadarChart, SankeyChart,
};
use gpui_kit::component::plot::shape::{BarAlignment, SankeyLink};
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, TextView, TextViewState, TextViewStyle, markdown_ast,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::{
    AnyElement, App, AppContext as _, BorderStyle, Bounds, Context, Corners, Edges, Entity,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    PathBuilder, Pixels, Point, SharedString, StatefulInteractiveElement as _, StyleRefinement,
    Styled as _, Subscription, WeakEntity, Window, canvas, div, linear_color_stop,
    linear_gradient, point, prelude::FluentBuilder as _, quad, size, transparent_black,
};
use parking_lot::Mutex;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static NEXT_INLINE_RUN_SEQ: AtomicU64 = AtomicU64::new(1);
use std::thread;
use std::time::Instant;
use term_core::{
    AgentToolCall, AgentToolStatus, AgentToolVisualStyle, AutolinkContext, ChartBlock, ChartKind,
    ChartSpec, CodeBlockSpec, DiagramBlock, DiagramDirection, DiagramEdgeStyle, DiagramKind,
    DiagramNodeShape, DiagramSpec, FlowchartLayout, RichMarkdownSegment, ScriptRunner,
    SequenceLayout, autolink_agent_markdown, discover_autolink_context, display_language_name,
    extract_chart_from_output, format_compact_number, layout_flowchart, layout_sequence,
    normalize_code_language, parse_rich_markdown,
};

// ── Retained UI State for Rich Chat Blocks ────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartViewMode {
    Kind(ChartKind),
    Table,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptRunStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

pub struct InlineScriptRun {
    pub status: Arc<Mutex<ScriptRunStatus>>,
    pub output: Arc<Mutex<String>>,
    pub exit_code: Arc<Mutex<Option<i32>>>,
    pub started_at: Instant,
    pub finished_ms: Arc<Mutex<Option<u64>>>,
    pub cancel_flag: Arc<AtomicBool>,
    pub child_pid: Arc<Mutex<Option<u32>>>,
}

impl InlineScriptRun {
    pub fn current_status(&self) -> ScriptRunStatus {
        *self.status.lock()
    }

    pub fn current_output(&self) -> String {
        self.output.lock().clone()
    }

    pub fn current_exit_code(&self) -> Option<i32> {
        *self.exit_code.lock()
    }

    pub fn elapsed_ms(&self) -> u64 {
        if let Some(done) = *self.finished_ms.lock() {
            done
        } else {
            self.started_at.elapsed().as_millis() as u64
        }
    }

    pub fn stop(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
        if let Some(pid) = *self.child_pid.lock() {
            #[cfg(unix)]
            {
                let _ = Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
        *self.status.lock() = ScriptRunStatus::Cancelled;
        *self.finished_ms.lock() = Some(self.started_at.elapsed().as_millis() as u64);
    }
}

fn fast_str_hash(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.len().hash(&mut h);
    s.hash(&mut h);
    h.finish()
}

fn deterministic_hash<T: Hash>(value: &T) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

fn key_belongs_to_item(key: &str, item_id: &str) -> bool {
    if item_id.is_empty() {
        return false;
    }
    let check = |k: &str| {
        k == item_id
            || k.strip_prefix(item_id)
                .is_some_and(|rest| rest.starts_with('-') || rest.starts_with(':'))
            || k.strip_suffix(item_id)
                .is_some_and(|rest| rest.ends_with('-') || rest.ends_with(':'))
    };
    check(key) || key.strip_prefix("code:").is_some_and(check)
}

struct CachedTextView {
    state: Entity<TextViewState>,
    last_len: usize,
    last_hash: u64,
    was_parsing: Rc<Cell<bool>>,
    last_rendered_len: Rc<Cell<usize>>,
    _sub: Subscription,
}

#[derive(Default)]
pub struct RichBlockUiState {
    pub code_collapsed: HashMap<String, bool>,
    pub output_collapsed: HashMap<String, bool>,
    pub output_full: HashSet<String>,
    pub code_runs: HashMap<String, InlineScriptRun>,
    pub chart_view_override: HashMap<String, ChartViewMode>,
    pub chart_hidden_series: HashMap<String, HashSet<usize>>,
    pub chart_collapsed: HashMap<String, bool>,
    pub diagram_direction_override: HashMap<String, DiagramDirection>,
    pub diagram_zoom: HashMap<String, f32>,
    pub diagram_selected_node: HashMap<String, String>,
    pub diagram_show_source: HashMap<String, bool>,
    pub diagram_collapsed: HashMap<String, bool>,
    pub saved_script_feedback: HashMap<String, (PathBuf, Instant)>,
    parsed_md_cache: RefCell<HashMap<String, (usize, u64, Arc<Vec<RichMarkdownSegment>>)>>,
    autolink_ctx_cache: RefCell<Option<(PathBuf, Arc<AutolinkContext>)>>,
    flowchart_layout_cache: RefCell<HashMap<(String, u8), (usize, Arc<FlowchartLayout>)>>,
    sequence_layout_cache: RefCell<HashMap<String, (usize, Arc<SequenceLayout>)>>,
    text_view_cache: RefCell<HashMap<String, CachedTextView>>,
    row_text_views: Rc<RefCell<HashMap<usize, Vec<Entity<TextViewState>>>>>,
    active_render_row: Cell<Option<usize>>,
    text_view_row_index: RefCell<HashMap<String, usize>>,
    pending_remeasure_keys: Rc<RefCell<HashSet<String>>>,
}

impl RichBlockUiState {
    pub fn cached_autolink_context(&self, cwd: &Path) -> Arc<AutolinkContext> {
        {
            let cache = self.autolink_ctx_cache.borrow();
            if let Some((cached_cwd, ctx)) = cache.as_ref()
                && cached_cwd == cwd
            {
                return Arc::clone(ctx);
            }
        }
        let ctx = Arc::new(discover_autolink_context(cwd));
        *self.autolink_ctx_cache.borrow_mut() = Some((cwd.to_path_buf(), Arc::clone(&ctx)));
        ctx
    }

    pub fn cached_parse_rich_markdown(
        &self,
        msg_id: &str,
        text: &str,
        cwd: &Path,
    ) -> Arc<Vec<RichMarkdownSegment>> {
        let len = text.len();
        let hash = fast_str_hash(text);
        {
            let cache = self.parsed_md_cache.borrow();
            if let Some((c_len, c_hash, segs)) = cache.get(msg_id)
                && *c_len == len
                && *c_hash == hash
            {
                return Arc::clone(segs);
            }
        }
        let ctx = self.cached_autolink_context(cwd);
        let parsed: Vec<RichMarkdownSegment> = parse_rich_markdown(text)
            .into_iter()
            .map(|seg| match seg {
                RichMarkdownSegment::Markdown(md) => {
                    RichMarkdownSegment::Markdown(autolink_agent_markdown(&md, &ctx))
                }
                other => other,
            })
            .collect();
        let parsed = Arc::new(parsed);
        let mut cache = self.parsed_md_cache.borrow_mut();
        if cache.len() >= 96 {
            cache.clear();
        }
        cache.insert(msg_id.to_string(), (len, hash, Arc::clone(&parsed)));
        parsed
    }

    pub fn cached_flowchart_layout(
        &self,
        block_id: &str,
        nodes: &[term_core::DiagramNode],
        edges: &[term_core::DiagramEdge],
        groups: &[term_core::DiagramGroup],
        direction: DiagramDirection,
    ) -> Arc<FlowchartLayout> {
        let sig = nodes.len()
            .wrapping_mul(1009)
            .wrapping_add(edges.len().wrapping_mul(37))
            .wrapping_add(groups.len());
        let key = (block_id.to_string(), direction as u8);
        {
            let cache = self.flowchart_layout_cache.borrow();
            if let Some((c_sig, layout)) = cache.get(&key)
                && *c_sig == sig
            {
                return Arc::clone(layout);
            }
        }
        let computed = Arc::new(layout_flowchart(nodes, edges, groups, direction));
        let mut cache = self.flowchart_layout_cache.borrow_mut();
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert(key, (sig, Arc::clone(&computed)));
        computed
    }

    pub fn cached_sequence_layout(
        &self,
        block_id: &str,
        participants: &[term_core::SequenceParticipant],
        messages: &[term_core::SequenceMessage],
    ) -> Arc<SequenceLayout> {
        let sig = participants
            .len()
            .wrapping_mul(1009)
            .wrapping_add(messages.len());
        {
            let cache = self.sequence_layout_cache.borrow();
            if let Some((c_sig, layout)) = cache.get(block_id)
                && *c_sig == sig
            {
                return Arc::clone(layout);
            }
        }
        let computed = Arc::new(layout_sequence(participants, messages));
        let mut cache = self.sequence_layout_cache.borrow_mut();
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert(block_id.to_string(), (sig, Arc::clone(&computed)));
        computed
    }

    pub fn row_text_views_handle(
        &self,
    ) -> Rc<RefCell<HashMap<usize, Vec<Entity<TextViewState>>>>> {
        Rc::clone(&self.row_text_views)
    }

    pub fn begin_row_render(&self, row_idx: usize) {
        self.active_render_row.set(Some(row_idx));
        if let Some(views) = self.row_text_views.borrow_mut().get_mut(&row_idx) {
            views.clear();
        }
    }

    pub fn end_row_render(&self) {
        self.active_render_row.set(None);
    }

    pub fn cached_text_view(
        &self,
        key: &str,
        markdown: &str,
        cx: &mut Context<AgentPaneView>,
    ) -> Entity<TextViewState> {
        const MAX_TEXT_VIEW_CACHE: usize = 768;

        let len = markdown.len();
        let hash = fast_str_hash(markdown);

        // Clone handles out of a short-lived borrow so `text_view_cache` is NEVER
        // borrowed across `state.update`, `cx.new`, or `cx.observe`.
        let existing = {
            let cache = self.text_view_cache.borrow();
            cache.get(key).map(|entry| {
                (
                    entry.state.clone(),
                    entry.last_len == len && entry.last_hash == hash,
                    Rc::clone(&entry.was_parsing),
                    Rc::clone(&entry.last_rendered_len),
                )
            })
        };

        let state = if let Some((state, unchanged, was_parsing, last_rendered_len)) = existing {
            if !unchanged {
                state.update(cx, |tv, cx| {
                    tv.set_text(markdown, cx);
                });
                let (now_parsing, rendered_len) = {
                    let st = state.read(cx);
                    (st.is_parsing(), st.rendered_text().as_str().len())
                };
                was_parsing.set(now_parsing);
                last_rendered_len.set(rendered_len);
                if let Some(entry) = self.text_view_cache.borrow_mut().get_mut(key) {
                    entry.last_len = len;
                    entry.last_hash = hash;
                }
            }
            state
        } else {
            let state = cx.new(|cx| TextViewState::markdown(markdown, cx));
            let (init_parsing, init_rendered_len) = {
                let st = state.read(cx);
                (st.is_parsing(), st.rendered_text().as_str().len())
            };
            let was_parsing = Rc::new(Cell::new(init_parsing));
            let last_rendered_len = Rc::new(Cell::new(init_rendered_len));

            let obs_was_parsing = Rc::clone(&was_parsing);
            let obs_last_rendered_len = Rc::clone(&last_rendered_len);
            let obs_pending = Rc::clone(&self.pending_remeasure_keys);
            let obs_key = key.to_string();
            let obs_weak_pane = cx.weak_entity();

            let sub = cx.observe(&state, move |_this, tv, cx| {
                let (now_parsing, rendered_len) = {
                    let st = tv.read(cx);
                    (st.is_parsing(), st.rendered_text().as_str().len())
                };
                let prev_parsing = obs_was_parsing.replace(now_parsing);
                let prev_rendered_len = obs_last_rendered_len.replace(rendered_len);
                if (prev_parsing && !now_parsing)
                    || (!now_parsing && rendered_len != prev_rendered_len)
                {
                    obs_pending.borrow_mut().insert(obs_key.clone());
                    let weak_pane = obs_weak_pane.clone();
                    cx.defer(move |cx| {
                        let _ = weak_pane.update(cx, |this, cx| {
                            this.flush_pending_text_view_remeasures(cx);
                        });
                    });
                }
            });

            {
                let mut cache = self.text_view_cache.borrow_mut();
                if cache.len() >= MAX_TEXT_VIEW_CACHE {
                    if let Some(cur_row) = self.active_render_row.get() {
                        let row_index = self.text_view_row_index.borrow();
                        cache.retain(|k, _| {
                            row_index
                                .get(k)
                                .is_some_and(|&r| r.abs_diff(cur_row) <= 96)
                        });
                    }
                    if cache.len() >= MAX_TEXT_VIEW_CACHE {
                        cache.clear();
                    }
                }
                cache.insert(
                    key.to_string(),
                    CachedTextView {
                        state: state.clone(),
                        last_len: len,
                        last_hash: hash,
                        was_parsing,
                        last_rendered_len,
                        _sub: sub,
                    },
                );
            }
            state
        };

        if let Some(row_idx) = self.active_render_row.get() {
            self.row_text_views
                .borrow_mut()
                .entry(row_idx)
                .or_default()
                .push(state.clone());
            self.text_view_row_index
                .borrow_mut()
                .insert(key.to_string(), row_idx);
        }

        state
    }

    pub fn take_pending_remeasure_rows(&self) -> Vec<usize> {
        let keys: Vec<String> = {
            let mut pending = self.pending_remeasure_keys.borrow_mut();
            if pending.is_empty() {
                return Vec::new();
            }
            pending.drain().collect()
        };
        let row_index = self.text_view_row_index.borrow();
        let mut rows: Vec<usize> = keys
            .into_iter()
            .filter_map(|k| row_index.get(&k).copied())
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    pub fn item_ui_hash(&self, item_id: &str) -> u64 {
        let mut count = 0u64;
        let mut acc_xor = 0u64;
        let mut acc_sum = 0u64;
        let mut mix = |entry_hash: u64| {
            count += 1;
            acc_xor ^= entry_hash;
            acc_sum = acc_sum.wrapping_add(entry_hash);
        };

        for (k, v) in &self.code_collapsed {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(1u8, k.as_str(), *v)));
            }
        }
        for (k, v) in &self.output_collapsed {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(2u8, k.as_str(), *v)));
            }
        }
        for k in &self.output_full {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(3u8, k.as_str())));
            }
        }
        for (k, run) in &self.code_runs {
            if key_belongs_to_item(k, item_id) {
                let status_tag = run.current_status() as u8;
                let output_len = run.output.lock().len();
                mix(deterministic_hash(&(4u8, k.as_str(), status_tag, output_len)));
            }
        }
        for (k, v) in &self.chart_view_override {
            if key_belongs_to_item(k, item_id) {
                let mode_tag = match v {
                    ChartViewMode::Kind(kind) => (0u8, *kind as u8),
                    ChartViewMode::Table => (1u8, 0u8),
                    ChartViewMode::Json => (2u8, 0u8),
                };
                mix(deterministic_hash(&(5u8, k.as_str(), mode_tag)));
            }
        }
        for (k, hidden) in &self.chart_hidden_series {
            if key_belongs_to_item(k, item_id) {
                let mut s_xor = 0u64;
                let mut s_sum = 0u64;
                for &idx in hidden {
                    let ih = deterministic_hash(&idx);
                    s_xor ^= ih;
                    s_sum = s_sum.wrapping_add(ih);
                }
                mix(deterministic_hash(&(
                    6u8,
                    k.as_str(),
                    hidden.len(),
                    s_xor,
                    s_sum,
                )));
            }
        }
        for (k, v) in &self.chart_collapsed {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(7u8, k.as_str(), *v)));
            }
        }
        for (k, v) in &self.diagram_direction_override {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(8u8, k.as_str(), *v as u8)));
            }
        }
        for (k, v) in &self.diagram_zoom {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(9u8, k.as_str(), v.to_bits())));
            }
        }
        for (k, v) in &self.diagram_selected_node {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(10u8, k.as_str(), v.as_str())));
            }
        }
        for (k, v) in &self.diagram_show_source {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(11u8, k.as_str(), *v)));
            }
        }
        for (k, v) in &self.diagram_collapsed {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(12u8, k.as_str(), *v)));
            }
        }

        if count == 0 {
            0
        } else {
            deterministic_hash(&(count, acc_xor, acc_sum))
        }
    }

    pub fn clear_render_caches(&self) {
        self.parsed_md_cache.borrow_mut().clear();
        self.flowchart_layout_cache.borrow_mut().clear();
        self.sequence_layout_cache.borrow_mut().clear();
        self.text_view_cache.borrow_mut().clear();
        self.row_text_views.borrow_mut().clear();
        self.text_view_row_index.borrow_mut().clear();
        self.pending_remeasure_keys.borrow_mut().clear();
        self.active_render_row.set(None);
    }
    pub fn has_running_scripts(&self) -> bool {
        self.code_runs
            .values()
            .any(|r| r.current_status() == ScriptRunStatus::Running)
    }

    pub fn is_code_collapsed(&self, block_id: &str, default_collapsed: bool) -> bool {
        self.code_collapsed
            .get(block_id)
            .copied()
            .unwrap_or(default_collapsed)
    }

    pub fn toggle_code_collapsed(&mut self, block_id: String, default_collapsed: bool) {
        let cur = self.is_code_collapsed(&block_id, default_collapsed);
        self.code_collapsed.insert(block_id, !cur);
    }

    pub fn is_output_collapsed(&self, block_id: &str, default_collapsed: bool) -> bool {
        self.output_collapsed
            .get(block_id)
            .copied()
            .unwrap_or(default_collapsed)
    }

    pub fn toggle_output_collapsed(&mut self, block_id: String, default_collapsed: bool) {
        let cur = self.is_output_collapsed(&block_id, default_collapsed);
        self.output_collapsed.insert(block_id, !cur);
    }

    pub fn start_script_run(
        &mut self,
        block_id: String,
        runner: ScriptRunner,
        code: String,
        cwd: PathBuf,
    ) {
        if let Some(prev) = self.code_runs.get(&block_id) {
            if prev.current_status() == ScriptRunStatus::Running {
                prev.stop();
            }
        }
        self.output_collapsed.insert(block_id.clone(), false);

        let status = Arc::new(Mutex::new(ScriptRunStatus::Running));
        let output = Arc::new(Mutex::new(String::new()));
        let exit_code = Arc::new(Mutex::new(None));
        let finished_ms = Arc::new(Mutex::new(None));
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let child_pid = Arc::new(Mutex::new(None));
        let started_at = Instant::now();

        let run = InlineScriptRun {
            status: Arc::clone(&status),
            output: Arc::clone(&output),
            exit_code: Arc::clone(&exit_code),
            started_at,
            finished_ms: Arc::clone(&finished_ms),
            cancel_flag: Arc::clone(&cancel_flag),
            child_pid: Arc::clone(&child_pid),
        };
        self.code_runs.insert(block_id.clone(), run);

        thread::spawn(move || {
            let ext = runner.extension();
            let seq = NEXT_INLINE_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_path = std::env::temp_dir().join(format!(
                "termemu-inline-{}-{seq}.{ext}",
                std::process::id(),
            ));
            if let Err(err) = fs::write(&tmp_path, &code) {
                *output.lock() = format!("Failed to prepare script: {err}\n");
                *status.lock() = ScriptRunStatus::Failed;
                *finished_ms.lock() = Some(started_at.elapsed().as_millis() as u64);
                return;
            }

            let mut cmd = match runner {
                ScriptRunner::Python => {
                    let mut c = Command::new("python3");
                    c.arg("-u").arg(&tmp_path);
                    c
                }
                ScriptRunner::Shell => {
                    let mut c = Command::new("bash");
                    c.arg(&tmp_path);
                    c
                }
                ScriptRunner::JavaScript => {
                    let mut c = Command::new("node");
                    c.arg(&tmp_path);
                    c
                }
                ScriptRunner::TypeScript => {
                    let mut c = Command::new("bun");
                    c.arg("run").arg(&tmp_path);
                    c
                }
                ScriptRunner::Ruby => {
                    let mut c = Command::new("ruby");
                    c.arg(&tmp_path);
                    c
                }
            };
            cmd.current_dir(&cwd)
                .env("PYTHONUNBUFFERED", "1")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(err) => {
                    *output.lock() = format!("Failed to start {}: {err}\n", runner.run_label());
                    *status.lock() = ScriptRunStatus::Failed;
                    *finished_ms.lock() = Some(started_at.elapsed().as_millis() as u64);
                    let _ = fs::remove_file(&tmp_path);
                    return;
                }
            };

            *child_pid.lock() = Some(child.id());

            let out_stdout = Arc::clone(&output);
            let stdout_handle = child.stdout.take().map(|stdout| {
                thread::spawn(move || {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines().map_while(Result::ok) {
                        let mut buf = out_stdout.lock();
                        if buf.len() < 256 * 1024 {
                            buf.push_str(&line);
                            buf.push('\n');
                        }
                    }
                })
            });

            let out_stderr = Arc::clone(&output);
            let stderr_handle = child.stderr.take().map(|stderr| {
                thread::spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        let mut buf = out_stderr.lock();
                        if buf.len() < 256 * 1024 {
                            buf.push_str(&line);
                            buf.push('\n');
                        }
                    }
                })
            });

            let wait_res = child.wait();
            if let Some(h) = stdout_handle {
                let _ = h.join();
            }
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            let _ = fs::remove_file(&tmp_path);
            *child_pid.lock() = None;

            let elapsed = started_at.elapsed().as_millis() as u64;
            *finished_ms.lock() = Some(elapsed);

            if cancel_flag.load(Ordering::SeqCst) {
                *status.lock() = ScriptRunStatus::Cancelled;
            } else {
                match wait_res {
                    Ok(st) => {
                        let code = st.code();
                        *exit_code.lock() = code;
                        *status.lock() = if st.success() {
                            ScriptRunStatus::Completed
                        } else {
                            ScriptRunStatus::Failed
                        };
                    }
                    Err(err) => {
                        output
                            .lock()
                            .push_str(&format!("\nProcess error: {err}\n"));
                        *status.lock() = ScriptRunStatus::Failed;
                    }
                }
            }
        });
    }

    pub fn stop_script_run(&mut self, block_id: &str) {
        if let Some(run) = self.code_runs.get(block_id) {
            run.stop();
        }
    }

    pub fn clear_script_run(&mut self, block_id: &str) {
        if let Some(run) = self.code_runs.remove(block_id) {
            if run.current_status() == ScriptRunStatus::Running {
                run.stop();
            }
        }
    }

    pub fn save_script_to_workspace(
        &mut self,
        block_id: &str,
        suggested_filename: &str,
        code: &str,
        cwd: &Path,
    ) -> Result<PathBuf, String> {
        let dir = cwd.join(".termemu").join("scripts");
        fs::create_dir_all(&dir).map_err(|e| format!("Could not create scripts folder: {e}"))?;
        let base_name = if suggested_filename.trim().is_empty() {
            "script.txt"
        } else {
            suggested_filename.trim()
        };
        let mut target = dir.join(base_name);
        if target.exists() {
            if let Ok(existing) = fs::read_to_string(&target) {
                if existing != code {
                    let stem = Path::new(base_name)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("script");
                    let ext = Path::new(base_name)
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("txt");
                    for idx in 2..=99 {
                        let cand = dir.join(format!("{stem}_{idx}.{ext}"));
                        if !cand.exists() {
                            target = cand;
                            break;
                        }
                    }
                }
            }
        }
        fs::write(&target, code).map_err(|e| format!("Failed writing script: {e}"))?;
        self.saved_script_feedback
            .insert(block_id.to_string(), (target.clone(), Instant::now()));
        Ok(target)
    }

    pub fn is_recently_saved(&self, block_id: &str) -> Option<&PathBuf> {
        let (path, at) = self.saved_script_feedback.get(block_id)?;
        (at.elapsed().as_secs_f32() < 3.5).then_some(path)
    }
}

// ── Shared Visual Helpers ─────────────────────────────────────────────────────

fn card_surface_colors(tokens: &ThemeTokens, _cx: &gpui_kit::App) -> (Hsla, Hsla, Hsla) {
    let is_dark = tokens.is_dark;
    let card_bg = if is_dark {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.045).opacity(0.90)
    } else {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.55).opacity(0.94)
    };
    let header_bg = if is_dark {
        Hsla::white().opacity(0.038)
    } else {
        Hsla::black().opacity(0.032)
    };
    let border_c = if is_dark {
        tokens.border_subtle.opacity(0.95)
    } else {
        tokens.border_strong.opacity(0.75)
    };
    (card_bg, header_bg, border_c)
}

fn tool_pill_button(
    id: impl Into<SharedString>,
    icon: IconName,
    label: impl Into<SharedString>,
    active: bool,
    accent: Hsla,
    tokens: &ThemeTokens,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let is_dark = tokens.is_dark;
    let hover_bg = if is_dark {
        Hsla::white().opacity(0.09)
    } else {
        Hsla::black().opacity(0.07)
    };
    let active_bg = accent.opacity(if is_dark { 0.22 } else { 0.16 });
    let fg = if active { accent } else { tokens.text_muted };
    let text_hover = tokens.text;
    let label_str: SharedString = label.into();
    let has_label = !label_str.is_empty();

    div()
        .id(id.into())
        .cursor_pointer()
        .h(px(22.0))
        .px(px(if has_label { 7.0 } else { 5.5 }))
        .rounded(px(6.0))
        .when(active, |d| d.bg(active_bg))
        .hover(move |s| s.bg(hover_bg).text_color(text_hover))
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(px(10.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(fg)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(Icon::new(icon).size(px(11.0)).text_color(fg))
        .when(has_label, |d| d.child(label_str))
}

fn language_accent(lang: &str, tokens: &ThemeTokens) -> Hsla {
    let pal = tokens.chart_palette();
    match lang.trim().to_ascii_lowercase().as_str() {
        "python" | "py" => pal[3],
        "bash" | "sh" | "zsh" | "shell" => pal[2],
        "javascript" | "js" | "typescript" | "ts" => pal[1],
        "rust" | "rs" => pal[5],
        "sql" | "json" | "yaml" | "toml" => pal[4],
        _ => pal[0],
    }
}

fn format_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else {
        let secs = ms / 1_000;
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for nc in chars.by_ref() {
                    if nc.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn seamless_code_text_view(
    view: &AgentPaneView,
    id: impl Into<SharedString>,
    lang: &str,
    code: &str,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    // Use 4 backticks if the code itself contains triple backticks so syntect parses cleanly
    let fence = if code.contains("```") { "````" } else { "```" };
    let md = format!("{fence}{lang}\n{code}\n{fence}");
    let id_str: SharedString = id.into();
    let tv_state = view.rich_ui_ref().cached_text_view(id_str.as_ref(), &md, cx);
    let mut cb_style = StyleRefinement::default();
    cb_style.background = Some(transparent_black().into());
    cb_style.padding.top = Some(px(0.0).into());
    cb_style.padding.bottom = Some(px(0.0).into());
    cb_style.padding.left = Some(px(0.0).into());
    cb_style.padding.right = Some(px(0.0).into());
    cb_style.border_widths.top = Some(px(0.0).into());
    cb_style.border_widths.bottom = Some(px(0.0).into());
    cb_style.border_widths.left = Some(px(0.0).into());
    cb_style.border_widths.right = Some(px(0.0).into());

    let mut tv_style = TextViewStyle::default();
    tv_style.highlight_theme = cx.theme().highlight_theme.clone();
    tv_style.code_block = cb_style;
    tv_style.is_dark = tokens.is_dark;

    div()
        .w_full()
        .font_family(tokens.ui_mono.clone())
        .text_size(px(11.6))
        .line_height(px(17.5))
        .text_color(tokens.text)
        .child(
            TextView::new(&tv_state)
                .style(tv_style)
                .selectable(true)
                .code_block_actions(|_, _, _| div()),
        )
        .into_any_element()
}

// ── Smart Inline Destination Link Chips (Linear, GitHub, Files, URLs) ────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmartLinkKind {
    Linear,
    GitHub,
    Commit,
    Figma,
    Notion,
    Slack,
    Google,
    Localhost,
    Directory,
    File,
    Web,
}

impl SmartLinkKind {
    fn classify(url: &str, label: &str) -> Self {
        let lower_url = url.trim().to_ascii_lowercase();
        if lower_url.starts_with("termemu-commit://") {
            return Self::Commit;
        }
        if lower_url.starts_with("termemu-dir://") {
            return Self::Directory;
        }
        if lower_url.starts_with("termemu-file://") || lower_url.starts_with("file://") {
            return if label.trim_end().ends_with('/') {
                Self::Directory
            } else {
                Self::File
            };
        }
        if let Some(rest) = lower_url
            .strip_prefix("https://")
            .or_else(|| lower_url.strip_prefix("http://"))
        {
            let host = rest.split('/').next().unwrap_or("").split(':').next().unwrap_or("");
            if host == "linear.app" || host.ends_with(".linear.app") {
                return Self::Linear;
            }
            if host == "github.com" || host.ends_with(".github.com") {
                return Self::GitHub;
            }
            if host == "figma.com" || host.ends_with(".figma.com") {
                return Self::Figma;
            }
            if host == "notion.so"
                || host.ends_with(".notion.so")
                || host == "notion.site"
                || host.ends_with(".notion.site")
            {
                return Self::Notion;
            }
            if host == "slack.com" || host.ends_with(".slack.com") {
                return Self::Slack;
            }
            if host == "google.com" || host.ends_with(".google.com") {
                return Self::Google;
            }
            if host == "localhost" || host == "127.0.0.1" || host == "[::1]" {
                return Self::Localhost;
            }
            return Self::Web;
        }
        if label.trim_end().ends_with('/') || lower_url.ends_with('/') {
            Self::Directory
        } else {
            Self::File
        }
    }

    fn color(self, is_dark: bool, accent: Hsla) -> Hsla {
        match (self, is_dark) {
            (Self::Linear, true) => rgb_hex(0x8B95F9),
            (Self::Linear, false) => rgb_hex(0x4F46E5),
            (Self::GitHub, true) => rgb_hex(0x60A5FA),
            (Self::GitHub, false) => rgb_hex(0x1D4ED8),
            (Self::Commit, true) => rgb_hex(0x38BDF8),
            (Self::Commit, false) => rgb_hex(0x0284C7),
            (Self::Figma, true) => rgb_hex(0xF472B6),
            (Self::Figma, false) => rgb_hex(0xDB2777),
            (Self::Notion, true) => rgb_hex(0xE2DDD5),
            (Self::Notion, false) => rgb_hex(0x57534E),
            (Self::Slack, true) => rgb_hex(0xE879F9),
            (Self::Slack, false) => rgb_hex(0xA21CAF),
            (Self::Google, true) => rgb_hex(0x38BDF8),
            (Self::Google, false) => rgb_hex(0x0284C7),
            (Self::Localhost, true) => rgb_hex(0x4ADE80),
            (Self::Localhost, false) => rgb_hex(0x15803D),
            (Self::Directory, true) => rgb_hex(0xFBBF24),
            (Self::Directory, false) => rgb_hex(0xB45309),
            (Self::File, true) => rgb_hex(0x5EEAD4),
            (Self::File, false) => rgb_hex(0x0F766E),
            (Self::Web, true) => mix_hsla(accent, rgb_hex(0x38BDF8), 0.45),
            (Self::Web, false) => mix_hsla(accent, rgb_hex(0x0369A1), 0.45),
        }
    }

    fn uses_mono(self) -> bool {
        matches!(
            self,
            Self::Linear
                | Self::GitHub
                | Self::Commit
                | Self::File
                | Self::Directory
                | Self::Localhost
        )
    }

    fn render_icon(self, label: &str, size_px: f32, color: Hsla) -> AnyElement {
        match self {
            Self::Linear => render_brand_svg_path("icons/link-linear.svg", size_px, color),
            Self::GitHub => render_brand_svg_path("icons/link-github.svg", size_px, color),
            Self::Commit => Icon::new(IconName::GitCommitHorizontal)
                .size(gpui_kit::px(size_px))
                .text_color(color)
                .flex_shrink_0()
                .into_any_element(),
            Self::Figma => render_brand_svg_path("icons/link-figma.svg", size_px, color),
            Self::Notion => render_brand_svg_path("icons/link-notion.svg", size_px, color),
            Self::Slack => render_brand_svg_path("icons/link-slack.svg", size_px, color),
            Self::Google => render_brand_svg_path("icons/provider-google.svg", size_px, color),
            Self::Localhost => Icon::new(IconName::Globe)
                .size(gpui_kit::px(size_px))
                .text_color(color)
                .flex_shrink_0()
                .into_any_element(),
            Self::Directory => Icon::new(IconName::Folder)
                .size(gpui_kit::px(size_px))
                .text_color(color)
                .flex_shrink_0()
                .into_any_element(),
            Self::File => {
                let lower = label.to_ascii_lowercase();
                let icon = if lower.ends_with(".md")
                    || lower.ends_with(".mdx")
                    || lower.ends_with(".txt")
                    || lower.ends_with(".pdf")
                {
                    IconName::FileText
                } else {
                    IconName::FileCode
                };
                Icon::new(icon)
                    .size(gpui_kit::px(size_px))
                    .text_color(color)
                    .flex_shrink_0()
                    .into_any_element()
            }
            Self::Web => Icon::new(IconName::ExternalLink)
                .size(gpui_kit::px(size_px))
                .text_color(color)
                .flex_shrink_0()
                .into_any_element(),
        }
    }
}

#[derive(Clone)]
struct SmartLinkData {
    label: String,
    url: String,
    kind: SmartLinkKind,
}

fn extract_mdast_plain_text(nodes: &[markdown_ast::Node], out: &mut String) {
    for n in nodes {
        match n {
            markdown_ast::Node::Text(t) => out.push_str(&t.value),
            markdown_ast::Node::InlineCode(c) => out.push_str(&c.value),
            markdown_ast::Node::Emphasis(e) => extract_mdast_plain_text(&e.children, out),
            markdown_ast::Node::Strong(s) => extract_mdast_plain_text(&s.children, out),
            markdown_ast::Node::Delete(d) => extract_mdast_plain_text(&d.children, out),
            _ => {}
        }
    }
}

fn open_smart_link_target(
    raw_url: &str,
    cwd: &Path,
    weak_pane: &WeakEntity<AgentPaneView>,
    cx: &mut App,
) {
    let raw = raw_url.trim();
    if let Some(sha) = raw.strip_prefix("termemu-commit://") {
        let sha = sha.trim();
        if !sha.is_empty() {
            let sha_str = sha.to_string();
            let feedback_key = format!("sha-{sha_str}");
            let _ = weak_pane.update(cx, |this, cx| {
                this.copy_text_with_feedback_pub(feedback_key, sha_str, cx);
            });
        }
        return;
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        cx.open_url(raw);
        return;
    }
    if let Some(resolved) = resolve_workspace_path_smart(cwd, raw) {
        let _ = weak_pane.update(cx, |_, cx| {
            cx.emit(AgentPaneEvent::OpenFile { path: resolved });
        });
    }
}

struct SmartLinkPlugin {
    weak_pane: WeakEntity<AgentPaneView>,
    cwd: PathBuf,
    ui_mono: SharedString,
    is_dark: bool,
    accent: Hsla,
    show_git_chips: bool,
}

impl MarkdownPlugin for SmartLinkPlugin {
    fn name(&self) -> &str {
        "termemu-smart-link"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        _cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Link(link) = node else {
            return None;
        };
        let mut label = String::new();
        extract_mdast_plain_text(&link.children, &mut label);
        let trimmed = label.trim();
        let display = if trimmed.is_empty() {
            link.url
                .strip_prefix("https://")
                .or_else(|| link.url.strip_prefix("http://"))
                .unwrap_or(&link.url)
                .trim_end_matches('/')
                .to_string()
        } else {
            trimmed.to_string()
        };
        // Long prose links wrap better as native multi-line TextView links.
        if display.is_empty() || display.chars().count() > 64 {
            return None;
        }
        let kind = SmartLinkKind::classify(&link.url, &display);
        if kind == SmartLinkKind::Commit && !self.show_git_chips {
            return None;
        }
        Some(
            MarkdownNode::new(
                "termemu-smart-link",
                SmartLinkData {
                    label: display.clone(),
                    url: link.url.clone(),
                    kind,
                },
            )
            .text(display),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<SmartLinkData>()?;
        if data.kind == SmartLinkKind::Commit && !self.show_git_chips {
            return None;
        }
        let font_sz = f32::from(context.font_size()).clamp(10.5, 22.0);
        let chip_font_sz = if data.kind.uses_mono() {
            (font_sz * 0.88).clamp(10.0, 19.0)
        } else {
            (font_sz * 0.93).clamp(10.5, 20.0)
        };
        let icon_sz = (font_sz * 0.80).clamp(10.5, 14.5);
        let chip_h = (font_sz * 1.34).clamp(17.5, 28.0);
        let chip_px = if data.kind == SmartLinkKind::Commit {
            4.5
        } else {
            5.0
        };
        let base_col = data.kind.color(self.is_dark, self.accent);
        let text_col = if self.is_dark {
            mix_hsla(base_col, Hsla::white(), 0.14)
        } else {
            base_col
        };
        let bg_rest = base_col.opacity(if self.is_dark { 0.13 } else { 0.09 });
        let bg_hover = base_col.opacity(if self.is_dark { 0.25 } else { 0.18 });
        let border_rest = base_col.opacity(if self.is_dark { 0.28 } else { 0.24 });
        let border_hover = base_col.opacity(if self.is_dark { 0.58 } else { 0.50 });

        let range = node.source_range();
        let chip_id = SharedString::from(format!(
            "smart-link-{:x}-{}-{}",
            fast_str_hash(&data.url),
            range.as_ref().map_or(0, |r| r.start),
            range.as_ref().map_or(0, |r| r.end),
        ));
        let url_click = data.url.clone();
        let cwd_click = self.cwd.clone();
        let weak_click = self.weak_pane.clone();
        let mono_font = self.ui_mono.clone();

        let chip = div()
            .id(chip_id)
            .h(gpui_kit::px(chip_h))
            .px(gpui_kit::px(chip_px))
            .rounded(gpui_kit::px(5.0))
            .bg(bg_rest)
            .border_1()
            .border_color(border_rest)
            .hover(move |s| s.bg(bg_hover).border_color(border_hover))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(gpui_kit::px(3.5))
            .whitespace_nowrap()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                open_smart_link_target(&url_click, &cwd_click, &weak_click, cx);
            })
            .child(data.kind.render_icon(&data.label, icon_sz, base_col))
            .child(
                div()
                    .when(data.kind.uses_mono(), |d| d.font_family(mono_font))
                    .text_size(gpui_kit::px(chip_font_sz))
                    .line_height(gpui_kit::px(chip_h - 2.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_col)
                    .child(data.label.clone()),
            );

        Some(InlineElement::new(chip).with_baseline(gpui_kit::px(chip_h * 0.77)))
    }
}

/// Renders a Markdown `TextView` enhanced with destination-colored clickable inline link
/// chips (Linear, GitHub, Git commits, Figma, Notion, Slack, Google, workspace files & folders, web URLs).
pub fn render_smart_markdown_view(
    view: &AgentPaneView,
    id: SharedString,
    markdown: String,
    use_stream_fade: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let cwd = view.cwd.clone();
    let weak_pane = cx.entity().downgrade();
    let show_git_chips = cx
        .global::<AppThemeState>()
        .settings
        .agent_show_inline_git_chips;
    let cache_key = if show_git_chips {
        id.as_ref().to_string()
    } else {
        format!("{}-nogit", id.as_ref())
    };
    let state = view
        .rich_ui_ref()
        .cached_text_view(&cache_key, &markdown, cx);
    let ext = MarkdownExtensions::default().plugin(SmartLinkPlugin {
        weak_pane: weak_pane.clone(),
        cwd: cwd.clone(),
        ui_mono: tokens.ui_mono.clone(),
        is_dark: tokens.is_dark,
        accent: tokens.accent,
        show_git_chips,
    });
    TextView::new(&state)
        .selectable(true)
        .stream_fade(use_stream_fade)
        .markdown_extensions(ext)
        .on_link_click(move |url, _ev, _window, cx| {
            open_smart_link_target(url.as_ref(), &cwd, &weak_pane, cx);
        })
        .into_any_element()
}

/// Rewrites ATX headings outside fenced code blocks so CommonMark renders visible `#`
/// prefixes (e.g. `## Title` -> `## \#\# Title`), matching Console View typography.
fn inject_visible_heading_hashes(md: &str) -> String {
    let mut out = String::with_capacity(md.len() + 64);
    let mut active_fence: Option<(char, usize)> = None;

    for (idx, raw_line) in md.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let (line, has_cr) = match raw_line.strip_suffix('\r') {
            Some(stripped) => (stripped, true),
            None => (raw_line, false),
        };

        let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
        let after_indent = &line[leading_spaces..];

        if let Some((fence_ch, fence_len)) = active_fence {
            if leading_spaces <= 3 {
                let run = after_indent.chars().take_while(|&c| c == fence_ch).count();
                if run >= fence_len
                    && after_indent[run * fence_ch.len_utf8()..]
                        .chars()
                        .all(|c| c == ' ' || c == '\t')
                {
                    active_fence = None;
                }
            }
            out.push_str(raw_line);
            continue;
        }

        if leading_spaces <= 3 {
            let first_ch = after_indent.chars().next();
            if matches!(first_ch, Some('`' | '~')) {
                let fence_ch = first_ch.unwrap();
                let run = after_indent.chars().take_while(|&c| c == fence_ch).count();
                if run >= 3 {
                    let info = &after_indent[run..];
                    if fence_ch == '~' || !info.contains('`') {
                        active_fence = Some((fence_ch, run));
                        out.push_str(raw_line);
                        continue;
                    }
                }
            }

            let hash_count = after_indent.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hash_count) {
                let rest = &after_indent[hash_count..];
                if rest.starts_with(' ') || rest.starts_with('\t') {
                    let trimmed_rest = rest.trim_start_matches([' ', '\t']);
                    if !trimmed_rest.is_empty() && !trimmed_rest.starts_with("\\#") {
                        out.push_str(&line[..leading_spaces + hash_count]);
                        out.push(' ');
                        for _ in 0..hash_count {
                            out.push_str("\\#");
                        }
                        out.push_str(rest);
                        if has_cr {
                            out.push('\r');
                        }
                        continue;
                    }
                }
            }
        }

        out.push_str(raw_line);
    }

    out
}

// ── Rich Assistant Message Renderer ───────────────────────────────────────────

pub fn render_rich_markdown_body(
    view: &AgentPaneView,
    msg_id: &str,
    visible_text: &str,
    use_stream_fade: bool,
    font_sz: f32,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let segments = view
        .rich_ui_ref()
        .cached_parse_rich_markdown(msg_id, visible_text, &view.cwd);
    if segments.is_empty() {
        return div().into_any_element();
    }

    let (use_mono, line_h, show_heading_hashes) = {
        let settings = &cx.global::<AppThemeState>().settings;
        (
            settings.agent_font_style.uses_mono(settings.agent_chat_style),
            font_sz * settings.agent_line_height.clamp(1.25, 1.85),
            settings.agent_show_heading_hashes,
        )
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .children(segments.iter().enumerate().map(|(seg_idx, seg)| {
            let block_id = format!("{msg_id}-seg-{seg_idx}");
            match seg {
                RichMarkdownSegment::Markdown(md) => {
                    let (tv_id, md_rendered) = if show_heading_hashes {
                        (
                            SharedString::from(format!("md-{block_id}-h")),
                            inject_visible_heading_hashes(md),
                        )
                    } else {
                        (SharedString::from(format!("md-{block_id}")), md.clone())
                    };
                    div()
                        .w_full()
                        .when(use_mono, |d| d.font_family(tokens.ui_mono.clone()))
                        .text_size(px(font_sz))
                        .line_height(px(line_h))
                        .text_color(tokens.text)
                        .child(render_smart_markdown_view(
                            view,
                            tv_id,
                            md_rendered,
                            use_stream_fade,
                            tokens,
                            cx,
                        ))
                        .into_any_element()
                }
                RichMarkdownSegment::Chart(chart_block) => {
                    render_chart_block(view, &block_id, chart_block.clone(), tokens, cx)
                }
                RichMarkdownSegment::Diagram(diagram_block) => {
                    render_diagram_block(view, &block_id, diagram_block.clone(), tokens, cx)
                }
                RichMarkdownSegment::Code(code_spec) => {
                    render_code_script_card(view, &block_id, code_spec, None, tokens, cx)
                }
            }
        }))
        .into_any_element()
}

// ── Interactive Chart Card ────────────────────────────────────────────────────

fn render_chart_block(
    view: &AgentPaneView,
    block_id: &str,
    block: ChartBlock,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let (card_bg, header_bg, border_c) = card_surface_colors(tokens, cx);
    let pal = tokens.chart_palette();

    match block {
        ChartBlock::Streaming {
            title_hint,
            kind_hint,
        } => {
            let label = title_hint.unwrap_or_else(|| {
                kind_hint
                    .map(|k| format!("Building {} chart…", k.label()))
                    .unwrap_or_else(|| "Building interactive chart…".to_string())
            });
            div()
                .id(SharedString::from(format!("chart-stream-{block_id}")))
                .w_full()
                .rounded(px(11.0))
                .bg(card_bg)
                .border_1()
                .border_color(border_c)
                .px(px(14.0))
                .py(px(14.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(render_working_ring(view.anim_phase_val(), 14.0, tokens))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_muted)
                        .child(label),
                )
                .into_any_element()
        }
        ChartBlock::Invalid { raw, error } => {
            // Fall back cleanly to a collapsible code card with an error hint
            let spec = CodeBlockSpec::from_fence("json title=\"Chart Spec\"", &raw, false);
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(10.8))
                        .text_color(pal[5])
                        .child(format!("Chart spec could not be plotted: {error}")),
                )
                .child(render_code_script_card(view, block_id, &spec, None, tokens, cx))
                .into_any_element()
        }
        ChartBlock::Ready { spec, raw } => {
            render_ready_chart_card(view, block_id, &spec, &raw, card_bg, header_bg, border_c, tokens, cx)
        }
    }
}

pub fn render_ready_chart_card(
    view: &AgentPaneView,
    block_id: &str,
    spec: &ChartSpec,
    raw_json: &str,
    card_bg: Hsla,
    header_bg: Hsla,
    border_c: Hsla,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let pal = tokens.chart_palette();
    let rich = view.rich_ui_ref();
    let collapsed = rich.chart_collapsed.get(block_id).copied().unwrap_or(false);
    let active_mode = rich
        .chart_view_override
        .get(block_id)
        .copied()
        .unwrap_or(ChartViewMode::Kind(spec.kind));
    let hidden_series = rich
        .chart_hidden_series
        .get(block_id)
        .cloned()
        .unwrap_or_default();

    let compatible = spec.compatible_kinds();
    let title = spec
        .title
        .clone()
        .unwrap_or_else(|| format!("{} Chart", spec.kind.label()));
    let copy_key = format!("chart-csv-{block_id}");
    let copied = view.is_copied_key(&copy_key);
    let csv_payload = spec.to_csv();

    let bid_collapse = block_id.to_string();
    let bid_table = block_id.to_string();
    let bid_json = block_id.to_string();

    div()
        .id(SharedString::from(format!("chart-card-{block_id}")))
        .w_full()
        .rounded(px(11.0))
        .bg(card_bg)
        .border_1()
        .border_color(border_c)
        .overflow_hidden()
        .flex()
        .flex_col()
        // Top Toolbar
        .child(
            div()
                .w_full()
                .px(px(11.0))
                .py(px(7.0))
                .bg(header_bg)
                .when(!collapsed, |d| d.border_b_1().border_color(border_c))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                // Left: chevron + icon + title
                .child(
                    div()
                        .id(SharedString::from(format!("chart-hdr-toggle-{block_id}")))
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let cur = this
                                .rich_ui_mut()
                                .chart_collapsed
                                .get(&bid_collapse)
                                .copied()
                                .unwrap_or(false);
                            this.rich_ui_mut()
                                .chart_collapsed
                                .insert(bid_collapse.clone(), !cur);
                            cx.notify();
                        }))
                        .child(
                            Icon::new(if collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(11.5))
                            .text_color(tokens.text_faint),
                        )
                        .child(
                            Icon::new(IconName::ChartColumn)
                                .size(px(12.5))
                                .text_color(pal[0]),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(title),
                        )
                        .when_some(spec.unit.clone(), |el, unit| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.5))
                                    .bg(pal[0].opacity(0.14))
                                    .text_size(px(9.8))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(pal[0])
                                    .child(unit),
                            )
                        }),
                )
                // Right: interactive chart view switcher & export tools
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(2.5))
                        .children(compatible.into_iter().take(4).map(|k| {
                            let bid = block_id.to_string();
                            let is_active = active_mode == ChartViewMode::Kind(k);
                            tool_pill_button(
                                format!("chart-mode-{block_id}-{}", k.short_label()),
                                match k {
                                    ChartKind::Bar | ChartKind::HorizontalBar => {
                                        IconName::ChartColumn
                                    }
                                    ChartKind::Line | ChartKind::Area => IconName::TrendingUp,
                                    ChartKind::Pie | ChartKind::Donut => IconName::ChartPie,
                                    ChartKind::Radar => IconName::Compass,
                                    ChartKind::Sankey => IconName::Workflow,
                                },
                                k.short_label(),
                                is_active,
                                pal[0],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rich_ui_mut()
                                    .chart_view_override
                                    .insert(bid.clone(), ChartViewMode::Kind(k));
                                this.rich_ui_mut().chart_collapsed.insert(bid.clone(), false);
                                cx.notify();
                            }))
                        }))
                        .child(
                            tool_pill_button(
                                format!("chart-mode-tbl-{block_id}"),
                                IconName::Table,
                                "Table",
                                active_mode == ChartViewMode::Table,
                                pal[1],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rich_ui_mut()
                                    .chart_view_override
                                    .insert(bid_table.clone(), ChartViewMode::Table);
                                this.rich_ui_mut()
                                    .chart_collapsed
                                    .insert(bid_table.clone(), false);
                                cx.notify();
                            })),
                        )
                        .child(
                            tool_pill_button(
                                format!("chart-mode-json-{block_id}"),
                                IconName::Braces,
                                "",
                                active_mode == ChartViewMode::Json,
                                pal[4],
                                tokens,
                            )
                            .tooltip(|w, cx| Tooltip::new("Inspect chart JSON").build(w, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rich_ui_mut()
                                    .chart_view_override
                                    .insert(bid_json.clone(), ChartViewMode::Json);
                                this.rich_ui_mut()
                                    .chart_collapsed
                                    .insert(bid_json.clone(), false);
                                cx.notify();
                            })),
                        )
                        .child(
                            tool_pill_button(
                                format!("chart-copy-csv-{block_id}"),
                                if copied { IconName::Check } else { IconName::Copy },
                                if copied { "Copied" } else { "CSV" },
                                copied,
                                pal[2],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_feedback_pub(
                                    copy_key.clone(),
                                    csv_payload.clone(),
                                    cx,
                                );
                            })),
                        ),
                ),
        )
        // Body
        .when(!collapsed, |el| {
            let show_series_legend = spec.series.len() > 1
                && !matches!(active_mode, ChartViewMode::Table | ChartViewMode::Json);
            el.child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .when_some(spec.subtitle.clone(), |d, sub| {
                        d.child(
                            div()
                                .text_size(px(11.2))
                                .text_color(tokens.text_muted)
                                .child(sub),
                        )
                    })
                    .when(show_series_legend, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .children(spec.series.iter().enumerate().map(|(si, ser)| {
                                    let is_hidden = hidden_series.contains(&si);
                                    let c = pal[si % pal.len()];
                                    let bid = block_id.to_string();
                                    let total_series = spec.series.len();
                                    div()
                                        .id(SharedString::from(format!(
                                            "chart-leg-{block_id}-{si}"
                                        )))
                                        .cursor_pointer()
                                        .px(px(7.0))
                                        .py(px(2.5))
                                        .rounded(px(6.0))
                                        .bg(if is_hidden {
                                            transparent_black()
                                        } else {
                                            c.opacity(0.14)
                                        })
                                        .border_1()
                                        .border_color(if is_hidden {
                                            border_c
                                        } else {
                                            c.opacity(0.45)
                                        })
                                        .opacity(if is_hidden { 0.45 } else { 1.0 })
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .text_size(px(10.5))
                                        .text_color(tokens.text)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let set = this
                                                .rich_ui_mut()
                                                .chart_hidden_series
                                                .entry(bid.clone())
                                                .or_default();
                                            if set.contains(&si) {
                                                set.remove(&si);
                                            } else if set.len() + 1 < total_series {
                                                set.insert(si);
                                            }
                                            cx.notify();
                                        }))
                                        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(c))
                                        .child(ser.name.clone())
                                })),
                        )
                    })
                    .child(match active_mode {
                        ChartViewMode::Table => render_chart_table(spec, tokens, border_c),
                        ChartViewMode::Json => div()
                            .id(SharedString::from(format!("chart-json-{block_id}")))
                            .w_full()
                            .overflow_hidden()
                            .child(seamless_code_text_view(
                                view,
                                format!("chart-json-tv-{block_id}"),
                                "json",
                                raw_json,
                                tokens,
                                cx,
                            ))
                            .into_any_element(),
                        ChartViewMode::Kind(kind) => render_chart_plot(
                            block_id,
                            spec,
                            kind,
                            &hidden_series,
                            tokens,
                            cx,
                        ),
                    }),
            )
        })
        .into_any_element()
}

#[derive(Clone)]
struct SinglePoint {
    label: SharedString,
    value: f64,
    color: Hsla,
}

#[derive(Clone)]
struct MultiPoint {
    label: SharedString,
    values: Vec<f64>,
}

#[derive(Clone)]
struct SankeyNodeDatum {
    label: SharedString,
    color: Hsla,
}

fn render_chart_plot(
    block_id: &str,
    spec: &ChartSpec,
    kind: ChartKind,
    hidden_series: &HashSet<usize>,
    tokens: &ThemeTokens,
    _cx: &gpui_kit::App,
) -> AnyElement {
    let pal = tokens.chart_palette();
    let visible_indices: Vec<usize> = (0..spec.series.len())
        .filter(|i| !hidden_series.contains(i))
        .collect();
    let unit_clone = spec.unit.clone();
    let fmt_val = move |v: f64| -> SharedString {
        let base = format_compact_number(v);
        match unit_clone.as_deref().map(str::trim) {
            Some(u) if !u.is_empty() => {
                if u == "$" || u == "€" || u == "£" {
                    format!("{u}{base}").into()
                } else if u == "%" {
                    format!("{base}%").into()
                } else {
                    format!("{base} {u}").into()
                }
            }
            _ => base.into(),
        }
    };

    match kind {
        ChartKind::Sankey => {
            if spec.sankey_nodes.is_empty() || spec.sankey_links.is_empty() {
                return div()
                    .text_size(px(11.5))
                    .text_color(tokens.text_muted)
                    .child("No flow links to display.")
                    .into_any_element();
            }
            let nodes: Vec<SankeyNodeDatum> = spec
                .sankey_nodes
                .iter()
                .enumerate()
                .map(|(i, n)| SankeyNodeDatum {
                    label: SharedString::from(n.label.clone()),
                    color: pal[i % pal.len()],
                })
                .collect();
            let links: Vec<SankeyLink> = spec
                .sankey_links
                .iter()
                .map(|l| SankeyLink::new(l.source, l.target, l.value))
                .collect();
            let fmt = fmt_val.clone();
            div()
                .w_full()
                .h(px(240.0))
                .child(
                    SankeyChart::new(nodes, links)
                        .id(SharedString::from(format!("plt-sankey-{block_id}")))
                        .node_corner_radius(gpui_kit::px(3.0))
                        .node_color(|n| n.color)
                        .node_label(|n| n.label.clone())
                        .tooltip_name(|n| n.label.clone())
                        .tooltip_value(move |_, v| fmt(v))
                        .appear(false)
                        .interactive(true),
                )
                .into_any_element()
        }
        ChartKind::Bar | ChartKind::HorizontalBar => {
            let active_si = visible_indices.first().copied().unwrap_or(0);
            let Some(ser) = spec.series.get(active_si) else {
                return div().into_any_element();
            };
            let multi_color_bars = spec.series.len() == 1 && spec.labels.len() <= 8;
            let series_color = pal[active_si % pal.len()];
            let rows: Vec<SinglePoint> = spec
                .labels
                .iter()
                .enumerate()
                .map(|(i, lbl)| SinglePoint {
                    label: SharedString::from(lbl.clone()),
                    value: ser.values.get(i).copied().unwrap_or(0.0),
                    color: if multi_color_bars {
                        pal[i % pal.len()]
                    } else {
                        series_color
                    },
                })
                .collect();
            let horizontal = kind == ChartKind::HorizontalBar;
            let height_px = if horizontal {
                (rows.len() as f32 * 30.0 + 48.0).clamp(180.0, 320.0)
            } else {
                235.0
            };
            let fmt_t = fmt_val.clone();
            let fmt_axis = fmt_val.clone();
            let mut chart = BarChart::new(rows)
                .id(SharedString::from(format!(
                    "plt-bar-{block_id}-{}-{active_si}",
                    if horizontal { "h" } else { "v" }
                )))
                .band(|d| d.label.clone())
                .value(|d| d.value)
                .fill(|d, _, _, _| d.color)
                .corner_radii(Corners::all(gpui_kit::px(4.0)))
                .value_axis(true)
                .value_tick_format(move |v| fmt_axis(v))
                .grid(true)
                .name(SharedString::from(ser.name.clone()))
                .tooltip_value(move |_, v| fmt_t(v))
                .appear(false)
                .interactive(true);
            if horizontal {
                chart = chart.alignment(BarAlignment::Left);
            }
            div().w_full().h(px(height_px)).child(chart).into_any_element()
        }
        ChartKind::Line if visible_indices.len() <= 1 => {
            let active_si = visible_indices.first().copied().unwrap_or(0);
            let Some(ser) = spec.series.get(active_si) else {
                return div().into_any_element();
            };
            let c = pal[active_si % pal.len()];
            let rows: Vec<SinglePoint> = spec
                .labels
                .iter()
                .enumerate()
                .map(|(i, lbl)| SinglePoint {
                    label: SharedString::from(lbl.clone()),
                    value: ser.values.get(i).copied().unwrap_or(0.0),
                    color: c,
                })
                .collect();
            let fmt_t = fmt_val.clone();
            div()
                .w_full()
                .h(px(235.0))
                .child(
                    LineChart::new(rows)
                        .id(SharedString::from(format!("plt-line-{block_id}-{active_si}")))
                        .x(|d| d.label.clone())
                        .y(|d| d.value)
                        .stroke(c)
                        .natural()
                        .dot()
                        .y_axis(true)
                        .grid(true)
                        .name(SharedString::from(ser.name.clone()))
                        .tooltip_value(move |_, v| fmt_t(v))
                        .appear(false)
                        .interactive(true),
                )
                .into_any_element()
        }
        ChartKind::Area | ChartKind::Line => {
            let is_line_only = kind == ChartKind::Line;
            let rows: Vec<MultiPoint> = spec
                .labels
                .iter()
                .enumerate()
                .map(|(i, lbl)| MultiPoint {
                    label: SharedString::from(lbl.clone()),
                    values: visible_indices
                        .iter()
                        .map(|&si| spec.series[si].values.get(i).copied().unwrap_or(0.0))
                        .collect(),
                })
                .collect();
            let fmt_t = fmt_val.clone();
            let mut chart = AreaChart::new(rows)
                .id(SharedString::from(format!(
                    "plt-area-{block_id}-{}-{}",
                    if is_line_only { "l" } else { "a" },
                    visible_indices.len()
                )))
                .x(|d| d.label.clone())
                .y_axis(true)
                .grid(true)
                .tooltip_value(move |_, _, v| fmt_t(v))
                .appear(false)
                .interactive(true);

            for (pos, &si) in visible_indices.iter().enumerate() {
                let c = pal[si % pal.len()];
                let fill_bg = if is_line_only {
                    transparent_black().into()
                } else {
                    linear_gradient(
                        0.0,
                        linear_color_stop(c.opacity(0.30), 0.0),
                        linear_color_stop(c.opacity(0.02), 1.0),
                    )
                };
                chart = chart
                    .y(move |d: &MultiPoint| d.values.get(pos).copied().unwrap_or(0.0))
                    .stroke(c)
                    .fill(fill_bg)
                    .natural()
                    .name(SharedString::from(spec.series[si].name.clone()));
            }
            div().w_full().h(px(235.0)).child(chart).into_any_element()
        }
        ChartKind::Pie | ChartKind::Donut => {
            let active_si = visible_indices.first().copied().unwrap_or(0);
            let Some(ser) = spec.series.get(active_si) else {
                return div().into_any_element();
            };
            let rows: Vec<SinglePoint> = spec
                .labels
                .iter()
                .enumerate()
                .filter_map(|(i, lbl)| {
                    let v = ser.values.get(i).copied().unwrap_or(0.0);
                    (v > 0.0).then(|| SinglePoint {
                        label: SharedString::from(lbl.clone()),
                        value: v,
                        color: pal[i % pal.len()],
                    })
                })
                .collect();
            let is_donut = kind == ChartKind::Donut;
            let fmt_t = fmt_val.clone();
            let mut chart = PieChart::new(rows)
                .id(SharedString::from(format!(
                    "plt-pie-{block_id}-{}",
                    if is_donut { "d" } else { "p" }
                )))
                .value(|d| d.value as f32)
                .color(|d| d.color)
                .pad_angle(0.025)
                .label(|d| d.label.clone())
                .label_color(tokens.text_muted)
                .tooltip_name(|d| d.label.clone())
                .tooltip_value(move |_, v, share| {
                    format!("{} ({:.0}%)", fmt_t(v as f64), share * 100.0).into()
                })
                .appear(false)
                .interactive(true);
            if is_donut {
                chart = chart.inner_radius_ratio(0.56);
            }
            div().w_full().h(px(240.0)).child(chart).into_any_element()
        }
        ChartKind::Radar => {
            let rows: Vec<MultiPoint> = spec
                .labels
                .iter()
                .enumerate()
                .map(|(i, lbl)| MultiPoint {
                    label: SharedString::from(lbl.clone()),
                    values: visible_indices
                        .iter()
                        .map(|&si| spec.series[si].values.get(i).copied().unwrap_or(0.0))
                        .collect(),
                })
                .collect();
            let fmt_t = fmt_val.clone();
            let mut chart = RadarChart::new(rows)
                .id(SharedString::from(format!(
                    "plt-radar-{block_id}-{}",
                    visible_indices.len()
                )))
                .label(|d| d.label.clone())
                .label_color(tokens.text_muted)
                .grid(true)
                .dot()
                .tooltip_value(move |_, _, v| fmt_t(v))
                .appear(false)
                .interactive(true);
            for (pos, &si) in visible_indices.iter().enumerate() {
                let c = pal[si % pal.len()];
                chart = chart
                    .value(move |d: &MultiPoint| d.values.get(pos).copied().unwrap_or(0.0))
                    .stroke(c)
                    .fill(c.opacity(0.22))
                    .name(SharedString::from(spec.series[si].name.clone()));
            }
            div().w_full().h(px(250.0)).child(chart).into_any_element()
        }
    }
}

fn render_chart_table(spec: &ChartSpec, tokens: &ThemeTokens, border_c: Hsla) -> AnyElement {
    let is_dark = tokens.is_dark;
    let row_hover = if is_dark {
        Hsla::white().opacity(0.04)
    } else {
        Hsla::black().opacity(0.035)
    };
    let pal = tokens.chart_palette();

    if spec.kind == ChartKind::Sankey && !spec.sankey_links.is_empty() {
        return div()
            .w_full()
            .rounded(px(8.0))
            .border_1()
            .border_color(border_c)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(row_hover)
                    .border_b_1()
                    .border_color(border_c)
                    .flex()
                    .items_center()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.text_muted)
                    .child(div().flex_1().child("Source"))
                    .child(div().flex_1().child("Target"))
                    .child(div().w(px(90.0)).text_right().child("Value")),
            )
            .children(spec.sankey_links.iter().enumerate().map(|(i, l)| {
                let s = spec
                    .sankey_nodes
                    .get(l.source)
                    .map(|n| n.label.clone())
                    .unwrap_or_default();
                let t = spec
                    .sankey_nodes
                    .get(l.target)
                    .map(|n| n.label.clone())
                    .unwrap_or_default();
                div()
                    .px(px(10.0))
                    .py(px(5.5))
                    .when(i > 0, |d| d.border_t_1().border_color(border_c.opacity(0.6)))
                    .hover(move |st| st.bg(row_hover))
                    .flex()
                    .items_center()
                    .text_size(px(11.3))
                    .text_color(tokens.text)
                    .child(div().flex_1().min_w_0().truncate().child(s))
                    .child(div().flex_1().min_w_0().truncate().child(t))
                    .child(
                        div()
                            .w(px(90.0))
                            .font_family(tokens.ui_mono.clone())
                            .text_right()
                            .child(spec.format_value(l.value)),
                    )
            }))
            .into_any_element();
    }

    let x_hdr = spec.x_label.as_deref().unwrap_or("Category").to_string();
    div()
        .w_full()
        .rounded(px(8.0))
        .border_1()
        .border_color(border_c)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .bg(row_hover)
                .border_b_1()
                .border_color(border_c)
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tokens.text_muted)
                .child(div().flex_1().min_w_0().truncate().child(x_hdr))
                .children(spec.series.iter().enumerate().map(|(si, ser)| {
                    div()
                        .w(px(96.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(5.0))
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(pal[si % pal.len()]),
                        )
                        .child(ser.name.clone())
                })),
        )
        .children(spec.labels.iter().enumerate().map(|(ri, lbl)| {
            div()
                .px(px(10.0))
                .py(px(5.5))
                .when(ri > 0, |d| d.border_t_1().border_color(border_c.opacity(0.6)))
                .hover(move |st| st.bg(row_hover))
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(11.3))
                .text_color(tokens.text)
                .child(div().flex_1().min_w_0().truncate().child(lbl.clone()))
                .children(spec.series.iter().map(|ser| {
                    let v = ser.values.get(ri).copied().unwrap_or(0.0);
                    div()
                        .w(px(96.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_right()
                        .text_color(tokens.text_muted)
                        .child(spec.format_value(v))
                }))
        }))
        .into_any_element()
}

// ── Interactive Diagram Card ──────────────────────────────────────────────────

fn render_diagram_block(
    view: &AgentPaneView,
    block_id: &str,
    block: DiagramBlock,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let (card_bg, header_bg, border_c) = card_surface_colors(tokens, cx);
    let pal = tokens.chart_palette();

    match block {
        DiagramBlock::Streaming { kind_hint } => div()
            .id(SharedString::from(format!("diag-stream-{block_id}")))
            .w_full()
            .rounded(px(11.0))
            .bg(card_bg)
            .border_1()
            .border_color(border_c)
            .px(px(14.0))
            .py(px(14.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(render_working_ring(view.anim_phase_val(), 14.0, tokens))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text_muted)
                    .child(format!("Drawing {} diagram…", kind_hint.label())),
            )
            .into_any_element(),
        DiagramBlock::Invalid { raw, error } => {
            let spec = CodeBlockSpec::from_fence("mermaid title=\"Diagram\"", &raw, false);
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(10.8))
                        .text_color(pal[5])
                        .child(format!("Diagram preview unavailable: {error}")),
                )
                .child(render_code_script_card(view, block_id, &spec, None, tokens, cx))
                .into_any_element()
        }
        DiagramBlock::Ready { spec, raw } => {
            render_ready_diagram_card(view, block_id, &spec, &raw, card_bg, header_bg, border_c, tokens, cx)
        }
    }
}

fn render_ready_diagram_card(
    view: &AgentPaneView,
    block_id: &str,
    spec: &DiagramSpec,
    raw_source: &str,
    card_bg: Hsla,
    header_bg: Hsla,
    border_c: Hsla,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let pal = tokens.chart_palette();
    let rich = view.rich_ui_ref();
    let collapsed = rich.diagram_collapsed.get(block_id).copied().unwrap_or(false);
    let show_source = rich.diagram_show_source.get(block_id).copied().unwrap_or(false);
    let zoom = rich
        .diagram_zoom
        .get(block_id)
        .copied()
        .unwrap_or(1.0)
        .clamp(0.65, 1.5);
    let selected_node = rich.diagram_selected_node.get(block_id).cloned();

    let title = spec
        .title()
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} Diagram", spec.kind().label()));
    let summary_badge = spec.summary_badge();

    let copy_key = format!("diag-copy-{block_id}");
    let copied = view.is_copied_key(&copy_key);
    let raw_for_copy = raw_source.to_string();

    let is_flowchart = spec.kind() == DiagramKind::Flowchart;
    let effective_dir = match spec {
        DiagramSpec::Flowchart { direction, .. } => rich
            .diagram_direction_override
            .get(block_id)
            .copied()
            .unwrap_or(*direction),
        DiagramSpec::Sequence { .. } => DiagramDirection::LeftRight,
    };

    let bid_col = block_id.to_string();
    let bid_dir = block_id.to_string();
    let bid_zin = block_id.to_string();
    let bid_zout = block_id.to_string();
    let bid_zrst = block_id.to_string();
    let bid_src = block_id.to_string();

    div()
        .id(SharedString::from(format!("diag-card-{block_id}")))
        .w_full()
        .rounded(px(11.0))
        .bg(card_bg)
        .border_1()
        .border_color(border_c)
        .overflow_hidden()
        .flex()
        .flex_col()
        // Top Toolbar
        .child(
            div()
                .w_full()
                .px(px(11.0))
                .py(px(7.0))
                .bg(header_bg)
                .when(!collapsed, |d| d.border_b_1().border_color(border_c))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .id(SharedString::from(format!("diag-hdr-toggle-{block_id}")))
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let cur = this
                                .rich_ui_mut()
                                .diagram_collapsed
                                .get(&bid_col)
                                .copied()
                                .unwrap_or(false);
                            this.rich_ui_mut()
                                .diagram_collapsed
                                .insert(bid_col.clone(), !cur);
                            cx.notify();
                        }))
                        .child(
                            Icon::new(if collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(11.5))
                            .text_color(tokens.text_faint),
                        )
                        .child(Icon::new(IconName::Workflow).size(px(12.5)).text_color(pal[1]))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(title),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child(summary_badge),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(2.5))
                        .when(is_flowchart && !show_source, |el| {
                            let next_dir = effective_dir.toggled_axis();
                            el.child(
                                tool_pill_button(
                                    format!("diag-dir-{block_id}"),
                                    IconName::ArrowRightLeft,
                                    effective_dir.short_label(),
                                    false,
                                    pal[1],
                                    tokens,
                                )
                                .tooltip(|w, cx| {
                                    Tooltip::new("Switch diagram direction (TD ↔ LR)").build(w, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.rich_ui_mut()
                                        .diagram_direction_override
                                        .insert(bid_dir.clone(), next_dir);
                                    cx.notify();
                                })),
                            )
                        })
                        .when(!show_source, |el| {
                            el.child(
                                tool_pill_button(
                                    format!("diag-zout-{block_id}"),
                                    IconName::Minus,
                                    "",
                                    false,
                                    tokens.accent,
                                    tokens,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let z = this
                                        .rich_ui_mut()
                                        .diagram_zoom
                                        .get(&bid_zout)
                                        .copied()
                                        .unwrap_or(1.0);
                                    this.rich_ui_mut()
                                        .diagram_zoom
                                        .insert(bid_zout.clone(), (z - 0.15).clamp(0.65, 1.5));
                                    cx.notify();
                                })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("diag-zrst-{block_id}")))
                                    .cursor_pointer()
                                    .px(px(4.5))
                                    .text_size(px(10.0))
                                    .font_family(tokens.ui_mono.clone())
                                    .text_color(tokens.text_faint)
                                    .hover(|s| s.text_color(tokens.text))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rich_ui_mut()
                                            .diagram_zoom
                                            .insert(bid_zrst.clone(), 1.0);
                                        cx.notify();
                                    }))
                                    .child(format!("{}%", (zoom * 100.0).round() as i32)),
                            )
                            .child(
                                tool_pill_button(
                                    format!("diag-zin-{block_id}"),
                                    IconName::Plus,
                                    "",
                                    false,
                                    tokens.accent,
                                    tokens,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let z = this
                                        .rich_ui_mut()
                                        .diagram_zoom
                                        .get(&bid_zin)
                                        .copied()
                                        .unwrap_or(1.0);
                                    this.rich_ui_mut()
                                        .diagram_zoom
                                        .insert(bid_zin.clone(), (z + 0.15).clamp(0.65, 1.5));
                                    cx.notify();
                                })),
                            )
                        })
                        .child(
                            tool_pill_button(
                                format!("diag-src-{block_id}"),
                                IconName::SquareCode,
                                "Source",
                                show_source,
                                pal[4],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let cur = this
                                    .rich_ui_mut()
                                    .diagram_show_source
                                    .get(&bid_src)
                                    .copied()
                                    .unwrap_or(false);
                                this.rich_ui_mut()
                                    .diagram_show_source
                                    .insert(bid_src.clone(), !cur);
                                this.rich_ui_mut()
                                    .diagram_collapsed
                                    .insert(bid_src.clone(), false);
                                cx.notify();
                            })),
                        )
                        .child(
                            tool_pill_button(
                                format!("diag-copy-{block_id}"),
                                if copied { IconName::Check } else { IconName::Copy },
                                if copied { "Copied" } else { "Copy" },
                                copied,
                                pal[2],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_feedback_pub(
                                    copy_key.clone(),
                                    raw_for_copy.clone(),
                                    cx,
                                );
                            })),
                        ),
                ),
        )
        // Body
        .when(!collapsed, |el| {
            if show_source {
                el.child(
                    div()
                        .id(SharedString::from(format!("diag-src-body-{block_id}")))
                        .w_full()
                        .overflow_hidden()
                        .p(px(12.0))
                        .child(seamless_code_text_view(
                            view,
                            format!("diag-src-tv-{block_id}"),
                            "mermaid",
                            raw_source,
                            tokens,
                            cx,
                        )),
                )
            } else {
                match spec {
                    DiagramSpec::Flowchart {
                        nodes,
                        edges,
                        groups,
                        ..
                    } => el.child(render_interactive_flowchart(
                        view,
                        block_id,
                        nodes,
                        edges,
                        groups,
                        effective_dir,
                        zoom,
                        selected_node.as_deref(),
                        border_c,
                        tokens,
                        cx,
                    )),
                    DiagramSpec::Sequence {
                        participants,
                        messages,
                        ..
                    } => el.child(render_interactive_sequence(
                        view,
                        block_id,
                        participants,
                        messages,
                        zoom,
                        tokens,
                    )),
                }
            }
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_interactive_flowchart(
    view: &AgentPaneView,
    block_id: &str,
    nodes: &[term_core::DiagramNode],
    edges: &[term_core::DiagramEdge],
    groups: &[term_core::DiagramGroup],
    direction: DiagramDirection,
    zoom: f32,
    selected_node_id: Option<&str>,
    border_c: Hsla,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let layout = view
        .rich_ui_ref()
        .cached_flowchart_layout(block_id, nodes, edges, groups, direction);
    let pal = tokens.chart_palette();
    let is_dark = tokens.is_dark;
    let cw = (layout.width * zoom).max(260.0);
    let ch = (layout.height * zoom).max(150.0);

    // Compute connected neighborhood when a node is selected
    let mut connected_nodes: HashSet<String> = HashSet::new();
    let mut incoming_labels: Vec<String> = Vec::new();
    let mut outgoing_labels: Vec<String> = Vec::new();
    if let Some(sel) = selected_node_id {
        connected_nodes.insert(sel.to_string());
        for e in &layout.edges {
            if e.from == sel {
                connected_nodes.insert(e.to.clone());
                let target_lbl = layout
                    .nodes
                    .iter()
                    .find(|n| n.id == e.to)
                    .map(|n| n.label.replace('\n', " "))
                    .unwrap_or_else(|| e.to.clone());
                outgoing_labels.push(target_lbl);
            }
            if e.to == sel {
                connected_nodes.insert(e.from.clone());
                let src_lbl = layout
                    .nodes
                    .iter()
                    .find(|n| n.id == e.from)
                    .map(|n| n.label.replace('\n', " "))
                    .unwrap_or_else(|| e.from.clone());
                incoming_labels.push(src_lbl);
            }
        }
    }

    // Clone data for GPU canvas edge/group painting
    let edges_paint = layout.edges.clone();
    let groups_paint = layout.groups.clone();
    let sel_paint = selected_node_id.map(str::to_string);
    let edge_base = if is_dark {
        tokens.text_faint.opacity(0.72)
    } else {
        tokens.text_faint.opacity(0.85)
    };
    let edge_hi = tokens.accent;

    let canvas_el = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();

            // 1. Subgraph containers
            for grp in &groups_paint {
                let c = pal[grp.color_index % pal.len()];
                let gx = ox + grp.x * zoom;
                let gy = oy + grp.y * zoom;
                let gw = grp.width * zoom;
                let gh = grp.height * zoom;
                window.paint_quad(quad(
                    Bounds::new(point(px(gx), px(gy)), size(px(gw), px(gh))),
                    Corners::all(px(10.0 * zoom)),
                    c.opacity(if is_dark { 0.065 } else { 0.055 }),
                    Edges::all(px(1.0)),
                    c.opacity(0.32),
                    BorderStyle::Dashed,
                ));
            }

            // 2. Edges & Arrowheads
            for e in &edges_paint {
                if e.points.len() < 2 {
                    continue;
                }
                let is_connected = sel_paint
                    .as_deref()
                    .is_some_and(|s| e.from == s || e.to == s);
                let is_dimmed = sel_paint.is_some() && !is_connected;
                let stroke_c = if is_connected {
                    edge_hi
                } else if is_dimmed {
                    edge_base.opacity(0.24)
                } else {
                    edge_base
                };
                let stroke_w = match e.style {
                    DiagramEdgeStyle::Thick => 2.5,
                    _ => {
                        if is_connected {
                            2.1
                        } else {
                            1.5
                        }
                    }
                };

                let pts: Vec<Point<Pixels>> = e
                    .points
                    .iter()
                    .map(|&(x, y)| point(px(ox + x * zoom), px(oy + y * zoom)))
                    .collect();

                if e.style == DiagramEdgeStyle::Dashed {
                    paint_dashed_curve(&pts, stroke_w, stroke_c, window);
                } else {
                    let mut pb = PathBuilder::stroke(px(stroke_w));
                    pb.move_to(pts[0]);
                    if pts.len() == 4 {
                        pb.cubic_bezier_to(pts[3], pts[1], pts[2]);
                    } else {
                        for p in &pts[1..] {
                            pb.line_to(*p);
                        }
                    }
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, stroke_c);
                    }
                }

                // Arrowhead at target
                let n = pts.len();
                paint_arrowhead(pts[n - 2], pts[n - 1], 7.0 * zoom, stroke_c, window);
                if e.bidirectional {
                    paint_arrowhead(pts[1], pts[0], 7.0 * zoom, stroke_c, window);
                }
            }
        },
    )
    .absolute()
    .size_full();

    let node_bg_base = if is_dark {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.055)
    } else {
        Hsla::white().opacity(0.92)
    };

    let selected_info = selected_node_id.and_then(|sid| {
        layout
            .nodes
            .iter()
            .find(|n| n.id == sid)
            .map(|n| (n.id.clone(), n.label.replace('\n', " ")))
    });
    let inspector_file = selected_info
        .as_ref()
        .and_then(|(_, lbl)| find_workspace_path_in_label(&view.cwd, lbl));
    let bid_clear = block_id.to_string();

    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .id(SharedString::from(format!("diag-scroll-{block_id}")))
                .w_full()
                .overflow_hidden()
                .child(
                    div()
                        .relative()
                        .w(px(cw))
                        .h(px(ch))
                        .mx_auto()
                        .child(canvas_el)
                        // Group title pills
                        .children(layout.groups.iter().map(|grp| {
                            let c = pal[grp.color_index % pal.len()];
                            div()
                                .absolute()
                                .left(px((grp.x + 10.0) * zoom))
                                .top(px((grp.y + 5.0) * zoom))
                                .text_size(px((10.0 * zoom).clamp(8.5, 13.0)))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.opacity(0.9))
                                .child(grp.label.clone())
                        }))
                        // Edge labels
                        .children(layout.edges.iter().enumerate().filter_map(|(ei, e)| {
                            let (Some(lbl), Some((lx, ly))) = (&e.label, e.label_pos) else {
                                return None;
                            };
                            let is_conn = selected_node_id
                                .is_some_and(|s| e.from == s || e.to == s);
                            let dimmed = selected_node_id.is_some() && !is_conn;
                            let est_w = (lbl.chars().count() as f32 * 5.8 + 12.0).clamp(36.0, 128.0);
                            Some(
                                div()
                                    .id(SharedString::from(format!(
                                        "diag-elbl-{block_id}-{ei}"
                                    )))
                                    .absolute()
                                    .left(px((lx - est_w * 0.5) * zoom))
                                    .top(px((ly - 9.0) * zoom))
                                    .max_w(px(132.0 * zoom))
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(node_bg_base.opacity(0.95))
                                    .border_1()
                                    .border_color(if is_conn {
                                        tokens.accent.opacity(0.55)
                                    } else {
                                        border_c
                                    })
                                    .opacity(if dimmed { 0.32 } else { 1.0 })
                                    .text_size(px((9.5 * zoom).clamp(8.0, 12.0)))
                                    .text_color(if is_conn {
                                        tokens.text
                                    } else {
                                        tokens.text_muted
                                    })
                                    .truncate()
                                    .child(lbl.clone()),
                            )
                        }))
                        // Interactive Nodes
                        .children(layout.nodes.iter().map(|node| {
                            let c = pal[node.color_index % pal.len()];
                            let is_selected = selected_node_id == Some(node.id.as_str());
                            let is_neighbor = connected_nodes.contains(&node.id);
                            let dimmed = selected_node_id.is_some() && !is_neighbor;
                            let radius = match node.shape {
                                DiagramNodeShape::Rect => 4.0,
                                DiagramNodeShape::Stadium | DiagramNodeShape::Circle => {
                                    node.height * 0.5
                                }
                                DiagramNodeShape::Diamond => 12.0,
                                _ => 8.0,
                            };
                            let bid = block_id.to_string();
                            let nid = node.id.clone();

                            div()
                                .id(SharedString::from(format!(
                                    "diag-node-{block_id}-{}",
                                    node.id
                                )))
                                .cursor_pointer()
                                .absolute()
                                .left(px(node.x * zoom))
                                .top(px(node.y * zoom))
                                .w(px(node.width * zoom))
                                .h(px(node.height * zoom))
                                .px(px(8.0 * zoom))
                                .rounded(px(radius * zoom))
                                .bg(if is_selected {
                                    mix_hsla(node_bg_base, c, 0.24)
                                } else {
                                    mix_hsla(node_bg_base, c, if is_dark { 0.08 } else { 0.06 })
                                })
                                .border_1()
                                .border_color(if is_selected {
                                    c
                                } else {
                                    c.opacity(if is_dark { 0.45 } else { 0.55 })
                                })
                                .when(node.shape == DiagramNodeShape::Database, |d| {
                                    d.border_t_2().border_b_2()
                                })
                                .when(node.shape == DiagramNodeShape::Subroutine, |d| {
                                    d.border_l_2().border_r_2()
                                })
                                .opacity(if dimmed { 0.36 } else { 1.0 })
                                .hover(move |s| s.border_color(c))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_center()
                                .text_size(px((11.2 * zoom).clamp(9.0, 14.0)))
                                .font_weight(if is_selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(tokens.text)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let sel_map = &mut this.rich_ui_mut().diagram_selected_node;
                                    if sel_map.get(&bid).map(String::as_str) == Some(nid.as_str()) {
                                        sel_map.remove(&bid);
                                    } else {
                                        sel_map.insert(bid.clone(), nid.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(div().min_w_0().truncate().child(node.label.clone()))
                        })),
                ),
        )
        // Interactive Node Inspector bar (when a node is clicked)
        .when_some(selected_info, |el, (_nid, lbl)| {
            el.child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(7.0))
                    .border_t_1()
                    .border_color(border_c)
                    .bg(if is_dark {
                        Hsla::white().opacity(0.025)
                    } else {
                        Hsla::black().opacity(0.025)
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(10.8))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child(lbl),
                            )
                            .when(!incoming_labels.is_empty(), |r| {
                                r.child(
                                    div()
                                        .text_color(tokens.text_muted)
                                        .child(format!("← {}", incoming_labels.join(", "))),
                                )
                            })
                            .when(!outgoing_labels.is_empty(), |r| {
                                r.child(
                                    div()
                                        .text_color(tokens.text_muted)
                                        .child(format!("→ {}", outgoing_labels.join(", "))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .when_some(inspector_file, |r, path| {
                                r.child(
                                    tool_pill_button(
                                        format!("diag-open-file-{block_id}"),
                                        IconName::ExternalLink,
                                        "Open File",
                                        true,
                                        tokens.accent,
                                        tokens,
                                    )
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(AgentPaneEvent::OpenFile { path: path.clone() });
                                    })),
                                )
                            })
                            .child(
                                tool_pill_button(
                                    format!("diag-clear-sel-{block_id}"),
                                    IconName::X,
                                    "",
                                    false,
                                    tokens.text_muted,
                                    tokens,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.rich_ui_mut().diagram_selected_node.remove(&bid_clear);
                                    cx.notify();
                                })),
                            ),
                    ),
            )
        })
        .into_any_element()
}

fn render_interactive_sequence(
    view: &AgentPaneView,
    block_id: &str,
    participants: &[term_core::SequenceParticipant],
    messages: &[term_core::SequenceMessage],
    zoom: f32,
    tokens: &ThemeTokens,
) -> AnyElement {
    let layout = view
        .rich_ui_ref()
        .cached_sequence_layout(block_id, participants, messages);
    let pal = tokens.chart_palette();
    let is_dark = tokens.is_dark;
    let cw = (layout.width * zoom).max(280.0);
    let ch = (layout.height * zoom).max(160.0);

    let cols_paint = layout.columns.clone();
    let msgs_paint = layout.messages.clone();
    let lifeline_top = layout.lifeline_top;
    let lifeline_bottom = layout.lifeline_bottom;
    let line_c = tokens.text_faint.opacity(0.45);
    let arrow_c = tokens.accent;

    let canvas_el = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();

            // Dashed lifelines
            for col in &cols_paint {
                let x = ox + col.center_x * zoom;
                let y0 = oy + lifeline_top * zoom;
                let y1 = oy + lifeline_bottom * zoom;
                paint_dashed_segment(point(px(x), px(y0)), point(px(x), px(y1)), 1.2, line_c, window);
            }

            // Messages
            for m in &msgs_paint {
                let c = pal[m.from_idx % pal.len()];
                let y = oy + m.y * zoom;
                let x0 = ox + m.from_x * zoom;
                let x1 = ox + m.to_x * zoom;
                if m.is_self {
                    let loop_x = x0 + 36.0 * zoom;
                    let y2 = y + 18.0 * zoom;
                    let pts = [
                        point(px(x0), px(y)),
                        point(px(loop_x), px(y)),
                        point(px(loop_x), px(y2)),
                        point(px(x0), px(y2)),
                    ];
                    let mut pb = PathBuilder::stroke(px(1.5));
                    pb.move_to(pts[0]);
                    for p in &pts[1..] {
                        pb.line_to(*p);
                    }
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, c);
                    }
                    paint_arrowhead(pts[2], pts[3], 6.5 * zoom, c, window);
                } else {
                    let p0 = point(px(x0), px(y));
                    let p1 = point(px(x1), px(y));
                    if m.dashed {
                        paint_dashed_segment(p0, p1, 1.5, arrow_c.opacity(0.85), window);
                        paint_arrowhead(p0, p1, 6.5 * zoom, arrow_c.opacity(0.85), window);
                    } else {
                        let mut pb = PathBuilder::stroke(px(1.6));
                        pb.move_to(p0);
                        pb.line_to(p1);
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, c);
                        }
                        paint_arrowhead(p0, p1, 6.5 * zoom, c, window);
                    }
                }
            }
        },
    )
    .absolute()
    .size_full();

    let box_bg = if is_dark {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.06)
    } else {
        Hsla::white().opacity(0.92)
    };

    div()
        .id(SharedString::from(format!("seq-scroll-{block_id}")))
        .w_full()
        .overflow_hidden()
        .child(
            div()
                .relative()
                .w(px(cw))
                .h(px(ch))
                .mx_auto()
                .child(canvas_el)
                // Participant headers
                .children(layout.columns.iter().map(|col| {
                    let c = pal[col.color_index % pal.len()];
                    div()
                        .absolute()
                        .left(px(col.x * zoom))
                        .top(px(layout.header_y * zoom))
                        .w(px(col.width * zoom))
                        .h(px(layout.header_h * zoom))
                        .px(px(6.0))
                        .rounded(px(7.0 * zoom))
                        .bg(mix_hsla(box_bg, c, 0.12))
                        .border_1()
                        .border_color(c.opacity(0.55))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px((11.0 * zoom).clamp(9.0, 13.5)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text)
                        .truncate()
                        .child(col.label.clone())
                }))
                // Message labels
                .children(layout.messages.iter().filter_map(|m| {
                    if m.label.is_empty() {
                        return None;
                    }
                    let mid_x = if m.is_self {
                        m.from_x + 42.0
                    } else {
                        (m.from_x + m.to_x) * 0.5 - 55.0
                    };
                    Some(
                        div()
                            .absolute()
                            .left(px(mid_x * zoom))
                            .top(px((m.y - 16.0) * zoom))
                            .max_w(px(150.0 * zoom))
                            .px(px(4.0))
                            .rounded(px(3.5))
                            .bg(box_bg.opacity(0.88))
                            .text_size(px((10.0 * zoom).clamp(8.5, 12.5)))
                            .text_color(tokens.text_muted)
                            .truncate()
                            .child(m.label.clone()),
                    )
                })),
        )
        .into_any_element()
}

fn paint_dashed_curve(pts: &[Point<Pixels>], width: f32, color: Hsla, window: &mut Window) {
    if pts.len() < 2 {
        return;
    }
    if pts.len() == 4 {
        let p0 = (f32::from(pts[0].x), f32::from(pts[0].y));
        let c1 = (f32::from(pts[1].x), f32::from(pts[1].y));
        let c2 = (f32::from(pts[2].x), f32::from(pts[2].y));
        let p3 = (f32::from(pts[3].x), f32::from(pts[3].y));
        let steps = 20usize;
        for i in (0..steps).step_by(2) {
            let t0 = i as f32 / steps as f32;
            let t1 = (i + 1).min(steps) as f32 / steps as f32;
            let a = cubic_pt(p0, c1, c2, p3, t0);
            let b = cubic_pt(p0, c1, c2, p3, t1);
            let mut pb = PathBuilder::stroke(px(width));
            pb.move_to(point(px(a.0), px(a.1)));
            pb.line_to(point(px(b.0), px(b.1)));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        }
    } else {
        for pair in pts.windows(2) {
            paint_dashed_segment(pair[0], pair[1], width, color, window);
        }
    }
}

fn cubic_pt(
    p0: (f32, f32),
    c1: (f32, f32),
    c2: (f32, f32),
    p3: (f32, f32),
    t: f32,
) -> (f32, f32) {
    let u = 1.0 - t;
    let x = u * u * u * p0.0
        + 3.0 * u * u * t * c1.0
        + 3.0 * u * t * t * c2.0
        + t * t * t * p3.0;
    let y = u * u * u * p0.1
        + 3.0 * u * u * t * c1.1
        + 3.0 * u * t * t * c2.1
        + t * t * t * p3.1;
    (x, y)
}

fn paint_dashed_segment(
    a: Point<Pixels>,
    b: Point<Pixels>,
    width: f32,
    color: Hsla,
    window: &mut Window,
) {
    let (ax, ay): (f32, f32) = (a.x.into(), a.y.into());
    let (bx, by): (f32, f32) = (b.x.into(), b.y.into());
    let dx = bx - ax;
    let dy = by - ay;
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 2.0 {
        return;
    }
    let dash = 5.0_f32;
    let gap = 4.0_f32;
    let step = dash + gap;
    let mut d = 0.0_f32;
    while d < dist {
        let d_end = (d + dash).min(dist);
        let t0 = d / dist;
        let t1 = d_end / dist;
        let mut pb = PathBuilder::stroke(px(width));
        pb.move_to(point(px(ax + dx * t0), px(ay + dy * t0)));
        pb.line_to(point(px(ax + dx * t1), px(ay + dy * t1)));
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
        d += step;
    }
}

fn paint_arrowhead(
    from: Point<Pixels>,
    tip: Point<Pixels>,
    size_px: f32,
    color: Hsla,
    window: &mut Window,
) {
    let (fx, fy): (f32, f32) = (from.x.into(), from.y.into());
    let (tx, ty): (f32, f32) = (tip.x.into(), tip.y.into());
    let dx = tx - fx;
    let dy = ty - fy;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 0.5 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let px_v = -uy;
    let py_v = ux;
    let base_x = tx - ux * size_px;
    let base_y = ty - uy * size_px;
    let half_w = size_px * 0.45;

    let mut pb = PathBuilder::fill();
    pb.move_to(point(px(tx), px(ty)));
    pb.line_to(point(px(base_x + px_v * half_w), px(base_y + py_v * half_w)));
    pb.line_to(point(px(base_x - px_v * half_w), px(base_y - py_v * half_w)));
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

// ── Collapsible Syntax-Highlighted Script / Code Card ─────────────────────────

pub struct ToolOutputOverlay {
    pub status: AgentToolStatus,
    pub output: String,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
}

/// Returns a clean `max_lines` preview snippet from the start or tail of `text`,
/// truncating ultra-long single lines so collapsed cards stay compact and fast to lay out.
fn slice_preview_lines(text: &str, max_lines: usize, from_tail: bool) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    let slice: &[&str] = if lines.len() <= max_lines {
        &lines
    } else if from_tail {
        &lines[lines.len() - max_lines..]
    } else {
        &lines[..max_lines]
    };
    slice
        .iter()
        .map(|l| {
            if l.chars().count() > 140 {
                let head: String = l.chars().take(139).collect();
                format!("{head}…")
            } else {
                (*l).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn render_tool_script_card(
    view: &AgentPaneView,
    tc: &AgentToolCall,
    code: &str,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let lang = tc
        .language
        .as_deref()
        .map(normalize_code_language)
        .unwrap_or_else(|| {
            match tc.name.to_ascii_lowercase().as_str() {
                "python" | "python3" | "eval" => "python".to_string(),
                _ => "bash".to_string(),
            }
        });
    let display_language = display_language_name(&lang);
    let title = tc
        .intent
        .clone()
        .or_else(|| {
            let t = tc.title.trim();
            (!t.is_empty() && !t.eq_ignore_ascii_case(&tc.name)).then(|| t.to_string())
        });
    let line_count = if code.is_empty() {
        0
    } else {
        code.lines().count()
    };
    let runner = ScriptRunner::from_lang(&lang);
    let spec = CodeBlockSpec {
        language: lang,
        display_language,
        title,
        code: code.to_string(),
        line_count,
        runner,
        reusable_script: line_count >= 3 || runner == Some(ScriptRunner::Python),
        is_streaming: false,
    };

    let combined_out = if !tc.terminal_output.is_empty() {
        strip_ansi(&tc.terminal_output)
    } else {
        strip_ansi(&tc.output_text)
    };
    let overlay = ToolOutputOverlay {
        status: tc.status,
        output: combined_out,
        exit_code: tc.exit_code,
        duration_ms: tc.duration_ms,
    };
    let block_id = format!("tool-script-{}", tc.call_id);
    let (tool_visual_style, show_timings) = {
        let settings = &cx.global::<AppThemeState>().settings;
        (
            settings.agent_tool_visual_style,
            settings.agent_show_tool_timings,
        )
    };
    if tool_visual_style == AgentToolVisualStyle::RichInline && !spec.reusable_script {
        return render_inline_bash_block(
            view,
            tc,
            &block_id,
            &spec,
            &overlay,
            show_timings,
            tokens,
            cx,
        );
    }
    render_code_script_card(view, &block_id, &spec, Some(&overlay), tokens, cx)
}

fn render_inline_bash_block(
    view: &AgentPaneView,
    tc: &AgentToolCall,
    block_id: &str,
    spec: &CodeBlockSpec,
    overlay: &ToolOutputOverlay,
    show_timings: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let (card_bg, header_bg, border_c) = card_surface_colors(tokens, cx);
    let pal = tokens.chart_palette();
    let rich = view.rich_ui_ref();
    let local_run = rich.code_runs.get(block_id);

    let (run_status, out_text, out_exit, out_ms, is_local_run) = if let Some(run) = local_run {
        (
            run.current_status(),
            strip_ansi(&run.current_output()),
            run.current_exit_code(),
            Some(run.elapsed_ms()),
            true,
        )
    } else {
        let st = match overlay.status {
            AgentToolStatus::Running => ScriptRunStatus::Running,
            AgentToolStatus::Completed => ScriptRunStatus::Completed,
            AgentToolStatus::Failed => ScriptRunStatus::Failed,
        };
        (
            st,
            overlay.output.clone(),
            overlay.exit_code,
            overlay.duration_ms,
            false,
        )
    };

    let is_running = run_status == ScriptRunStatus::Running;
    let is_failed =
        run_status == ScriptRunStatus::Failed || out_exit.is_some_and(|code| code != 0);
    let stripe_color = if is_running {
        rgb_hex(0xE8B968)
    } else if is_failed {
        rgb_hex(0xF27983)
    } else if run_status == ScriptRunStatus::Cancelled {
        tokens.text_faint
    } else if tokens.is_dark {
        rgb_hex(0x4ADE80)
    } else {
        rgb_hex(0x22C55E)
    };

    let panel_bg = if tokens.is_dark {
        mix_hsla(tokens.term_bg, Hsla::black(), 0.24).opacity(0.92)
    } else {
        Hsla::black().opacity(0.032)
    };
    let panel_border = if tokens.is_dark {
        tokens.border_subtle.opacity(0.65)
    } else {
        tokens.border_strong.opacity(0.50)
    };
    let divider_color = if tokens.is_dark {
        Hsla::white().opacity(0.07)
    } else {
        Hsla::black().opacity(0.08)
    };

    let out_key = format!("{}-bash-out", tc.call_id);
    let show_output_panel = is_running || !out_text.trim().is_empty() || is_local_run;
    let out_lines = out_text.lines().count();
    let default_out_collapsed = !is_local_run && out_lines > 8;
    let out_collapsed = rich.is_output_collapsed(&out_key, default_out_collapsed);
    let show_all_out = out_lines <= 120 || rich.output_full.contains(&out_key);

    let copy_key = format!("bash-copy-{block_id}");
    let copied = view.is_copied_key(&copy_key);
    let out_copy_key = format!("bash-out-copy-{block_id}");
    let out_copied = view.is_copied_key(&out_copy_key);

    let bid_run = block_id.to_string();
    let bid_stop = block_id.to_string();
    let bid_clear = block_id.to_string();
    let code_for_run = spec.code.clone();
    let code_for_term = spec.code.clone();
    let code_for_copy = spec.code.clone();
    let out_for_copy = out_text.clone();
    let suggested_file = spec.suggested_filename();

    let header_intent = spec
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != spec.code.trim())
        .map(str::to_string);

    let badge_text = if is_running {
        "Running".to_string()
    } else if let Some(code) = out_exit {
        if code == 0 {
            "Bash".to_string()
        } else {
            format!("Exit {code}")
        }
    } else if run_status == ScriptRunStatus::Cancelled {
        "Stopped".to_string()
    } else if is_failed {
        "Failed".to_string()
    } else {
        "Bash".to_string()
    };
    let badge_col = if is_failed {
        rgb_hex(0xF27983)
    } else if is_running {
        rgb_hex(0xE8B968)
    } else {
        tokens.text_faint
    };

    let auto_chart = (!is_running && !out_text.trim().is_empty())
        .then(|| extract_chart_from_output(&out_text))
        .flatten();

    div()
        .id(SharedString::from(format!("bash-inline-{}", tc.call_id)))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(5.0))
        // Clean top header row (no heavy card chrome)
        .child(
            div()
                .w_full()
                .px(px(2.0))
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
                        .gap(px(6.0))
                        .child(if is_running {
                            render_working_ring(view.anim_phase_val(), 11.5, tokens)
                        } else {
                            Icon::new(IconName::SquareTerminal)
                                .size(px(12.0))
                                .text_color(stripe_color)
                                .flex_shrink_0()
                                .into_any_element()
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.6))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child("Bash"),
                        )
                        .when_some(header_intent, |d, intent| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.3))
                                    .text_color(tokens.text_muted)
                                    .child(intent),
                            )
                        }),
                )
                // Right subtle inline action triggers (Re-run / Stop, Terminal, Copy)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .when_some(spec.runner, |el, runner| {
                            if is_running && is_local_run {
                                el.child(
                                    tool_pill_button(
                                        format!("bash-stop-{block_id}"),
                                        IconName::Square,
                                        "Stop",
                                        true,
                                        pal[5],
                                        tokens,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rich_ui_mut().stop_script_run(&bid_stop);
                                        cx.notify();
                                    })),
                                )
                            } else {
                                el.child(
                                    tool_pill_button(
                                        format!("bash-run-{block_id}"),
                                        IconName::Play,
                                        "Re-run",
                                        false,
                                        pal[2],
                                        tokens,
                                    )
                                    .tooltip(move |w, cx| {
                                        Tooltip::new(format!(
                                            "{} inline and stream output underneath",
                                            runner.run_label()
                                        ))
                                        .build(w, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let cwd = this.cwd.clone();
                                        this.rich_ui_mut().start_script_run(
                                            bid_run.clone(),
                                            runner,
                                            code_for_run.clone(),
                                            cwd,
                                        );
                                        cx.notify();
                                    })),
                                )
                            }
                        })
                        .when_some(spec.runner, |el, runner| {
                            let sug = suggested_file.clone();
                            let bid_t = block_id.to_string();
                            el.child(
                                tool_pill_button(
                                    format!("bash-term-{block_id}"),
                                    IconName::SquareTerminal,
                                    "Terminal",
                                    false,
                                    pal[1],
                                    tokens,
                                )
                                .tooltip(|w, cx| {
                                    Tooltip::new("Run in TermEmu terminal").build(w, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if runner == ScriptRunner::Shell && !code_for_term.contains('\n')
                                    {
                                        cx.emit(AgentPaneEvent::RunInTerminal {
                                            command: code_for_term.trim().to_string(),
                                        });
                                    } else {
                                        let cwd = this.cwd.clone();
                                        if let Ok(saved) = this
                                            .rich_ui_mut()
                                            .save_script_to_workspace(
                                                &bid_t,
                                                &sug,
                                                &code_for_term,
                                                &cwd,
                                            )
                                        {
                                            let rel = saved
                                                .strip_prefix(&cwd)
                                                .unwrap_or(&saved)
                                                .to_string_lossy()
                                                .into_owned();
                                            cx.emit(AgentPaneEvent::RunInTerminal {
                                                command: runner.terminal_command_for_file(&rel),
                                            });
                                        }
                                    }
                                    cx.notify();
                                })),
                            )
                        })
                        .child(
                            tool_pill_button(
                                format!("bash-copy-{block_id}"),
                                if copied { IconName::Check } else { IconName::Copy },
                                if copied { "Copied" } else { "Copy" },
                                copied,
                                pal[2],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_feedback_pub(
                                    copy_key.clone(),
                                    code_for_copy.clone(),
                                    cx,
                                );
                            })),
                        ),
                ),
        )
        // Recessed dark panel with 2.5px status-colored left accent stripe
        .child(
            div()
                .w_full()
                .rounded(px(9.0))
                .overflow_hidden()
                .bg(panel_bg)
                .border_1()
                .border_color(panel_border)
                .flex()
                .flex_row()
                .child(div().w(px(2.5)).flex_shrink_0().bg(stripe_color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        // Top syntax-highlighted command + right-aligned mono badges
                        .child(
                            div()
                                .w_full()
                                .px(px(11.0))
                                .py(px(8.0))
                                .flex()
                                .items_start()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(seamless_code_text_view(
                                            view,
                                            format!("bash-cmd-tv-{}", tc.call_id),
                                            &spec.language,
                                            &spec.code,
                                            tokens,
                                            cx,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .pt(px(1.5))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .when(show_timings, |d| {
                                            d.when_some(out_ms, |r, ms| {
                                                r.child(
                                                    div()
                                                        .font_family(tokens.ui_mono.clone())
                                                        .text_size(px(10.0))
                                                        .text_color(tokens.text_faint)
                                                        .child(format_ms(ms)),
                                                )
                                            })
                                        })
                                        .child(
                                            div()
                                                .px(px(5.5))
                                                .py(px(1.5))
                                                .rounded(px(4.5))
                                                .bg(badge_col.opacity(if tokens.is_dark {
                                                    0.14
                                                } else {
                                                    0.11
                                                }))
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(9.8))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(badge_col)
                                                .child(badge_text),
                                        ),
                                ),
                        )
                        // Hairline divider + monospace stdout directly below
                        .when(show_output_panel, |col| {
                            let from_tail = is_running || is_failed;
                            let preview_text = if out_text.trim().is_empty() {
                                if is_running {
                                    "Waiting for output…".to_string()
                                } else {
                                    "(no output)".to_string()
                                }
                            } else if out_collapsed {
                                slice_preview_lines(&out_text, 8, from_tail)
                            } else if show_all_out {
                                out_text.clone()
                            } else {
                                slice_preview_lines(&out_text, 120, false)
                            };
                            let hidden_lines = out_lines.saturating_sub(8);
                            let can_toggle = out_lines > 8;
                            let key_toggle = out_key.clone();
                            let key_full = out_key.clone();
                            let footer_hover = if tokens.is_dark {
                                Hsla::white().opacity(0.035)
                            } else {
                                Hsla::black().opacity(0.03)
                            };
                            let has_output_text = !out_text.trim().is_empty();

                            col.child(
                                div()
                                    .w_full()
                                    .border_t_1()
                                    .border_color(divider_color)
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .w_full()
                                            .px(px(11.0))
                                            .py(px(7.5))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(11.0))
                                            .line_height(px(16.2))
                                            .text_color(if has_output_text {
                                                tokens.text_muted
                                            } else {
                                                tokens.text_faint
                                            })
                                            .child(
                                                SelectableText::new(
                                                    SharedString::from(format!(
                                                        "bash-out-txt-{}-{}",
                                                        tc.call_id,
                                                        if out_collapsed { "c" } else { "e" }
                                                    )),
                                                    preview_text,
                                                )
                                                .in_paint_order(),
                                            ),
                                    )
                                    .when(can_toggle || has_output_text || (is_local_run && !is_running), |d| {
                                        d.child(
                                            div()
                                                .w_full()
                                                .px(px(11.0))
                                                .py(px(4.5))
                                                .border_t_1()
                                                .border_color(divider_color.opacity(0.7))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(10.0))
                                                        .when(can_toggle, |l| {
                                                            l.child(
                                                                div()
                                                                    .id(SharedString::from(format!(
                                                                        "bash-out-toggle-{}",
                                                                        tc.call_id
                                                                    )))
                                                                    .cursor_pointer()
                                                                    .px(px(5.0))
                                                                    .py(px(1.5))
                                                                    .rounded(px(4.0))
                                                                    .hover(move |s| s.bg(footer_hover))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(4.0))
                                                                    .text_size(px(10.2))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(if out_collapsed {
                                                                        tokens.accent
                                                                    } else {
                                                                        tokens.text_faint
                                                                    })
                                                                    .on_mouse_down(
                                                                        MouseButton::Left,
                                                                        |_, _, cx| {
                                                                            cx.stop_propagation()
                                                                        },
                                                                    )
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.rich_ui_mut()
                                                                                .toggle_output_collapsed(
                                                                                    key_toggle.clone(),
                                                                                    default_out_collapsed,
                                                                                );
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                                    .child(if out_collapsed {
                                                                        format!(
                                                                            "{hidden_lines} more line{} · Show all",
                                                                            if hidden_lines == 1 {
                                                                                ""
                                                                            } else {
                                                                                "s"
                                                                            }
                                                                        )
                                                                    } else {
                                                                        "Collapse".to_string()
                                                                    })
                                                                    .child(
                                                                        Icon::new(if out_collapsed {
                                                                            IconName::ChevronDown
                                                                        } else {
                                                                            IconName::ChevronUp
                                                                        })
                                                                        .size(px(10.5)),
                                                                    ),
                                                            )
                                                        })
                                                        .when(!out_collapsed && !show_all_out, |l| {
                                                            l.child(
                                                                div()
                                                                    .id(SharedString::from(format!(
                                                                        "bash-out-full-{}",
                                                                        tc.call_id
                                                                    )))
                                                                    .cursor_pointer()
                                                                    .text_size(px(10.2))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(tokens.accent)
                                                                    .on_mouse_down(
                                                                        MouseButton::Left,
                                                                        |_, _, cx| {
                                                                            cx.stop_propagation()
                                                                        },
                                                                    )
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.rich_ui_mut()
                                                                                .output_full
                                                                                .insert(
                                                                                    key_full.clone(),
                                                                                );
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                                    .child(format!(
                                                                        "Showing 120 of {out_lines} · Show all"
                                                                    )),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(2.5))
                                                        .when(has_output_text, |r| {
                                                            r.child(
                                                                tool_pill_button(
                                                                    format!(
                                                                        "bash-out-copy-{}",
                                                                        tc.call_id
                                                                    ),
                                                                    if out_copied {
                                                                        IconName::Check
                                                                    } else {
                                                                        IconName::Copy
                                                                    },
                                                                    if out_copied {
                                                                        "Copied"
                                                                    } else {
                                                                        "Copy output"
                                                                    },
                                                                    out_copied,
                                                                    pal[2],
                                                                    tokens,
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.copy_text_with_feedback_pub(
                                                                            out_copy_key.clone(),
                                                                            out_for_copy.clone(),
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                        })
                                                        .when(is_local_run && !is_running, |r| {
                                                            r.child(
                                                                tool_pill_button(
                                                                    format!(
                                                                        "bash-out-clear-{}",
                                                                        tc.call_id
                                                                    ),
                                                                    IconName::X,
                                                                    "",
                                                                    false,
                                                                    tokens.text_muted,
                                                                    tokens,
                                                                )
                                                                .tooltip(|w, cx| {
                                                                    Tooltip::new("Clear output")
                                                                        .build(w, cx)
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.rich_ui_mut()
                                                                            .clear_script_run(
                                                                                &bid_clear,
                                                                            );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                        }),
                                                ),
                                        )
                                    })
                                    .when_some(auto_chart, |d, chart_spec| {
                                        let chart_id = format!("{block_id}-out-chart");
                                        let raw_pretty = serde_json::to_string_pretty(
                                            &serde_json::json!({
                                                "type": chart_spec.kind.short_label(),
                                                "title": chart_spec.title,
                                                "labels": chart_spec.labels,
                                            }),
                                        )
                                        .unwrap_or_default();
                                        d.child(
                                            div()
                                                .px(px(10.0))
                                                .pb(px(10.0))
                                                .child(render_ready_chart_card(
                                                    view,
                                                    &chart_id,
                                                    &chart_spec,
                                                    &raw_pretty,
                                                    card_bg,
                                                    header_bg,
                                                    border_c,
                                                    tokens,
                                                    cx,
                                                )),
                                        )
                                    }),
                            )
                        }),
                ),
        )
        .into_any_element()
}

pub fn render_code_script_card(
    view: &AgentPaneView,
    block_id: &str,
    spec: &CodeBlockSpec,
    tool_overlay: Option<&ToolOutputOverlay>,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let (card_bg, header_bg, border_c) = card_surface_colors(tokens, cx);
    let lang_c = language_accent(&spec.language, tokens);
    let pal = tokens.chart_palette();
    let rich = view.rich_ui_ref();

    // Default multi-line tool scripts and long markdown blocks to a compact 3-line visual preview
    // so chat stays scannable and never traps vertical scrolling.
    let default_collapsed = if tool_overlay.is_some() {
        spec.line_count > 4
    } else {
        spec.line_count > 16 && !spec.is_streaming
    };
    let code_collapsed = rich.is_code_collapsed(block_id, default_collapsed);
    let local_run = rich.code_runs.get(block_id);

    // Effective execution status & output (local inline re-run takes precedence over ACP tool output)
    let (run_status, out_text, out_exit, out_ms, is_local_run) = if let Some(run) = local_run {
        (
            Some(run.current_status()),
            strip_ansi(&run.current_output()),
            run.current_exit_code(),
            Some(run.elapsed_ms()),
            true,
        )
    } else if let Some(ov) = tool_overlay {
        let st = match ov.status {
            AgentToolStatus::Running => ScriptRunStatus::Running,
            AgentToolStatus::Completed => ScriptRunStatus::Completed,
            AgentToolStatus::Failed => ScriptRunStatus::Failed,
        };
        (
            Some(st),
            ov.output.clone(),
            ov.exit_code,
            ov.duration_ms,
            false,
        )
    } else {
        (None, String::new(), None, None, false)
    };

    let is_running = run_status == Some(ScriptRunStatus::Running);
    let show_output_panel = is_running || !out_text.trim().is_empty() || is_local_run;
    let out_line_count = out_text.lines().count();
    let default_out_collapsed = !is_local_run && out_line_count > 4;
    let out_collapsed = rich.is_output_collapsed(block_id, default_out_collapsed);

    let copy_key = format!("code-copy-{block_id}");
    let copied = view.is_copied_key(&copy_key);
    let out_copy_key = format!("code-out-copy-{block_id}");
    let out_copied = view.is_copied_key(&out_copy_key);
    let recently_saved = rich.is_recently_saved(block_id).cloned();

    let bid_toggle = block_id.to_string();
    let bid_run = block_id.to_string();
    let bid_stop = block_id.to_string();
    let bid_save = block_id.to_string();
    let bid_out_toggle = block_id.to_string();
    let bid_out_clear = block_id.to_string();

    let code_for_copy = spec.code.clone();
    let code_for_run = spec.code.clone();
    let code_for_save = spec.code.clone();
    let code_for_term = spec.code.clone();
    let suggested_file = spec.suggested_filename();
    let out_for_copy = out_text.clone();

    let effective_border = if run_status == Some(ScriptRunStatus::Failed) {
        pal[5].opacity(0.50)
    } else if is_running {
        pal[3].opacity(0.50)
    } else {
        border_c
    };

    let line_label = format!(
        "{} line{}",
        spec.line_count,
        if spec.line_count == 1 { "" } else { "s" }
    );
    let header_title = spec
        .title
        .clone()
        .unwrap_or_else(|| {
            if spec.reusable_script {
                format!("Reusable {} script", spec.display_language)
            } else {
                line_label.clone()
            }
        });

    // Bonus: if script stdout emitted a valid chart spec, render it interactively below output!
    let auto_chart = (!is_running && !out_text.trim().is_empty())
        .then(|| extract_chart_from_output(&out_text))
        .flatten();

    div()
        .id(SharedString::from(format!("code-card-{block_id}")))
        .w_full()
        .rounded(px(11.0))
        .bg(card_bg)
        .border_1()
        .border_color(effective_border)
        .overflow_hidden()
        .flex()
        .flex_col()
        // Top Toolbar ("At the top we should have a set of tools")
        .child(
            div()
                .w_full()
                .px(px(11.0))
                .py(px(6.5))
                .bg(header_bg)
                .when(!code_collapsed || show_output_panel, |d| {
                    d.border_b_1().border_color(border_c)
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                // Left: collapse chevron + language pill + script title + status
                .child(
                    div()
                        .id(SharedString::from(format!("code-hdr-toggle-{block_id}")))
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.rich_ui_mut()
                                .toggle_code_collapsed(bid_toggle.clone(), default_collapsed);
                            cx.notify();
                        }))
                        .child(
                            Icon::new(if code_collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(11.5))
                            .text_color(tokens.text_faint),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(lang_c.opacity(if tokens.is_dark { 0.18 } else { 0.14 }))
                                .flex()
                                .items_center()
                                .gap(px(4.5))
                                .text_size(px(10.2))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(lang_c)
                                .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(lang_c))
                                .child(spec.display_language.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.8))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(header_title),
                        )
                        .when(spec.title.is_some() || spec.reusable_script, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .child(line_label),
                            )
                        })
                        .when(is_running, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.5))
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(pal[3].opacity(0.16))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(pal[3])
                                    .child(render_working_ring(view.anim_phase_val(), 10.0, tokens))
                                    .child("Running…"),
                            )
                        }),
                )
                // Right: Top tool buttons (Run/Stop, Terminal, Save, Copy)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(2.5))
                        .when_some(spec.runner, |el, runner| {
                            if is_running && is_local_run {
                                el.child(
                                    tool_pill_button(
                                        format!("code-stop-{block_id}"),
                                        IconName::Square,
                                        "Stop",
                                        true,
                                        pal[5],
                                        tokens,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rich_ui_mut().stop_script_run(&bid_stop);
                                        cx.notify();
                                    })),
                                )
                            } else {
                                let run_label = if tool_overlay.is_some() || is_local_run {
                                    "Re-run"
                                } else {
                                    "Run"
                                };
                                el.child(
                                    tool_pill_button(
                                        format!("code-run-{block_id}"),
                                        IconName::Play,
                                        run_label,
                                        false,
                                        pal[2],
                                        tokens,
                                    )
                                    .tooltip(move |w, cx| {
                                        Tooltip::new(format!(
                                            "{} inline and stream output underneath",
                                            runner.run_label()
                                        ))
                                        .build(w, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let cwd = this.cwd.clone();
                                        this.rich_ui_mut().start_script_run(
                                            bid_run.clone(),
                                            runner,
                                            code_for_run.clone(),
                                            cwd,
                                        );
                                        cx.notify();
                                    })),
                                )
                            }
                        })
                        .when_some(spec.runner, |el, runner| {
                            let sug = suggested_file.clone();
                            let bid_t = block_id.to_string();
                            el.child(
                                tool_pill_button(
                                    format!("code-term-{block_id}"),
                                    IconName::SquareTerminal,
                                    "",
                                    false,
                                    pal[1],
                                    tokens,
                                )
                                .tooltip(|w, cx| {
                                    Tooltip::new("Run in TermEmu terminal").build(w, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if runner == ScriptRunner::Shell
                                        && !code_for_term.contains('\n')
                                    {
                                        cx.emit(AgentPaneEvent::RunInTerminal {
                                            command: code_for_term.trim().to_string(),
                                        });
                                    } else {
                                        let cwd = this.cwd.clone();
                                        if let Ok(saved) = this
                                            .rich_ui_mut()
                                            .save_script_to_workspace(
                                                &bid_t,
                                                &sug,
                                                &code_for_term,
                                                &cwd,
                                            )
                                        {
                                            let rel = saved
                                                .strip_prefix(&cwd)
                                                .unwrap_or(&saved)
                                                .to_string_lossy()
                                                .into_owned();
                                            cx.emit(AgentPaneEvent::RunInTerminal {
                                                command: runner.terminal_command_for_file(&rel),
                                            });
                                        }
                                    }
                                    cx.notify();
                                })),
                            )
                        })
                        .when(spec.reusable_script || spec.runner.is_some(), |el| {
                            let is_saved = recently_saved.is_some();
                            let saved_path_opt = recently_saved.clone();
                            el.child(
                                tool_pill_button(
                                    format!("code-save-{block_id}"),
                                    if is_saved {
                                        IconName::Check
                                    } else {
                                        IconName::Save
                                    },
                                    if is_saved { "Saved" } else { "Save" },
                                    is_saved,
                                    pal[0],
                                    tokens,
                                )
                                .tooltip(|w, cx| {
                                    Tooltip::new(
                                        "Save reusable script to .termemu/scripts and open in viewer",
                                    )
                                    .build(w, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(p) = &saved_path_opt {
                                        cx.emit(AgentPaneEvent::OpenFile { path: p.clone() });
                                        return;
                                    }
                                    let cwd = this.cwd.clone();
                                    if let Ok(path) = this
                                        .rich_ui_mut()
                                        .save_script_to_workspace(
                                            &bid_save,
                                            &suggested_file,
                                            &code_for_save,
                                            &cwd,
                                        )
                                    {
                                        cx.emit(AgentPaneEvent::OpenFile { path });
                                        cx.notify();
                                    }
                                })),
                            )
                        })
                        .child(
                            tool_pill_button(
                                format!("code-copy-{block_id}"),
                                if copied { IconName::Check } else { IconName::Copy },
                                if copied { "Copied" } else { "Copy" },
                                copied,
                                pal[2],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_feedback_pub(
                                    copy_key.clone(),
                                    code_for_copy.clone(),
                                    cx,
                                );
                            })),
                        ),
                ),
        )
        // Collapsible Code Box Body — visual 3-line preview when collapsed, scroll-trap-free inline expansion
        .when(code_collapsed, |el| {
            let preview_code = slice_preview_lines(&spec.code, 3, false);
            let hidden_lines = spec.line_count.saturating_sub(3);
            let bid_exp = block_id.to_string();
            let preview_hover = if tokens.is_dark {
                Hsla::white().opacity(0.03)
            } else {
                Hsla::black().opacity(0.025)
            };
            let fade_bar_bg = if tokens.is_dark {
                Hsla::white().opacity(0.025)
            } else {
                Hsla::black().opacity(0.02)
            };
            el.child(
                div()
                    .id(SharedString::from(format!("code-collapsed-bar-{block_id}")))
                    .cursor_pointer()
                    .w_full()
                    .overflow_hidden()
                    .when(show_output_panel, |d| {
                        d.border_b_1().border_color(border_c.opacity(0.75))
                    })
                    .hover(move |s| s.bg(preview_hover))
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.rich_ui_mut()
                            .code_collapsed
                            .insert(bid_exp.clone(), false);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w_full()
                            .px(px(12.0))
                            .pt(px(7.0))
                            .pb(px(5.0))
                            .opacity(0.84)
                            .child(seamless_code_text_view(
                                view,
                                format!("code-prev-tv-{block_id}"),
                                &spec.language,
                                &preview_code,
                                tokens,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .w_full()
                            .px(px(12.0))
                            .py(px(4.5))
                            .bg(fade_bar_bg)
                            .border_t_1()
                            .border_color(border_c.opacity(0.45))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .child(if hidden_lines > 0 {
                                        format!("+{hidden_lines} more line{}", if hidden_lines == 1 { "" } else { "s" })
                                    } else {
                                        "Preview".to_string()
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(10.2))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.accent)
                                    .child("Show code")
                                    .child(Icon::new(IconName::ChevronDown).size(px(10.5))),
                            ),
                    ),
            )
        })
        .when(!code_collapsed, |el| {
            let full_code_key = format!("code:{block_id}");
            let show_all_code = spec.line_count <= 120 || rich.output_full.contains(&full_code_key);
            let display_code = if show_all_code {
                spec.code.clone()
            } else {
                slice_preview_lines(&spec.code, 120, false)
            };
            let bid_col = block_id.to_string();
            let bid_all_code = full_code_key.clone();
            let can_collapse_code = spec.line_count > 4;
            let bar_bg = if tokens.is_dark {
                Hsla::white().opacity(0.025)
            } else {
                Hsla::black().opacity(0.02)
            };
            el.child(
                div()
                    .id(SharedString::from(format!("code-body-{block_id}")))
                    .w_full()
                    .overflow_hidden()
                    .when(show_output_panel, |d| {
                        d.border_b_1().border_color(border_c.opacity(0.75))
                    })
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .px(px(13.0))
                            .py(px(10.0))
                            .child(seamless_code_text_view(
                                view,
                                format!("code-tv-{block_id}"),
                                &spec.language,
                                &display_code,
                                tokens,
                                cx,
                            )),
                    )
                    .when(!show_all_code || can_collapse_code, |d| {
                        d.child(
                            div()
                                .w_full()
                                .px(px(12.0))
                                .py(px(4.5))
                                .bg(bar_bg)
                                .border_t_1()
                                .border_color(border_c.opacity(0.45))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(if !show_all_code {
                                    div()
                                        .id(SharedString::from(format!("code-more-{block_id}")))
                                        .cursor_pointer()
                                        .text_size(px(10.2))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.accent)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.rich_ui_mut().output_full.insert(bid_all_code.clone());
                                            cx.notify();
                                        }))
                                        .child(format!("Showing 120 of {} lines · Show all", spec.line_count))
                                        .into_any_element()
                                } else {
                                    div().into_any_element()
                                })
                                .when(can_collapse_code, |r| {
                                    r.child(
                                        div()
                                            .id(SharedString::from(format!("code-collapse-{block_id}")))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .text_size(px(10.2))
                                            .text_color(tokens.text_faint)
                                            .hover(|s| s.text_color(tokens.text))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.rich_ui_mut()
                                                    .code_collapsed
                                                    .insert(bid_col.clone(), true);
                                                cx.notify();
                                            }))
                                            .child("Collapse")
                                            .child(Icon::new(IconName::ChevronUp).size(px(10.5))),
                                    )
                                }),
                        )
                    }),
            )
        })
        // Live Running / Completed Output Box Directly Underneath!
        .when(show_output_panel, |el| {
            let status_color = match run_status {
                Some(ScriptRunStatus::Running) => pal[3],
                Some(ScriptRunStatus::Completed) => pal[2],
                Some(ScriptRunStatus::Failed) => pal[5],
                Some(ScriptRunStatus::Cancelled) => tokens.text_muted,
                None => tokens.text_muted,
            };
            let status_text = match run_status {
                Some(ScriptRunStatus::Running) => "Running…".to_string(),
                Some(ScriptRunStatus::Completed) => {
                    if let Some(code) = out_exit {
                        format!("Exit {code}")
                    } else {
                        "Output".to_string()
                    }
                }
                Some(ScriptRunStatus::Failed) => {
                    if let Some(code) = out_exit {
                        format!("Failed (exit {code})")
                    } else {
                        "Failed".to_string()
                    }
                }
                Some(ScriptRunStatus::Cancelled) => "Stopped".to_string(),
                None => "Output".to_string(),
            };
            let out_lines = out_text.lines().count();
            let out_bg = if tokens.is_dark {
                Hsla::black().opacity(0.24)
            } else {
                Hsla::black().opacity(0.03)
            };

            el.child(
                div()
                    .w_full()
                    .bg(out_bg)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(11.0))
                            .py(px(5.0))
                            .when(!out_collapsed, |d| {
                                d.border_b_1().border_color(border_c.opacity(0.55))
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "code-out-toggle-{block_id}"
                                    )))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rich_ui_mut().toggle_output_collapsed(
                                            bid_out_toggle.clone(),
                                            default_out_collapsed,
                                        );
                                        cx.notify();
                                    }))
                                    .child(
                                        Icon::new(if out_collapsed {
                                            IconName::ChevronRight
                                        } else {
                                            IconName::ChevronDown
                                        })
                                        .size(px(10.5))
                                        .text_color(tokens.text_faint),
                                    )
                                    .child(if is_running {
                                        render_working_ring(view.anim_phase_val(), 10.5, tokens)
                                    } else {
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(status_color)
                                            .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(status_color)
                                            .child(status_text),
                                    )
                                    .when_some(out_ms, |r, ms| {
                                        r.child(
                                            div()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(10.0))
                                                .text_color(tokens.text_faint)
                                                .child(format_ms(ms)),
                                        )
                                    })
                                    .when(out_lines > 0, |r| {
                                        r.child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(tokens.text_faint)
                                                .child(format!(
                                                    "· {out_lines} line{}",
                                                    if out_lines == 1 { "" } else { "s" }
                                                )),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.5))
                                    .when(!out_text.trim().is_empty(), |r| {
                                        r.child(
                                            tool_pill_button(
                                                format!("code-out-copy-{block_id}"),
                                                if out_copied {
                                                    IconName::Check
                                                } else {
                                                    IconName::Copy
                                                },
                                                if out_copied { "Copied" } else { "Copy" },
                                                out_copied,
                                                pal[2],
                                                tokens,
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_text_with_feedback_pub(
                                                    out_copy_key.clone(),
                                                    out_for_copy.clone(),
                                                    cx,
                                                );
                                            })),
                                        )
                                    })
                                    .when(is_local_run && !is_running, |r| {
                                        r.child(
                                            tool_pill_button(
                                                format!("code-out-clear-{block_id}"),
                                                IconName::X,
                                                "",
                                                false,
                                                tokens.text_muted,
                                                tokens,
                                            )
                                            .tooltip(|w, cx| {
                                                Tooltip::new("Clear output").build(w, cx)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.rich_ui_mut()
                                                    .clear_script_run(&bid_out_clear);
                                                cx.notify();
                                            })),
                                        )
                                    }),
                            ),
                    )
                    .when(out_collapsed && !out_text.trim().is_empty(), |d| {
                        let from_tail =
                            is_running || run_status == Some(ScriptRunStatus::Failed);
                        let preview_out = slice_preview_lines(&out_text, 4, from_tail);
                        let hidden_out = out_lines.saturating_sub(4);
                        let bid_out_exp = block_id.to_string();
                        let prev_hover = if tokens.is_dark {
                            Hsla::white().opacity(0.03)
                        } else {
                            Hsla::black().opacity(0.025)
                        };
                        let fade_bar_bg = if tokens.is_dark {
                            Hsla::white().opacity(0.025)
                        } else {
                            Hsla::black().opacity(0.02)
                        };
                        d.child(
                            div()
                                .id(SharedString::from(format!("code-out-preview-{block_id}")))
                                .cursor_pointer()
                                .w_full()
                                .overflow_hidden()
                                .border_t_1()
                                .border_color(border_c.opacity(0.45))
                                .hover(move |s| s.bg(prev_hover))
                                .flex()
                                .flex_col()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.rich_ui_mut()
                                        .output_collapsed
                                        .insert(bid_out_exp.clone(), false);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .px(px(12.0))
                                        .pt(px(6.5))
                                        .pb(px(5.0))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.8))
                                        .line_height(px(15.5))
                                        .text_color(tokens.text_muted.opacity(0.84))
                                        .child(preview_out),
                                )
                                .when(hidden_out > 0, |c| {
                                    c.child(
                                        div()
                                            .w_full()
                                            .px(px(12.0))
                                            .py(px(4.5))
                                            .bg(fade_bar_bg)
                                            .border_t_1()
                                            .border_color(border_c.opacity(0.4))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(10.0))
                                                    .text_color(tokens.text_faint)
                                                    .child(if from_tail {
                                                        format!("↑ {hidden_out} earlier line{}", if hidden_out == 1 { "" } else { "s" })
                                                    } else {
                                                        format!("+{hidden_out} more line{}", if hidden_out == 1 { "" } else { "s" })
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .text_size(px(10.2))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.accent)
                                                    .child(format!("Expand {out_lines} lines"))
                                                    .child(Icon::new(IconName::ChevronDown).size(px(10.5))),
                                            ),
                                    )
                                }),
                        )
                    })
                    .when(!out_collapsed, |d| {
                        let show_all_out =
                            out_lines <= 100 || rich.output_full.contains(block_id);
                        let body_text = if out_text.trim().is_empty() {
                            if is_running {
                                "Waiting for output…".to_string()
                            } else {
                                "(no output)".to_string()
                            }
                        } else if show_all_out {
                            out_text.clone()
                        } else {
                            slice_preview_lines(&out_text, 100, false)
                        };
                        let bid_out_all = block_id.to_string();
                        let bid_out_col = block_id.to_string();
                        let can_collapse_out = out_lines > 4;
                        let bar_bg = if tokens.is_dark {
                            Hsla::white().opacity(0.025)
                        } else {
                            Hsla::black().opacity(0.02)
                        };
                        d.child(
                            div()
                                .id(SharedString::from(format!("code-out-body-{block_id}")))
                                .w_full()
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .px(px(13.0))
                                        .py(px(8.0))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.1))
                                        .line_height(px(16.5))
                                        .text_color(if out_text.trim().is_empty() {
                                            tokens.text_faint
                                        } else {
                                            tokens.text_muted
                                        })
                                        .child(
                                            SelectableText::new(
                                                SharedString::from(format!("code-out-txt-{block_id}")),
                                                body_text,
                                            )
                                            .in_paint_order(),
                                        ),
                                )
                                .when(!show_all_out || can_collapse_out, |c| {
                                    c.child(
                                        div()
                                            .w_full()
                                            .px(px(12.0))
                                            .py(px(4.5))
                                            .bg(bar_bg)
                                            .border_t_1()
                                            .border_color(border_c.opacity(0.4))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(if !show_all_out {
                                                div()
                                                    .id(SharedString::from(format!("code-out-more-{block_id}")))
                                                    .cursor_pointer()
                                                    .text_size(px(10.2))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.accent)
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.rich_ui_mut()
                                                            .output_full
                                                            .insert(bid_out_all.clone());
                                                        cx.notify();
                                                    }))
                                                    .child(format!("Showing 100 of {out_lines} lines · Show all"))
                                                    .into_any_element()
                                            } else {
                                                div().into_any_element()
                                            })
                                            .when(can_collapse_out, |r| {
                                                r.child(
                                                    div()
                                                        .id(SharedString::from(format!("code-out-col-{block_id}")))
                                                        .cursor_pointer()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .text_size(px(10.2))
                                                        .text_color(tokens.text_faint)
                                                        .hover(|s| s.text_color(tokens.text))
                                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.rich_ui_mut()
                                                                .output_collapsed
                                                                .insert(bid_out_col.clone(), true);
                                                            cx.notify();
                                                        }))
                                                        .child("Collapse")
                                                        .child(Icon::new(IconName::ChevronUp).size(px(10.5))),
                                                )
                                            }),
                                    )
                                }),
                        )
                    })
                    .when_some(auto_chart, |d, chart_spec| {
                        let chart_id = format!("{block_id}-out-chart");
                        let raw_pretty = serde_json::to_string_pretty(&serde_json::json!({
                            "type": chart_spec.kind.short_label(),
                            "title": chart_spec.title,
                            "labels": chart_spec.labels,
                        }))
                        .unwrap_or_default();
                        d.child(
                            div()
                                .px(px(10.0))
                                .pb(px(10.0))
                                .child(render_ready_chart_card(
                                    view,
                                    &chart_id,
                                    &chart_spec,
                                    &raw_pretty,
                                    card_bg,
                                    header_bg,
                                    border_c,
                                    tokens,
                                    cx,
                                )),
                        )
                    }),
            )
        })
        .into_any_element()
}

// ── Rich Grep & Read Tool Cards ───────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
struct GrepMatchLine {
    line_number: usize,
    content: String,
    is_context: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GrepFileGroup {
    path: String,
    matches: Vec<GrepMatchLine>,
}

fn parse_grep_line_number_prefix(line: &str) -> Option<(usize, String, bool)> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let rest = trimmed
        .strip_prefix('*')
        .map(|r| r.trim_start_matches([' ', '\t']))
        .unwrap_or(trimmed);
    let digit_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 || digit_len > 9 {
        return None;
    }
    let delim = rest.as_bytes().get(digit_len).copied()?;
    if !matches!(delim, b'|' | b':' | b'-') {
        return None;
    }
    let line_number = rest[..digit_len].parse::<usize>().ok()?;
    let content = rest[digit_len + 1..].to_string();
    Some((line_number, content, delim == b'-'))
}

fn parse_grep_path_line_content(line: &str) -> Option<(String, GrepMatchLine)> {
    if line.is_empty()
        || line.starts_with([' ', '\t', '#', '*'])
        || line.starts_with("http://")
        || line.starts_with("https://")
    {
        return None;
    }
    let bytes = line.as_bytes();
    let mut i = 1usize;
    while i < bytes.len() {
        if bytes[i] == b':' {
            // Skip Windows drive colon like C:\foo
            if i == 1 && bytes[0].is_ascii_alphabetic() && bytes.get(2) == Some(&b'\\') {
                i += 1;
                continue;
            }
            let path = &line[..i];
            let after = &line[i + 1..];
            let digit_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
            if (1..=9).contains(&digit_len)
                && let Some(&delim) = after.as_bytes().get(digit_len)
                && matches!(delim, b':' | b'-')
                && !path.trim().is_empty()
                && !path.contains('\t')
                && (path.contains('/') || path.contains('.') || !path.contains(' '))
                && let Ok(line_number) = after[..digit_len].parse::<usize>()
            {
                let content = after[digit_len + 1..].to_string();
                return Some((
                    path.to_string(),
                    GrepMatchLine {
                        line_number,
                        content,
                        is_context: delim == b'-',
                    },
                ));
            }
        }
        i += 1;
    }
    None
}

fn looks_like_standalone_file_header(line: &str) -> bool {
    if line.is_empty() || line.starts_with([' ', '\t', '#', '*', '[']) {
        return false;
    }
    let t = line.trim();
    if t.is_empty() || t.len() > 240 || t.ends_with('.') || t.contains('\t') || t.contains(": ") {
        return false;
    }
    if t.starts_with("More than ") || t.starts_with("Found ") || t.starts_with("Total ") {
        return false;
    }
    if t.contains(' ') && (!t.contains('/') || t.contains(';') || t.contains('?')) {
        return false;
    }
    t.contains('/') || t.contains('.')
}

fn parse_grep_output_groups(output: &str) -> Vec<GrepFileGroup> {
    let mut groups: Vec<GrepFileGroup> = Vec::new();
    let mut group_index: HashMap<String, usize> = HashMap::new();
    let mut dir_stack: Vec<String> = Vec::new();
    let mut current_file: Option<String> = None;
    let mut in_omp_mode = false;

    let mut push_match = |path: &str, m: GrepMatchLine| {
        if let Some(&idx) = group_index.get(path) {
            groups[idx].matches.push(m);
        } else {
            let idx = groups.len();
            group_index.insert(path.to_string(), idx);
            groups.push(GrepFileGroup {
                path: path.to_string(),
                matches: vec![m],
            });
        }
    };

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "..." || trimmed == "--" {
            if !in_omp_mode && trimmed.is_empty() {
                current_file = None;
            }
            continue;
        }

        // OMP grouped ripgrep headings: `# dir/`, `## subdir/` or `## file.rs`, `### file.rs`
        let hash_count = line.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hash_count) && line.as_bytes().get(hash_count) == Some(&b' ') {
            let hdr = line[hash_count + 1..].trim();
            if !hdr.is_empty()
                && (hdr.ends_with('/')
                    || hdr.contains('/')
                    || hdr.contains('.')
                    || !hdr.contains(' '))
            {
                in_omp_mode = true;
                dir_stack.truncate(hash_count - 1);
                if hdr.ends_with('/') {
                    let clean_dir = hdr.trim_end_matches('/');
                    if !clean_dir.is_empty() {
                        dir_stack.push(clean_dir.to_string());
                    }
                    current_file = None;
                } else {
                    let full_path = if dir_stack.is_empty() || hdr.starts_with('/') {
                        hdr.to_string()
                    } else {
                        format!("{}/{}", dir_stack.join("/"), hdr.trim_start_matches('/'))
                    };
                    current_file = Some(full_path);
                }
                continue;
            }
        }

        if let Some(file_path) = &current_file
            && let Some((line_number, content, is_context)) = parse_grep_line_number_prefix(line)
        {
            push_match(
                file_path,
                GrepMatchLine {
                    line_number,
                    content,
                    is_context,
                },
            );
            continue;
        }

        if let Some((path, m)) = parse_grep_path_line_content(line) {
            current_file = None;
            push_match(&path, m);
            continue;
        }

        if !in_omp_mode && looks_like_standalone_file_header(line) {
            current_file = Some(trimmed.to_string());
        }
    }

    groups
}

fn extract_highlight_terms(query: &str) -> Vec<&str> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    fn clean_term(raw: &str) -> Option<&str> {
        let mut t = raw.trim();
        for prefix in ["(?i)", "(?m)", "^", "\\b"] {
            if let Some(rest) = t.strip_prefix(prefix) {
                t = rest;
            }
        }
        for suffix in ["$", "\\b"] {
            if let Some(rest) = t.strip_suffix(suffix) {
                t = rest;
            }
        }
        if t.len() < 2
            || t.chars()
                .any(|c| matches!(c, '[' | ']' | '(' | ')' | '*' | '+' | '?' | '{' | '}' | '\\'))
        {
            return None;
        }
        Some(t)
    }

    let mut terms: Vec<&str> = q.split('|').filter_map(clean_term).collect();
    if terms.is_empty()
        && let Some(single) = clean_term(q)
    {
        terms.push(single);
    }
    terms.sort_by_key(|t| std::cmp::Reverse(t.len()));
    terms.dedup();
    terms
}

/// Splits `line` into `(segment, is_match)` slices using UTF-8-safe case-insensitive matching.
fn split_highlight_matches<'a>(line: &'a str, query: &str) -> Vec<(&'a str, bool)> {
    let terms = extract_highlight_terms(query);
    if terms.is_empty() || line.is_empty() {
        return vec![(line, false)];
    }

    let bytes = line.as_bytes();
    let mut out: Vec<(&'a str, bool)> = Vec::new();
    let mut last_emit = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if !line.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let mut matched_len = 0usize;
        for &term in &terms {
            let tlen = term.len();
            if i + tlen <= bytes.len()
                && line.is_char_boundary(i + tlen)
                && bytes[i..i + tlen].eq_ignore_ascii_case(term.as_bytes())
            {
                matched_len = tlen;
                break;
            }
        }
        if matched_len > 0 {
            if i > last_emit {
                out.push((&line[last_emit..i], false));
            }
            out.push((&line[i..i + matched_len], true));
            i += matched_len;
            last_emit = i;
        } else {
            let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
        }
    }

    if last_emit < bytes.len() {
        out.push((&line[last_emit..], false));
    }
    if out.is_empty() {
        out.push((line, false));
    }
    out
}

fn clip_code_line_for_display(line: &str, max_chars: usize) -> String {
    let normalized = line.replace('\t', "    ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let head: String = normalized.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}…")
}

fn display_relative_path(cwd: &Path, raw: &str) -> String {
    let cleaned = clean_local_link_path(raw);
    if cleaned.is_empty() {
        return raw.trim().to_string();
    }
    let p = Path::new(&cleaned);
    if let Ok(rel) = p.strip_prefix(cwd) {
        let s = rel.to_string_lossy();
        if !s.is_empty() {
            return s.into_owned();
        }
    }
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = p.strip_prefix(&home)
    {
        return format!("~/{}", rel.to_string_lossy());
    }
    cleaned
        .strip_prefix("./")
        .unwrap_or(&cleaned)
        .to_string()
}

fn split_dir_and_filename(path: &str) -> (&str, &str) {
    if let Some((dir, file)) = path.rsplit_once('/') {
        (&path[..dir.len() + 1], file)
    } else {
        ("", path)
    }
}

fn parse_explicit_read_line(line: &str) -> Option<(usize, String, char)> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let digit_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 || digit_len > 8 {
        return None;
    }
    let rest = &trimmed[digit_len..];
    let mut chars = rest.chars();
    let delim = chars.next()?;
    if !matches!(delim, '|' | '→' | '\t' | ':') {
        return None;
    }
    let line_num = trimmed[..digit_len].parse::<usize>().ok()?;
    let after = chars.as_str();
    let content = if delim == ':' {
        after.strip_prefix(' ').unwrap_or(after).to_string()
    } else {
        after.to_string()
    };
    Some((line_num, content, delim))
}

fn parse_numbered_read_lines(output: &str) -> Vec<(Option<usize>, String)> {
    let raw_lines: Vec<&str> = output
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .collect();
    if raw_lines.is_empty() {
        return Vec::new();
    }

    let mut checked = 0usize;
    let mut strong_matches = 0usize;
    let mut colon_matches = 0usize;
    let mut first_delim: Option<char> = None;

    for &line in &raw_lines {
        if line.trim().is_empty() {
            continue;
        }
        if let Some((_, _, delim)) = parse_explicit_read_line(line) {
            if first_delim.is_none() {
                first_delim = Some(delim);
            }
            if delim == ':' {
                colon_matches += 1;
            } else {
                strong_matches += 1;
            }
        } else if first_delim.is_none() {
            first_delim = Some('\0');
        }
        checked += 1;
        if checked >= 8 {
            break;
        }
    }

    let use_explicit = (strong_matches > 0
        && (matches!(first_delim, Some('|' | '→' | '\t')) || strong_matches * 2 >= checked))
        || (colon_matches > 0 && first_delim == Some(':') && colon_matches * 2 >= checked);

    if use_explicit {
        raw_lines
            .into_iter()
            .map(|line| {
                if let Some((n, text, _)) = parse_explicit_read_line(line) {
                    (Some(n), text)
                } else {
                    (None, line.to_string())
                }
            })
            .collect()
    } else {
        raw_lines
            .into_iter()
            .enumerate()
            .map(|(i, line)| (Some(i + 1), line.to_string()))
            .collect()
    }
}

fn extract_json_string_field(val: &serde_json::Value, keys: &[&str]) -> Option<String> {
    for &k in keys {
        if let Some(s) = val.get(k).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_path_line_range_suffix(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let idx = trimmed.rfind(':')?;
    let suffix = &trimmed[idx + 1..];
    if !suffix.is_empty()
        && suffix
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | ','))
        && suffix.chars().any(|c| c.is_ascii_digit())
    {
        Some(format!("L{}", suffix.replace('-', "–")))
    } else {
        None
    }
}

pub fn render_rich_grep_card(
    view: &AgentPaneView,
    tc: &AgentToolCall,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let show_timings = cx.global::<AppThemeState>().settings.agent_show_tool_timings;
    let parsed_input = serde_json::from_str::<serde_json::Value>(&tc.input_json).ok();
    let pattern = parsed_input
        .as_ref()
        .and_then(|v| extract_json_string_field(v, &["pattern", "query", "regex", "search", "text"]))
        .or_else(|| {
            let t = tc.title.trim();
            (!t.is_empty() && !t.eq_ignore_ascii_case(&tc.name)).then(|| t.to_string())
        })
        .unwrap_or_default();
    let raw_scope = parsed_input
        .as_ref()
        .and_then(|v| extract_json_string_field(v, &["path", "dir", "directory", "glob", "include"]))
        .or_else(|| tc.file_path.clone());
    let rel_scope = raw_scope
        .as_deref()
        .map(|s| display_relative_path(&view.cwd, s))
        .filter(|s| !s.is_empty() && s != ".");

    let cleaned_output = strip_ansi(&tc.output_text);
    let groups = parse_grep_output_groups(&cleaned_output);
    let total_matches: usize = groups.iter().map(|g| g.matches.len()).sum();
    let file_count = groups.len();
    let is_running = tc.status == AgentToolStatus::Running;

    let grep_key = format!("{}-grep", tc.call_id);
    let collapsed = view.rich_ui_ref().is_output_collapsed(&grep_key, true);

    let recessed_bg = if tokens.is_dark {
        mix_hsla(tokens.term_bg, Hsla::black(), 0.22).opacity(0.90)
    } else {
        Hsla::black().opacity(0.03)
    };
    let card_border = if tokens.is_dark {
        tokens.border_subtle.opacity(0.75)
    } else {
        tokens.border_strong.opacity(0.55)
    };
    let file_hdr_bg = if tokens.is_dark {
        Hsla::white().opacity(0.032)
    } else {
        Hsla::black().opacity(0.028)
    };
    let file_hdr_hover = if tokens.is_dark {
        Hsla::white().opacity(0.068)
    } else {
        Hsla::black().opacity(0.06)
    };
    let match_tint = tokens.accent.opacity(if tokens.is_dark { 0.18 } else { 0.14 });
    let toggle_hover = if tokens.is_dark {
        Hsla::white().opacity(0.04)
    } else {
        Hsla::black().opacity(0.035)
    };

    let summary_text = if is_running {
        "Searching…".to_string()
    } else if file_count > 0 {
        format!(
            "{} match{} · {} file{}",
            total_matches,
            if total_matches == 1 { "" } else { "es" },
            file_count,
            if file_count == 1 { "" } else { "s" },
        )
    } else if let Some(mc) = tc.match_count {
        format!("{} match{}", mc, if mc == 1 { "" } else { "es" })
    } else if cleaned_output.trim().is_empty() {
        "No matches".to_string()
    } else {
        let lines = cleaned_output.lines().count();
        format!("{} line{}", lines, if lines == 1 { "" } else { "s" })
    };

    let mut root = div()
        .id(SharedString::from(format!("rich-grep-{}", tc.call_id)))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        // Quiet header row
        .child(
            div()
                .w_full()
                .px(px(2.0))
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
                        .gap(px(6.0))
                        .child(if is_running {
                            render_working_ring(view.anim_phase_val(), 11.5, tokens)
                        } else {
                            Icon::new(IconName::Search)
                                .size(px(12.0))
                                .text_color(if tc.status == AgentToolStatus::Failed {
                                    rgb_hex(0xF27983)
                                } else {
                                    tokens.accent
                                })
                                .flex_shrink_0()
                                .into_any_element()
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.6))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child("Grep"),
                        )
                        .when(!pattern.is_empty(), |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .px(px(5.5))
                                    .py(px(1.0))
                                    .rounded(px(4.5))
                                    .bg(tokens.accent.opacity(if tokens.is_dark { 0.13 } else { 0.10 }))
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.8))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.accent)
                                    .child(pattern.clone()),
                            )
                        })
                        .when_some(rel_scope, |d, scope| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_faint)
                                    .child(format!("in {scope}")),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.2))
                                .text_color(tokens.text_faint)
                                .child(summary_text),
                        )
                        .when(show_timings, |d| {
                            d.when_some(tc.duration_ms, |r, ms| {
                                r.child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint.opacity(0.85))
                                        .child(format!("· {}", format_ms(ms))),
                                )
                            })
                        }),
                ),
        );

    if !groups.is_empty() {
        let file_cap = if collapsed { 3 } else { groups.len().min(60) };
        let line_cap = if collapsed { 6 } else { 50 };
        let visible_lines: usize = groups
            .iter()
            .take(file_cap)
            .map(|g| g.matches.len().min(line_cap))
            .sum();
        let hidden_lines = total_matches.saturating_sub(visible_lines);
        let can_toggle =
            hidden_lines > 0 || (!collapsed && (groups.len() > 3 || groups.iter().any(|g| g.matches.len() > 6)));

        let mut cards_col = div().w_full().flex().flex_col().gap(px(5.0));

        for (file_idx, group) in groups.iter().take(file_cap).enumerate() {
            let rel_path = display_relative_path(&view.cwd, &group.path);
            let (dir_prefix, file_name) = split_dir_and_filename(&rel_path);
            let dir_owned = dir_prefix.to_string();
            let file_owned = file_name.to_string();
            let raw_group_path = group.path.clone();
            let match_count = group.matches.len();

            let file_card = div()
                .w_full()
                .rounded(px(8.0))
                .overflow_hidden()
                .bg(recessed_bg)
                .border_1()
                .border_color(card_border)
                .flex()
                .flex_col()
                // Clickable file header bar
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "grep-file-{}-{file_idx}",
                            tc.call_id
                        )))
                        .cursor_pointer()
                        .w_full()
                        .px(px(9.0))
                        .py(px(5.0))
                        .bg(file_hdr_bg)
                        .border_b_1()
                        .border_color(card_border.opacity(0.65))
                        .hover(move |s| s.bg(file_hdr_hover))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(resolved) =
                                resolve_workspace_path_smart(&this.cwd, &raw_group_path)
                            {
                                cx.emit(AgentPaneEvent::OpenFile { path: resolved });
                            }
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(5.5))
                                .child(
                                    Icon::new(IconName::FileCode)
                                        .size(px(11.5))
                                        .text_color(tokens.text_muted)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .flex()
                                        .items_center()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.8))
                                        .when(!dir_owned.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .text_color(tokens.text_faint)
                                                    .child(dir_owned),
                                            )
                                        })
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(tokens.text)
                                                .child(file_owned),
                                        ),
                                ),
                        )
                        // Compact circular match-count pill
                        .child(
                            div()
                                .flex_shrink_0()
                                .min_w(px(18.0))
                                .h(px(17.0))
                                .px(px(5.0))
                                .rounded_full()
                                .bg(tokens.accent.opacity(if tokens.is_dark { 0.17 } else { 0.13 }))
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(9.8))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.accent)
                                .child(match_count.to_string()),
                        ),
                )
                // Match lines
                .child(
                    div()
                        .w_full()
                        .py(px(3.5))
                        .flex()
                        .flex_col()
                        .children(group.matches.iter().take(line_cap).map(|m| {
                            let clipped = clip_code_line_for_display(&m.content, 160);
                            let spans = split_highlight_matches(&clipped, &pattern);
                            let code_fg = if m.is_context {
                                tokens.text_faint
                            } else {
                                tokens.text_muted
                            };
                            div()
                                .w_full()
                                .px(px(6.0))
                                .py(px(1.5))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.8))
                                .line_height(px(16.0))
                                .child(
                                    div()
                                        .w(px(42.0))
                                        .flex_shrink_0()
                                        .text_right()
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint.opacity(0.75))
                                        .child(m.line_number.to_string()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .flex()
                                        .items_center()
                                        .whitespace_nowrap()
                                        .children(spans.into_iter().map(|(seg, is_hit)| {
                                            if is_hit {
                                                div()
                                                    .flex_shrink_0()
                                                    .rounded(px(3.0))
                                                    .px(px(1.5))
                                                    .bg(match_tint)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(tokens.accent)
                                                    .child(seg.to_string())
                                                    .into_any_element()
                                            } else {
                                                div()
                                                    .flex_shrink_0()
                                                    .text_color(code_fg)
                                                    .child(seg.to_string())
                                                    .into_any_element()
                                            }
                                        })),
                                )
                        })),
                );

            cards_col = cards_col.child(file_card);
        }

        root = root.child(cards_col);

        if can_toggle {
            let toggle_key = grep_key.clone();
            root = root.child(
                div()
                    .id(SharedString::from(format!("grep-toggle-{}", tc.call_id)))
                    .cursor_pointer()
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .hover(move |s| s.bg(toggle_hover))
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if collapsed {
                        tokens.accent
                    } else {
                        tokens.text_faint
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.rich_ui_mut()
                            .toggle_output_collapsed(toggle_key.clone(), true);
                        cx.notify();
                    }))
                    .child(if collapsed {
                        format!(
                            "{hidden_lines} more line{} · Show all",
                            if hidden_lines == 1 { "" } else { "s" }
                        )
                    } else {
                        "Collapse".to_string()
                    })
                    .child(
                        Icon::new(if collapsed {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronUp
                        })
                        .size(px(10.5)),
                    ),
            );
        }
    } else if !cleaned_output.trim().is_empty() {
        let total_raw_lines = cleaned_output.lines().count();
        let preview_raw = if collapsed {
            slice_preview_lines(&cleaned_output, 6, false)
        } else {
            slice_preview_lines(&cleaned_output, 120, false)
        };
        let hidden_raw = total_raw_lines.saturating_sub(6);
        let can_toggle = total_raw_lines > 6;
        let toggle_key = grep_key.clone();

        root = root.child(
            div()
                .w_full()
                .rounded(px(8.0))
                .overflow_hidden()
                .bg(recessed_bg)
                .border_1()
                .border_color(card_border)
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.8))
                        .line_height(px(16.0))
                        .text_color(tokens.text_muted)
                        .child(
                            SelectableText::new(
                                SharedString::from(format!(
                                    "grep-raw-txt-{}-{}",
                                    tc.call_id,
                                    if collapsed { "c" } else { "e" }
                                )),
                                preview_raw,
                            )
                            .in_paint_order(),
                        ),
                )
                .when(can_toggle, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("grep-raw-toggle-{}", tc.call_id)))
                            .cursor_pointer()
                            .w_full()
                            .px(px(10.0))
                            .py(px(4.5))
                            .border_t_1()
                            .border_color(card_border.opacity(0.6))
                            .hover(move |s| s.bg(toggle_hover))
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .text_size(px(10.4))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if collapsed {
                                tokens.accent
                            } else {
                                tokens.text_faint
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rich_ui_mut()
                                    .toggle_output_collapsed(toggle_key.clone(), true);
                                cx.notify();
                            }))
                            .child(if collapsed {
                                format!(
                                    "{hidden_raw} more line{} · Show all",
                                    if hidden_raw == 1 { "" } else { "s" }
                                )
                            } else {
                                "Collapse".to_string()
                            })
                            .child(
                                Icon::new(if collapsed {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronUp
                                })
                                .size(px(10.5)),
                            ),
                    )
                }),
        );
    }

    root.into_any_element()
}

pub fn render_rich_read_card(
    view: &AgentPaneView,
    tc: &AgentToolCall,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let show_timings = cx.global::<AppThemeState>().settings.agent_show_tool_timings;
    let parsed_input = serde_json::from_str::<serde_json::Value>(&tc.input_json).ok();
    let raw_path = tc
        .file_path
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            parsed_input
                .as_ref()
                .and_then(|v| extract_json_string_field(v, &["path", "file_path", "file", "target"]))
        })
        .or_else(|| {
            let t = tc.title.trim();
            (!t.is_empty() && !t.eq_ignore_ascii_case(&tc.name)).then(|| t.to_string())
        })
        .unwrap_or_default();

    let range_from_input = extract_path_line_range_suffix(&raw_path);
    let rel_path = display_relative_path(&view.cwd, &raw_path);
    let (dir_prefix, file_name) = split_dir_and_filename(&rel_path);
    let dir_owned = dir_prefix.to_string();
    let file_owned = file_name.to_string();

    let cleaned_output = strip_ansi(&tc.output_text);
    let lines = parse_numbered_read_lines(&cleaned_output);
    let total_lines = lines.len();
    let is_running = tc.status == AgentToolStatus::Running;

    let numbered_range = {
        let first_num = lines.iter().find_map(|(n, _)| *n);
        let last_num = lines.iter().rev().find_map(|(n, _)| *n);
        match (first_num, last_num) {
            (Some(a), Some(b)) if b > a => Some(format!("L{a}–{b}")),
            (Some(a), Some(_)) => Some(format!("L{a}")),
            _ => None,
        }
    };
    let meta_label = if is_running {
        "Reading…".to_string()
    } else if total_lines > 0 {
        let lines_str = format!(
            "{total_lines} line{}",
            if total_lines == 1 { "" } else { "s" }
        );
        if let Some(rng) = range_from_input.or(numbered_range) {
            format!("{rng} · {lines_str}")
        } else {
            lines_str
        }
    } else {
        range_from_input.unwrap_or_default()
    };

    let read_key = format!("{}-read", tc.call_id);
    let collapsed = view.rich_ui_ref().is_output_collapsed(&read_key, true);

    let lower_name = file_owned.to_ascii_lowercase();
    let file_icon = if lower_name.ends_with(".md")
        || lower_name.ends_with(".mdx")
        || lower_name.ends_with(".txt")
        || lower_name.ends_with(".pdf")
    {
        IconName::FileText
    } else {
        IconName::FileCode
    };

    let recessed_bg = if tokens.is_dark {
        mix_hsla(tokens.term_bg, Hsla::black(), 0.22).opacity(0.88)
    } else {
        Hsla::black().opacity(0.03)
    };
    let accent_stripe = tokens.accent.opacity(if tokens.is_dark { 0.55 } else { 0.48 });
    let path_hover_bg = if tokens.is_dark {
        Hsla::white().opacity(0.06)
    } else {
        Hsla::black().opacity(0.05)
    };
    let toggle_hover = if tokens.is_dark {
        Hsla::white().opacity(0.04)
    } else {
        Hsla::black().opacity(0.035)
    };
    let divider_c = if tokens.is_dark {
        Hsla::white().opacity(0.06)
    } else {
        Hsla::black().opacity(0.07)
    };

    let raw_path_click = raw_path.clone();

    let mut root = div()
        .id(SharedString::from(format!("rich-read-{}", tc.call_id)))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(5.0))
        // Header row
        .child(
            div()
                .w_full()
                .px(px(2.0))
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
                        .gap(px(6.0))
                        .child(if is_running {
                            render_working_ring(view.anim_phase_val(), 11.5, tokens)
                        } else {
                            Icon::new(file_icon)
                                .size(px(12.0))
                                .text_color(if tc.status == AgentToolStatus::Failed {
                                    rgb_hex(0xF27983)
                                } else {
                                    tokens.accent
                                })
                                .flex_shrink_0()
                                .into_any_element()
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.6))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child("Read"),
                        )
                        .when(!rel_path.is_empty(), |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("read-open-{}", tc.call_id)))
                                    .cursor_pointer()
                                    .min_w_0()
                                    .truncate()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.5))
                                    .hover(move |s| s.bg(path_hover_bg))
                                    .flex()
                                    .items_center()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.0))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(resolved) =
                                            resolve_workspace_path_smart(&this.cwd, &raw_path_click)
                                        {
                                            cx.emit(AgentPaneEvent::OpenFile { path: resolved });
                                        }
                                    }))
                                    .when(!dir_owned.is_empty(), |p| {
                                        p.child(
                                            div()
                                                .text_color(tokens.text_faint)
                                                .child(dir_owned),
                                        )
                                    })
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text)
                                            .child(file_owned),
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(!meta_label.is_empty(), |d| {
                            d.child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.2))
                                    .text_color(tokens.text_faint)
                                    .child(meta_label),
                            )
                        })
                        .when(show_timings, |d| {
                            d.when_some(tc.duration_ms, |r, ms| {
                                r.child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint.opacity(0.85))
                                        .child(format!("· {}", format_ms(ms))),
                                )
                            })
                        }),
                ),
        );

    if total_lines > 0 {
        let show_all_read = total_lines <= 240 || view.rich_ui_ref().output_full.contains(&read_key);
        let preview_cap = if collapsed {
            6
        } else if show_all_read {
            total_lines
        } else {
            240
        };
        let hidden_lines = total_lines.saturating_sub(6);
        let can_toggle = total_lines > 6;
        let toggle_key = read_key.clone();
        let full_key = read_key.clone();

        root = root.child(
            div()
                .w_full()
                .rounded(px(8.0))
                .overflow_hidden()
                .bg(recessed_bg)
                .flex()
                .flex_row()
                // Subtle 2px left vertical accent stripe
                .child(div().w(px(2.0)).flex_shrink_0().bg(accent_stripe))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w_full()
                                .py(px(5.0))
                                .flex()
                                .flex_col()
                                .children(lines.iter().take(preview_cap).map(|(num, text)| {
                                    let clipped = clip_code_line_for_display(text, 160);
                                    div()
                                        .w_full()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.8))
                                        .line_height(px(15.8))
                                        .child(
                                            div()
                                                .w(px(36.0))
                                                .flex_shrink_0()
                                                .text_right()
                                                .text_size(px(10.0))
                                                .text_color(tokens.text_faint.opacity(0.75))
                                                .child(
                                                    num.map(|n| n.to_string()).unwrap_or_default(),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(if num.is_some() {
                                                    tokens.text_muted
                                                } else {
                                                    tokens.text_faint
                                                })
                                                .child(clipped),
                                        )
                                })),
                        )
                        .when(can_toggle, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("read-toggle-{}", tc.call_id)))
                                    .cursor_pointer()
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(4.5))
                                    .border_t_1()
                                    .border_color(divider_c)
                                    .hover(move |s| s.bg(toggle_hover))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.5))
                                    .text_size(px(10.4))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if collapsed {
                                        tokens.accent
                                    } else {
                                        tokens.text_faint
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rich_ui_mut()
                                            .toggle_output_collapsed(toggle_key.clone(), true);
                                        cx.notify();
                                    }))
                                    .child(if collapsed {
                                        format!(
                                            "{hidden_lines} more line{} · Show all",
                                            if hidden_lines == 1 { "" } else { "s" }
                                        )
                                    } else {
                                        "Collapse".to_string()
                                    })
                                    .child(
                                        Icon::new(if collapsed {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronUp
                                        })
                                        .size(px(10.5)),
                                    ),
                            )
                            .when(!collapsed && !show_all_read, |r| {
                                r.child(
                                    div()
                                        .id(SharedString::from(format!("read-full-{}", tc.call_id)))
                                        .cursor_pointer()
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(4.0))
                                        .border_t_1()
                                        .border_color(divider_c)
                                        .hover(move |s| s.bg(toggle_hover))
                                        .text_size(px(10.2))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.accent)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.rich_ui_mut()
                                                .output_full
                                                .insert(full_key.clone());
                                            cx.notify();
                                        }))
                                        .child(format!(
                                            "Showing 240 of {total_lines} lines · Load remaining"
                                        )),
                                )
                            })
                        }),
                ),
        );
    }

    root.into_any_element()
}

// ── Path Resolution Helper ────────────────────────────────────────────────────

fn percent_decode_local_target(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((h << 4) | l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn clean_local_link_path(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_matches(|c| matches!(c, '`' | '"' | '\'' | '(' | ')'));
    if let Some(rest) = s
        .strip_prefix("termemu-file://")
        .or_else(|| s.strip_prefix("termemu-dir://"))
        .or_else(|| s.strip_prefix("file://"))
    {
        s = rest;
    }
    if let Some((base, _)) = s.split_once("#L") {
        s = base;
    }
    let decoded = percent_decode_local_target(s);
    let mut trimmed = decoded.as_str();
    if let Some(idx) = trimmed.rfind(':') {
        let suffix = &trimmed[idx + 1..];
        if !suffix.is_empty()
            && suffix
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | ':' | ','))
        {
            trimmed = &trimmed[..idx];
        }
    }
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest).to_string_lossy().into_owned();
    }
    trimmed.to_string()
}

/// Resolves a clicked file or directory link against `cwd`:
/// 1. Exact absolute or `cwd`-relative path.
/// 2. 1-level child sub-repo match (`cwd/<subrepo>/<rel>`).
/// 3. Fast bounded BFS suffix match under `cwd` (depth ≤ 6, skipping build/vendor dirs) so
///    short mentions like `PatientQAPanel.tsx` or `routes/patients.ts` open the exact file.
fn resolve_workspace_path_smart(cwd: &Path, raw: &str) -> Option<PathBuf> {
    let cleaned = clean_local_link_path(raw);
    if cleaned.is_empty() {
        return None;
    }
    let target = PathBuf::from(&cleaned);
    if target.is_absolute() {
        return (target.is_file() || target.is_dir()).then_some(target);
    }
    let direct = cwd.join(&target);
    if direct.is_file() || direct.is_dir() {
        return Some(direct);
    }

    // Try 1-level subrepo roots first (e.g. multi-repo workspace `aira-workspace/<repo>/<rel>`).
    if let Ok(entries) = fs::read_dir(cwd) {
        for entry in entries.flatten().take(48) {
            let sub = entry.path();
            if sub.is_dir() {
                let cand = sub.join(&target);
                if cand.is_file() || cand.is_dir() {
                    return Some(cand);
                }
            }
        }
    }

    // Bounded BFS suffix match under `cwd` (runs only on user click, never during render).
    let want_dir = raw.trim().starts_with("termemu-dir://") || cleaned.ends_with('/');
    let rel_clean = Path::new(cleaned.trim_end_matches('/'));
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((cwd.to_path_buf(), 0));
    let mut visited = 0usize;
    const MAX_VISITED: usize = 6_000;
    const MAX_DEPTH: usize = 6;

    while let Some((dir, depth)) = queue.pop_front() {
        if depth > MAX_DEPTH || visited >= MAX_VISITED {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_VISITED {
                break;
            }
            let p = entry.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if matches!(
                name,
                ".git"
                    | "node_modules"
                    | "target"
                    | ".venv"
                    | "venv"
                    | "dist"
                    | "build"
                    | ".next"
                    | "__pycache__"
                    | ".cache"
            ) {
                continue;
            }
            let is_dir = p.is_dir();
            if p.ends_with(rel_clean) && (!want_dir || is_dir) {
                return Some(p);
            }
            if is_dir && depth < MAX_DEPTH {
                queue.push_back((p, depth + 1));
            }
        }
    }
    None
}

fn find_workspace_path_in_label(cwd: &Path, label: &str) -> Option<PathBuf> {
    for tok in label.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';')) {
        let clean = tok.trim_matches(|c| matches!(c, '`' | '"' | '\'' | ':'));
        if clean.is_empty() || (!clean.contains('.') && !clean.contains('/')) {
            continue;
        }
        let direct = cwd.join(clean);
        if direct.is_file() || direct.is_dir() {
            return Some(direct);
        }
        // Try crates/term_app/src/<tok> and crates/term_core/src/<tok>
        for sub in ["crates/term_app/src", "crates/term_core/src", "src"] {
            let cand = cwd.join(sub).join(clean);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn inline_python_runner_streams_stdout_and_reports_exit_code() {
        let dir = std::env::temp_dir().join(format!(
            "termemu-rich-run-test-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let mut ui = RichBlockUiState::default();
        ui.start_script_run(
            "blk-1".to_string(),
            ScriptRunner::Python,
            "print('hello-chart')\nprint(2 + 40)".to_string(),
            dir.clone(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while ui.has_running_scripts() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let run = ui.code_runs.get("blk-1").expect("run exists");
        assert_eq!(run.current_status(), ScriptRunStatus::Completed);
        assert_eq!(run.current_exit_code(), Some(0));
        let out = run.current_output();
        assert!(out.contains("hello-chart"), "unexpected stdout: {out:?}");
        assert!(out.contains("42"), "unexpected stdout: {out:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_reusable_script_with_collision_suffix_and_toggles_collapse() {
        let dir = std::env::temp_dir().join(format!(
            "termemu-rich-save-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let mut ui = RichBlockUiState::default();
        let p1 = ui
            .save_script_to_workspace("b1", "analyze.py", "print(1)", &dir)
            .expect("save first");
        assert_eq!(p1, dir.join(".termemu/scripts/analyze.py"));
        let p2 = ui
            .save_script_to_workspace("b2", "analyze.py", "print(2)", &dir)
            .expect("save second");
        assert_eq!(p2, dir.join(".termemu/scripts/analyze_2.py"));

        assert!(!ui.is_code_collapsed("b1", false));
        ui.toggle_code_collapsed("b1".to_string(), false);
        assert!(ui.is_code_collapsed("b1", false));
        assert!(!ui.is_code_collapsed("b2", false));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_destinations_and_resolves_nested_workspace_files() {
        assert_eq!(
            SmartLinkKind::classify("https://linear.app/issue/AIR-1590", "AIR-1590"),
            SmartLinkKind::Linear
        );
        assert_eq!(
            SmartLinkKind::classify(
                "https://github.com/get-aira/aira-backend/issues/2318",
                "get-aira/aira-backend#2318"
            ),
            SmartLinkKind::GitHub
        );
        assert_eq!(
            SmartLinkKind::classify("termemu-file://PatientQAPanel.tsx", "PatientQAPanel.tsx"),
            SmartLinkKind::File
        );
        assert_eq!(
            SmartLinkKind::classify("termemu-dir://aira-worktrees/", "aira-worktrees/"),
            SmartLinkKind::Directory
        );
        assert_eq!(
            SmartLinkKind::classify("https://www.figma.com/design/abc", "Design"),
            SmartLinkKind::Figma
        );
        assert_eq!(
            SmartLinkKind::classify("https://www.notion.so/page", "Spec"),
            SmartLinkKind::Notion
        );

        let root = std::env::temp_dir().join(format!(
            "termemu-smart-path-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let nested = root.join("subrepo/src/routes/patients.ts");
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        fs::write(&nested, "export const ok = true;").unwrap();

        let found_by_suffix =
            resolve_workspace_path_smart(&root, "termemu-file://routes/patients.ts#L12");
        assert_eq!(found_by_suffix.as_deref(), Some(nested.as_path()));
        let found_by_name = resolve_workspace_path_smart(&root, "termemu-file://patients.ts");
        assert_eq!(found_by_name.as_deref(), Some(nested.as_path()));
        let found_dir = resolve_workspace_path_smart(&root, "termemu-dir://subrepo/src/");
        assert_eq!(found_dir, Some(root.join("subrepo/src")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn slice_preview_lines_handles_head_tail_and_long_lines() {
        let sample = "line1\nline2\nline3\nline4\nline5\nline6";
        assert_eq!(slice_preview_lines(sample, 3, false), "line1\nline2\nline3");
        assert_eq!(slice_preview_lines(sample, 3, true), "line4\nline5\nline6");
        let wide = "a".repeat(200);
        let clipped = slice_preview_lines(&wide, 2, false);
        assert_eq!(clipped.chars().count(), 140);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn key_belongs_to_item_matches_delimiters_without_prefix_leak() {
        assert!(key_belongs_to_item("msg-1", "msg-1"));
        assert!(key_belongs_to_item("msg-1-seg-0", "msg-1"));
        assert!(key_belongs_to_item("msg-1:extra", "msg-1"));
        assert!(key_belongs_to_item("code:msg-1-seg-0", "msg-1"));
        assert!(!key_belongs_to_item("msg-10-seg-0", "msg-1"));
        assert!(!key_belongs_to_item("code:msg-10-seg-0", "msg-1"));
        assert!(!key_belongs_to_item("msg-2-seg-0", "msg-1"));

        assert!(key_belongs_to_item("tool-call_1", "call_1"));
        assert!(key_belongs_to_item("tool-script-call_1", "call_1"));
        assert!(key_belongs_to_item("io-in-call_1", "call_1"));
        assert!(key_belongs_to_item("io-out-call_1", "call_1"));
        assert!(key_belongs_to_item("code:tool-script-call_1", "call_1"));
        assert!(!key_belongs_to_item("tool-call_10", "call_1"));
        assert!(!key_belongs_to_item("msg-1-seg-0", ""));
    }

    #[test]
    fn item_ui_hash_is_deterministic_order_independent_and_isolated() {
        let mut ui_a = RichBlockUiState::default();
        let mut ui_b = RichBlockUiState::default();

        assert_eq!(ui_a.item_ui_hash("msg-1"), 0);
        assert_eq!(ui_a.item_ui_hash("msg-10"), 0);

        // Insert identical state in opposite orders to verify order-independence.
        ui_a.code_collapsed.insert("msg-1-seg-0".to_string(), true);
        ui_a.code_collapsed.insert("msg-1-seg-1".to_string(), false);
        ui_a.chart_hidden_series
            .insert("msg-1-seg-2".to_string(), [0usize, 2, 5].into_iter().collect());
        ui_a.diagram_zoom.insert("msg-1-seg-3".to_string(), 1.25);
        ui_a.diagram_direction_override
            .insert("msg-1-seg-3".to_string(), DiagramDirection::TopDown);
        ui_a.chart_view_override
            .insert("msg-1-seg-2".to_string(), ChartViewMode::Table);

        ui_b.chart_view_override
            .insert("msg-1-seg-2".to_string(), ChartViewMode::Table);
        ui_b.diagram_direction_override
            .insert("msg-1-seg-3".to_string(), DiagramDirection::TopDown);
        ui_b.diagram_zoom.insert("msg-1-seg-3".to_string(), 1.25);
        ui_b.chart_hidden_series
            .insert("msg-1-seg-2".to_string(), [5usize, 0, 2].into_iter().collect());
        ui_b.code_collapsed.insert("msg-1-seg-1".to_string(), false);
        ui_b.code_collapsed.insert("msg-1-seg-0".to_string(), true);

        let h_msg1_before = ui_a.item_ui_hash("msg-1");
        assert_ne!(h_msg1_before, 0);
        assert_eq!(h_msg1_before, ui_b.item_ui_hash("msg-1"));
        assert_eq!(ui_a.item_ui_hash("msg-10"), 0);
        assert_eq!(ui_a.item_ui_hash("call_1"), 0);

        // Toggling a sibling item must not affect msg-1's hash.
        ui_a.toggle_code_collapsed("msg-10-seg-0".to_string(), false);
        ui_a.toggle_output_collapsed("io-in-call_1".to_string(), true);
        assert_eq!(ui_a.item_ui_hash("msg-1"), h_msg1_before);
        let h_msg10 = ui_a.item_ui_hash("msg-10");
        let h_call1 = ui_a.item_ui_hash("call_1");
        assert_ne!(h_msg10, 0);
        assert_ne!(h_call1, 0);
        assert_eq!(ui_a.item_ui_hash("call_10"), 0);

        // Toggling a card inside msg-1 changes ONLY msg-1's hash.
        ui_a.toggle_code_collapsed("msg-1-seg-0".to_string(), true);
        assert_ne!(ui_a.item_ui_hash("msg-1"), h_msg1_before);
        assert_eq!(ui_a.item_ui_hash("msg-10"), h_msg10);
        assert_eq!(ui_a.item_ui_hash("call_1"), h_call1);
    }

    #[test]
    fn parse_grep_output_groups_handles_standard_omp_and_heading_formats() {
        // 1. Standard ripgrep path:line:text and path:line-context
        let std_out = "\
crates/term_app/src/agent_pane.rs:42:fn render_grep() {
crates/term_app/src/agent_pane.rs:43-    let x = 1;
crates/term_core/src/lib.rs:10:pub mod agent;";
        let std_groups = parse_grep_output_groups(std_out);
        assert_eq!(std_groups.len(), 2);
        assert_eq!(std_groups[0].path, "crates/term_app/src/agent_pane.rs");
        assert_eq!(std_groups[0].matches.len(), 2);
        assert_eq!(std_groups[0].matches[0].line_number, 42);
        assert_eq!(std_groups[0].matches[0].content, "fn render_grep() {");
        assert!(!std_groups[0].matches[0].is_context);
        assert_eq!(std_groups[0].matches[1].line_number, 43);
        assert!(std_groups[0].matches[1].is_context);
        assert_eq!(std_groups[1].path, "crates/term_core/src/lib.rs");
        assert_eq!(std_groups[1].matches[0].line_number, 10);

        // 2. OMP grouped ripgrep format (# dir/, ## file, ## subdir/, ### file, *line|text)
        let omp_out = "\
# crates/term_app/src/
## agent_pane.rs
*101|pub enum AgentPaneEvent {
...
 463|impl EventEmitter<AgentPaneEvent> for AgentPaneView {}
## automations/
### calendar_view.rs
*6|use crate::theme::AppThemeState;
More than 50 matches; grep keeps the first 50 in a file.";
        let omp_groups = parse_grep_output_groups(omp_out);
        assert_eq!(omp_groups.len(), 2);
        assert_eq!(omp_groups[0].path, "crates/term_app/src/agent_pane.rs");
        assert_eq!(omp_groups[0].matches.len(), 2);
        assert_eq!(omp_groups[0].matches[0].line_number, 101);
        assert_eq!(omp_groups[0].matches[0].content, "pub enum AgentPaneEvent {");
        assert_eq!(omp_groups[0].matches[1].line_number, 463);
        assert_eq!(
            omp_groups[1].path,
            "crates/term_app/src/automations/calendar_view.rs"
        );
        assert_eq!(omp_groups[1].matches[0].line_number, 6);

        // 3. Heading format (path\nline:content)
        let heading_out = "\
src/utils.rs
12:pub fn helper() {}
18:pub fn other() {}

src/main.rs
5:fn main() {}";
        let heading_groups = parse_grep_output_groups(heading_out);
        assert_eq!(heading_groups.len(), 2);
        assert_eq!(heading_groups[0].path, "src/utils.rs");
        assert_eq!(heading_groups[0].matches.len(), 2);
        assert_eq!(heading_groups[1].path, "src/main.rs");
        assert_eq!(heading_groups[1].matches[0].line_number, 5);
    }

    #[test]
    fn parse_numbered_read_lines_handles_pipes_tabs_colons_and_plain() {
        let pipe = "10|fn foo() {\n11|    bar()\n12|}\n[Showing lines 10-12 of 50]";
        let parsed_pipe = parse_numbered_read_lines(pipe);
        assert_eq!(parsed_pipe[0], (Some(10), "fn foo() {".to_string()));
        assert_eq!(parsed_pipe[1], (Some(11), "    bar()".to_string()));
        assert_eq!(parsed_pipe[2], (Some(12), "}".to_string()));
        assert_eq!(
            parsed_pipe[3],
            (None, "[Showing lines 10-12 of 50]".to_string())
        );

        let tabbed = "  1\talpha\n  2\tbeta";
        assert_eq!(
            parse_numbered_read_lines(tabbed),
            vec![
                (Some(1), "alpha".to_string()),
                (Some(2), "beta".to_string())
            ]
        );

        let colon = "42: let a = 1;\n43: let b = 2;";
        assert_eq!(
            parse_numbered_read_lines(colon),
            vec![
                (Some(42), "let a = 1;".to_string()),
                (Some(43), "let b = 2;".to_string())
            ]
        );

        let plain = "fn main() {\n    8080: true\n}";
        assert_eq!(
            parse_numbered_read_lines(plain),
            vec![
                (Some(1), "fn main() {".to_string()),
                (Some(2), "    8080: true".to_string()),
                (Some(3), "}".to_string())
            ]
        );
    }

    #[test]
    fn inject_visible_heading_hashes_transforms_atx_headings_and_skips_fences() {
        let md = "\
# Overview
Some prose with #hashtag untouched.
## Details
```markdown
## Inside Backtick Fence
### Still Inside
```
~~~bash
# Inside Tilde Fence
~~~
### After Fences";
        let transformed = inject_visible_heading_hashes(md);
        let expected = "\
# \\# Overview
Some prose with #hashtag untouched.
## \\#\\# Details
```markdown
## Inside Backtick Fence
### Still Inside
```
~~~bash
# Inside Tilde Fence
~~~
### \\#\\#\\# After Fences";
        assert_eq!(transformed, expected);
    }

    #[test]
    fn smart_link_classifies_git_commit_chips() {
        assert_eq!(
            SmartLinkKind::classify("termemu-commit://d0e852dfe", "d0e852dfe"),
            SmartLinkKind::Commit
        );
        assert!(SmartLinkKind::Commit.uses_mono());
    }

    #[test]
    fn split_highlight_matches_highlights_case_insensitively_and_safely() {
        let spans = split_highlight_matches("pub fn Render_Grep_Card()", "render_grep");
        assert_eq!(
            spans,
            vec![("pub fn ", false), ("Render_Grep", true), ("_Card()", false)]
        );
        // UTF-8 safety with multi-byte characters around match
        let utf8_spans = split_highlight_matches("émoji 🚀 fooBar baz", "foobar");
        assert_eq!(
            utf8_spans,
            vec![("émoji 🚀 ", false), ("fooBar", true), (" baz", false)]
        );
    }
}
