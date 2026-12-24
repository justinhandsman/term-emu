use crate::components::{PaneHeader, TextInput, TextInputEvent};
use crate::theme::{AppThemeState, bezel_theme, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{Theme as BezelTheme};
use bezel::ui::loaders::mini_gradient_spinner;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Controls as _, Layout as _, Status as _, status_dot,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, HighlightStyle, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, StyledText, Subscription, Task, Window, div, };
use crate::theme::px;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;
use term_core::code_search::{MatchSnippet, SnippetExtractor, search_project_files_checked};
use term_core::{PaneId, ProjectSearchMatch, SearchOptions};

const SEARCH_DEBOUNCE_MS: u64 = 150;
const SEARCH_PAGE_SIZE: usize = 200;
// Results are rendered as individual GPUI rows, not a virtual list.
const SEARCH_MAX_MATCHES: usize = 2_000;
const SNIPPET_MAX_CHARS: usize = 110;

fn next_search_limit(limit: usize, total: usize) -> Option<usize> {
    (limit < total).then(|| (limit + SEARCH_PAGE_SIZE).min(total))
}

#[derive(Debug, Clone)]
pub enum ProjectSearchEvent {
    Focused(PaneId),
    SaveExclusions(PathBuf, Option<String>),
    OpenFileAtLine { path: PathBuf, line: usize },
}

#[derive(Debug, Clone)]
struct GroupedMatchItem {
    abs_path: PathBuf,
    line_number: usize,
    snippet: MatchSnippet,
}

#[derive(Debug, Clone)]
struct FileMatchGroup {
    rel_path: String,
    file_name: String,
    parent_dir: String,
    extension: Option<String>,
    matches: Vec<GroupedMatchItem>,
}

struct ComputedSearchOutput {
    total_matches: usize,
    grouped_matches: Vec<FileMatchGroup>,
    truncated: bool,
    files_searched: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FlatMatchRef {
    group_idx: usize,
    match_idx: usize,
    scroll_child_idx: usize,
    abs_path: PathBuf,
    line_number: usize,
}

/// Ripgrep-powered Project-Wide Code Search pane (`⌘⇧F`) with 150ms debounced live search,
/// Bezel `toggle_group` controls (`Aa` / `.*` / `W`), include/exclude glob filters,
/// keyboard result navigation (`↑`/`↓`/`Enter`/`Esc`), flat Zed-style results, and hover dismiss.
pub struct ProjectSearchView {
    pub pane_id: PaneId,
    pub root_dir: PathBuf,
    query_input: Entity<TextInput>,
    glob_input: Entity<TextInput>,
    exclude_input: Entity<TextInput>,
    show_filters: bool,
    case_sensitive: bool,
    use_regex: bool,
    whole_word: bool,
    searching: bool,
    search_generation: u64,
    result_limit: usize,
    active_query: String,
    total_matches: usize,
    grouped_matches: Vec<FileMatchGroup>,
    collapsed_files: HashSet<String>,
    selected_flat_idx: Option<usize>,
    truncated: bool,
    files_searched: usize,
    search_error: Option<String>,
    results_scroll: ScrollHandle,
    pub focus_handle: FocusHandle,
    _search_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProjectSearchEvent> for ProjectSearchView {}

impl Focusable for ProjectSearchView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ProjectSearchView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let query_input = cx.new(|cx| {
            TextInput::new("Search project...", cx).with_font_size(px(12.0))
        });
        let glob_input = cx.new(|cx| {
            TextInput::new("Include globs…", cx).with_font_size(px(11.0))
        });
        let exclude_input = cx.new(|cx| {
            TextInput::new("Exclude globs…", cx).with_font_size(px(11.0))
        });

        let saved = cx.global::<AppThemeState>().settings.search_exclusions.get(&root_dir).cloned();
        let show_filters = saved.is_some();
        if let Some(value) = saved {
            exclude_input.update(cx, |input, cx| input.set_value(value, cx));
        }

        let mut subscriptions = vec![cx.observe_global::<AppThemeState>(|_, cx| cx.notify())];
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }

        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            cx.emit(ProjectSearchEvent::Focused(this.pane_id));
        });
        let q_sub =
            cx.subscribe_in(&query_input, window, |this, _, event, _, cx| match event {
                TextInputEvent::Changed => this.schedule_debounced_search(cx),
                TextInputEvent::MoveDown => {
                    this.step_selection(1, cx);
                }
                TextInputEvent::MoveUp => {
                    this.step_selection(-1, cx);
                }
                TextInputEvent::Submit => {
                    let current = this.query_input.read(cx).value().trim().to_string();
                    if !this.searching
                        && !current.is_empty()
                        && current == this.active_query
                        && this.open_selected_match(cx)
                    {
                        return;
                    }
                    this.run_search_now(cx);
                }
                TextInputEvent::Cancel => {
                    if this.selected_flat_idx.take().is_some() {
                        cx.notify();
                    } else {
                        this.query_input.update(cx, |input, cx| input.clear(cx));
                        this.clear_results(cx);
                    }
                }
                _ => {}
            });
        let g_sub =
            cx.subscribe_in(&glob_input, window, |this, _, event, _, cx| match event {
                TextInputEvent::Changed => this.schedule_debounced_search(cx),
                TextInputEvent::Submit => this.run_search_now(cx),
                TextInputEvent::Cancel => {
                    this.glob_input.update(cx, |input, cx| input.clear(cx));
                    this.schedule_debounced_search(cx);
                }
                _ => {}
            });
        let ex_sub =
            cx.subscribe_in(&exclude_input, window, |this, _, event, _, cx| match event {
                TextInputEvent::Changed => this.schedule_debounced_search(cx),
                TextInputEvent::Submit => this.run_search_now(cx),
                TextInputEvent::Cancel => {
                    this.exclude_input.update(cx, |input, cx| input.clear(cx));
                    this.schedule_debounced_search(cx);
                }
                _ => {}
            });

        subscriptions.push(focus_in_sub);
        subscriptions.push(q_sub);
        subscriptions.push(g_sub);
        subscriptions.push(ex_sub);

        Self {
            pane_id,
            root_dir,
            query_input,
            glob_input,
            exclude_input,
            show_filters,
            case_sensitive: false,
            use_regex: false,
            whole_word: false,
            searching: false,
            search_generation: 0,
            result_limit: SEARCH_PAGE_SIZE,
            active_query: String::new(),
            total_matches: 0,
            grouped_matches: Vec::new(),
            collapsed_files: HashSet::new(),
            selected_flat_idx: None,
            truncated: false,
            files_searched: 0,
            search_error: None,
            results_scroll: ScrollHandle::new(),
            focus_handle,
            _search_task: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn display_title(&self) -> SharedString {
        if self.total_matches == 0 {
            SharedString::from("search")
        } else if self.truncated {
            SharedString::from(format!("search ({}+)", self.total_matches))
        } else {
            SharedString::from(format!("search ({})", self.total_matches))
        }
    }

    pub fn focus_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_input
            .update(cx, |input, cx| input.focus(window, cx));
    }

    fn clear_results(&mut self, cx: &mut Context<Self>) {
        self.search_generation = self.search_generation.wrapping_add(1);
        self._search_task = None;
        self.searching = false;
        self.active_query.clear();
        self.result_limit = SEARCH_PAGE_SIZE;
        self.total_matches = 0;
        self.grouped_matches.clear();
        self.collapsed_files.clear();
        self.selected_flat_idx = None;
        self.truncated = false;
        self.files_searched = 0;
        self.search_error = None;
        cx.notify();
    }

    fn schedule_debounced_search(&mut self, cx: &mut Context<Self>) {
        self.dispatch_search(Some(Duration::from_millis(SEARCH_DEBOUNCE_MS)), cx);
    }

    fn run_search_now(&mut self, cx: &mut Context<Self>) {
        self.dispatch_search(None, cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if !self.searching
            && let Some(limit) = next_search_limit(self.result_limit, self.total_matches)
        {
            self.result_limit = limit;
            cx.notify();
        }
    }

    fn dispatch_search(&mut self, debounce: Option<Duration>, cx: &mut Context<Self>) {
        let query = self.query_input.read(cx).value().trim().to_string();
        if query.is_empty() {
            self.clear_results(cx);
            return;
        }

        let glob = self.glob_input.read(cx).value().trim().to_string();
        let glob_opt = (!glob.is_empty()).then_some(glob);
        let exclude_raw = self.exclude_input.read(cx).value().trim().to_string();
        let exclude_patterns = parse_exclude_globs(&exclude_raw);
        let root = self.root_dir.clone();

        let whole_word = self.whole_word;
        let opts = SearchOptions {
            case_sensitive: self.case_sensitive,
            use_regex: self.use_regex,
            whole_word,
            max_matches: SEARCH_MAX_MATCHES,
        };

        self.search_generation = self.search_generation.wrapping_add(1);
        let gen_id = self.search_generation;
        self.searching = true;
        cx.notify();

        self._search_task = Some(cx.spawn(async move |this, cx| {
            if let Some(delay) = debounce {
                cx.background_executor().timer(delay).await;
                let still_current = this
                    .update(cx, |view, _| view.search_generation == gen_id)
                    .unwrap_or(false);
                if !still_current {
                    return;
                }
            }

            let query_for_bg = query.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let report = search_project_files_checked(
                        &root,
                        &query_for_bg,
                        glob_opt.as_deref(),
                        opts,
                    )?;
                    let extractor =
                        SnippetExtractor::new(&query_for_bg, opts.case_sensitive, opts.use_regex);
                    let (grouped_matches, total_matches, extra_truncated) =
                        process_search_matches(
                            report.matches,
                            &query_for_bg,
                            whole_word,
                            &exclude_patterns,
                            &extractor,
                            SEARCH_MAX_MATCHES,
                        );
                    Ok::<ComputedSearchOutput, String>(ComputedSearchOutput {
                        total_matches,
                        grouped_matches,
                        truncated: report.truncated || extra_truncated,
                        files_searched: report.files_searched,
                    })
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.search_generation != gen_id {
                    return;
                }
                view.searching = false;
                view.active_query = query;
                view.result_limit = SEARCH_PAGE_SIZE;
                view.selected_flat_idx = None;
                view.results_scroll.set_offset(Default::default());

                match result {
                    Ok(output) => {
                        view.search_error = None;
                        view.truncated = output.truncated;
                        view.files_searched = output.files_searched;
                        view.total_matches = output.total_matches;
                        view.grouped_matches = output.grouped_matches;
                        let valid_paths: HashSet<&str> = view
                            .grouped_matches
                            .iter()
                            .map(|g| g.rel_path.as_str())
                            .collect();
                        view.collapsed_files
                            .retain(|p| valid_paths.contains(p.as_str()));
                    }
                    Err(err_msg) => {
                        view.search_error = Some(err_msg);
                        view.total_matches = 0;
                        view.grouped_matches.clear();
                        view.collapsed_files.clear();
                        view.truncated = false;
                        view.files_searched = 0;
                    }
                }
                cx.notify();
            });
        }));
    }

    fn visible_flat_matches(&self) -> Vec<FlatMatchRef> {
        collect_visible_flat_matches(
            &self.grouped_matches,
            &self.collapsed_files,
            self.result_limit,
        )
    }

    fn sync_selection_bounds(&mut self) {
        let visible_count = self.visible_flat_matches().len();
        self.selected_flat_idx = clamp_selection(self.selected_flat_idx, visible_count);
    }

    fn step_selection(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let flat = self.visible_flat_matches();
        let next = step_flat_selection(self.selected_flat_idx, flat.len(), delta);
        self.selected_flat_idx = next;
        if let Some(idx) = next
            && let Some(item) = flat.get(idx)
        {
            self.results_scroll.scroll_to_item(item.scroll_child_idx);
            cx.notify();
            return true;
        }
        cx.notify();
        false
    }

    fn open_selected_match(&self, cx: &mut Context<Self>) -> bool {
        let Some(idx) = self.selected_flat_idx else {
            return false;
        };
        let flat = self.visible_flat_matches();
        let Some(item) = flat.get(idx) else {
            return false;
        };
        cx.emit(ProjectSearchEvent::OpenFileAtLine {
            path: item.abs_path.clone(),
            line: item.line_number,
        });
        true
    }

    fn dismiss_file_group(&mut self, group_idx: usize, cx: &mut Context<Self>) {
        if let Some(removed) = dismiss_group_at(&mut self.grouped_matches, group_idx) {
            self.collapsed_files.remove(&removed.rel_path);
            self.total_matches = self.total_matches.saturating_sub(removed.matches.len());
            self.sync_selection_bounds();
            cx.notify();
        }
    }

    fn dismiss_single_match(&mut self, group_idx: usize, match_idx: usize, cx: &mut Context<Self>) {
        if let Some(removed_empty_rel) =
            dismiss_match_at(&mut self.grouped_matches, group_idx, match_idx)
        {
            if let Some(rel) = removed_empty_rel {
                self.collapsed_files.remove(&rel);
            }
            self.total_matches = self.total_matches.saturating_sub(1);
            self.sync_selection_bounds();
            cx.notify();
        }
    }

    fn toggle_file_group(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        if !self.collapsed_files.remove(rel_path) {
            self.collapsed_files.insert(rel_path.to_string());
        }
        self.sync_selection_bounds();
        cx.notify();
    }

    fn toggle_all_groups(&mut self, cx: &mut Context<Self>) {
        if self.collapsed_files.len() == self.grouped_matches.len() {
            self.collapsed_files.clear();
        } else {
            self.collapsed_files = self
                .grouped_matches
                .iter()
                .map(|g| g.rel_path.clone())
                .collect();
        }
        self.sync_selection_bounds();
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers.platform || event.keystroke.modifiers.control {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => {
                if self.step_selection(1, cx) {
                    cx.stop_propagation();
                }
            }
            "up" => {
                if self.step_selection(-1, cx) {
                    cx.stop_propagation();
                }
            }
            "enter" => {
                if self.open_selected_match(cx) {
                    cx.stop_propagation();
                }
            }
            "escape" => {
                if self.selected_flat_idx.take().is_some() {
                    cx.notify();
                } else {
                    self.focus_query(window, cx);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn has_word_boundaries(text: &str, start: usize, end: usize) -> bool {
    if start >= end
        || end > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
    {
        return false;
    }
    let Some(matched) = text.get(start..end) else {
        return false;
    };
    let first_is_word = matched.chars().next().is_some_and(is_word_char);
    let last_is_word = matched.chars().next_back().is_some_and(is_word_char);
    let prev_is_word = text
        .get(..start)
        .and_then(|s| s.chars().next_back())
        .is_some_and(is_word_char);
    let next_is_word = text
        .get(end..)
        .and_then(|s| s.chars().next())
        .is_some_and(is_word_char);
    (!first_is_word || !prev_is_word) && (!last_is_word || !next_is_word)
}

fn find_whole_word_span(
    text: &str,
    query: &str,
    extractor: &SnippetExtractor,
) -> Option<(usize, usize)> {
    if query.is_empty() || text.is_empty() {
        return None;
    }
    let mut offset = 0usize;
    while offset <= text.len() {
        let (abs_start, abs_end) = extractor.find_from(text, offset)?;
        if has_word_boundaries(text, abs_start, abs_end) {
            return Some((abs_start, abs_end));
        }
        let ch = text.get(abs_start..)?.chars().next()?;
        offset = abs_start.saturating_add(ch.len_utf8());
    }
    None
}

fn slice_match_snippet(trimmed: &str, m_start: usize, m_end: usize, max_chars: usize) -> MatchSnippet {
    let budget = max_chars.max(16);
    let before_full = trimmed.get(..m_start).unwrap_or("");
    let matched_full = trimmed.get(m_start..m_end).unwrap_or("");
    let after_full = trimmed.get(m_end..).unwrap_or("");

    let before_chars: Vec<char> = before_full.chars().collect();
    let matched_chars: Vec<char> = matched_full.chars().collect();
    let after_chars: Vec<char> = after_full.chars().collect();

    if before_chars.len() + matched_chars.len() + after_chars.len() <= budget {
        return MatchSnippet {
            before: before_full.to_string(),
            matched: matched_full.to_string(),
            after: after_full.to_string(),
        };
    }

    let match_display: String = if matched_chars.len() > budget.saturating_sub(4) {
        let keep = budget.saturating_sub(5).max(8);
        let mut s: String = matched_chars.iter().take(keep).collect();
        s.push('…');
        s
    } else {
        matched_full.to_string()
    };

    let remaining = budget.saturating_sub(match_display.chars().count());
    let desired_before = (remaining * 2) / 5;
    let desired_after = remaining.saturating_sub(desired_before);

    let take_before = before_chars.len().min(desired_before);
    let take_after = after_chars.len().min(desired_after);
    let extra_for_after = desired_before.saturating_sub(take_before);
    let take_after = (take_after + extra_for_after).min(after_chars.len());
    let extra_for_before = desired_after.saturating_sub(take_after);
    let take_before = (take_before + extra_for_before).min(before_chars.len());

    let before_start = before_chars.len().saturating_sub(take_before);
    let mut before = String::new();
    if before_start > 0 {
        before.push('…');
    }
    for &c in &before_chars[before_start..] {
        before.push(c);
    }

    let mut after = String::new();
    for &c in &after_chars[..take_after] {
        after.push(c);
    }
    if take_after < after_chars.len() {
        after.push('…');
    }

    MatchSnippet {
        before,
        matched: match_display,
        after,
    }
}

fn extract_whole_word_snippet(
    line_text: &str,
    query: &str,
    extractor: &SnippetExtractor,
    max_chars: usize,
) -> Option<MatchSnippet> {
    let leading_ws = line_text.len().saturating_sub(line_text.trim_start().len());
    let trimmed = line_text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (raw_start, raw_end) = find_whole_word_span(line_text, query, extractor)?;
    let start = raw_start.saturating_sub(leading_ws).min(trimmed.len());
    let end = raw_end
        .saturating_sub(leading_ws)
        .min(trimmed.len())
        .max(start);
    Some(slice_match_snippet(trimmed, start, end, max_chars))
}

fn process_search_matches(
    matches: Vec<ProjectSearchMatch>,
    query: &str,
    whole_word: bool,
    exclude_patterns: &[String],
    extractor: &SnippetExtractor,
    cap: usize,
) -> (Vec<FileMatchGroup>, usize, bool) {
    let mut by_file: BTreeMap<String, Vec<GroupedMatchItem>> = BTreeMap::new();
    let mut total = 0usize;
    let mut truncated = false;

    for m in matches {
        if matches_exclude_globs(&m.rel_path, exclude_patterns) {
            continue;
        }
        let snippet = if whole_word {
            let Some(snip) =
                extract_whole_word_snippet(&m.line_text, query, extractor, SNIPPET_MAX_CHARS)
            else {
                continue;
            };
            snip
        } else {
            extractor.extract(&m.line_text, SNIPPET_MAX_CHARS)
        };

        if total >= cap {
            truncated = true;
            break;
        }
        total += 1;
        by_file
            .entry(m.rel_path)
            .or_default()
            .push(GroupedMatchItem {
                abs_path: m.abs_path,
                line_number: m.line_number,
                snippet,
            });
    }

    let groups = by_file
        .into_iter()
        .map(|(rel_path, file_matches)| {
            let p = Path::new(&rel_path);
            let file_name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&rel_path)
                .to_string();
            let parent_dir = p
                .parent()
                .and_then(|d| d.to_str())
                .filter(|d| !d.is_empty())
                .unwrap_or("")
                .to_string();
            let extension = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            FileMatchGroup {
                rel_path,
                file_name,
                parent_dir,
                extension,
                matches: file_matches,
            }
        })
        .collect();

    (groups, total, truncated)
}

fn parse_exclude_globs(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| p.trim_start_matches('!').to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .collect()
}

fn matches_exclude_globs(rel_path: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return false;
    }
    let lower_path = rel_path.replace('\\', "/").to_ascii_lowercase();
    let file_name = Path::new(&lower_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&lower_path);

    patterns.iter().any(|pat| {
        if pat.contains('*') || pat.contains('?') {
            wildcard_match(pat, &lower_path) || wildcard_match(pat, file_name)
        } else {
            let trimmed = pat.trim_matches('/');
            lower_path == trimmed
                || file_name == trimmed
                || lower_path.starts_with(&format!("{trimmed}/"))
                || lower_path.contains(&format!("/{trimmed}/"))
                || lower_path.ends_with(&format!("/{trimmed}"))
        }
    })
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}


// Apply the page boundary before folding files, so collapsing a group never
// pulls later files into the page. Rendering and keyboard navigation share it.
fn paged_groups(
    groups: &[FileMatchGroup],
    limit: usize,
) -> impl Iterator<Item = (&FileMatchGroup, &[GroupedMatchItem])> {
    groups.iter().scan(limit, |remaining, group| {
        if *remaining == 0 {
            return None;
        }
        let count = group.matches.len().min(*remaining);
        *remaining -= count;
        Some((group, &group.matches[..count]))
    })
}

fn collect_visible_flat_matches(
    groups: &[FileMatchGroup],
    collapsed_files: &HashSet<String>,
    limit: usize,
) -> Vec<FlatMatchRef> {
    let mut out = Vec::new();
    let mut scroll_child_idx = 0usize;
    for (group_idx, (group, matches)) in paged_groups(groups, limit).enumerate() {
        // Group header occupies one child slot in `#ps-scroll`
        scroll_child_idx += 1;
        if collapsed_files.contains(&group.rel_path) {
            continue;
        }
        for (match_idx, item) in matches.iter().enumerate() {
            out.push(FlatMatchRef {
                group_idx,
                match_idx,
                scroll_child_idx,
                abs_path: item.abs_path.clone(),
                line_number: item.line_number,
            });
            scroll_child_idx += 1;
        }
    }
    out
}

fn step_flat_selection(current: Option<usize>, total: usize, delta: isize) -> Option<usize> {
    if total == 0 {
        return None;
    }
    if delta > 0 {
        match current {
            Some(i) => Some((i + 1).min(total - 1)),
            None => Some(0),
        }
    } else if delta < 0 {
        match current {
            Some(i) => Some(i.saturating_sub(1)),
            None => Some(total - 1),
        }
    } else {
        clamp_selection(current, total)
    }
}

fn clamp_selection(current: Option<usize>, total: usize) -> Option<usize> {
    if total == 0 {
        None
    } else {
        current.map(|i| i.min(total - 1))
    }
}

fn dismiss_group_at(groups: &mut Vec<FileMatchGroup>, group_idx: usize) -> Option<FileMatchGroup> {
    if group_idx < groups.len() {
        Some(groups.remove(group_idx))
    } else {
        None
    }
}

/// Removes a single match; returns `Some(Some(rel_path))` if the parent group became empty and was removed,
/// `Some(None)` if only the match was removed, or `None` if indices were out of range.
fn dismiss_match_at(
    groups: &mut Vec<FileMatchGroup>,
    group_idx: usize,
    match_idx: usize,
) -> Option<Option<String>> {
    let group = groups.get_mut(group_idx)?;
    if match_idx >= group.matches.len() {
        return None;
    }
    group.matches.remove(match_idx);
    if group.matches.is_empty() {
        let removed = groups.remove(group_idx);
        Some(Some(removed.rel_path))
    } else {
        Some(None)
    }
}


fn file_glyph_for_ext(ext: Option<&str>) -> &'static [u8] {
    match ext {
        Some(
            "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "c" | "h" | "cpp" | "hpp" | "swift"
            | "java" | "kt" | "rb" | "php" | "zig" | "lua" | "html" | "css" | "scss",
        ) => glyph::FileCode,
        Some("json" | "jsonc" | "jsonl") => glyph::FileBraces,
        Some("md" | "mdx" | "txt" | "rst") => glyph::FileText,
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico") => glyph::Image,
        Some("sh" | "bash" | "zsh" | "fish" | "ps1") => glyph::Terminal,
        Some("toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "env") => glyph::Settings,
        Some("sql" | "db" | "sqlite" | "prisma") => glyph::Database,
        _ => glyph::File,
    }
}

fn bezel_glyph(svg_bytes: &'static [u8], size: Pixels, color: Hsla) -> gpui::Svg {
    bicons::icon(svg_bytes).size(size).text_color(color)
}

fn compact_icon_btn(
    id: impl Into<ElementId>,
    svg_bytes: &'static [u8],
    tooltip: &'static str,
    active: bool,
    bt: &BezelTheme,
) -> Stateful<gpui::Div> {
    let icon_color = if active { bt.text } else { bt.text_muted };
    let hover_bg = bt.element_hover;
    let active_bg = bt.element_active;
    div()
        .id(id)
        .flex_none()
        .size(px(22.0))
        .rounded(px(BezelTheme::control_radius()))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| el.bg(active_bg))
        .hover(move |s| s.bg(hover_bg))
        .tooltip(move |window, cx| Tooltip::text(tooltip, window, cx))
        .child(bezel_glyph(svg_bytes, px(12.5), icon_color))
}

impl Render for ProjectSearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);
        let font_mono = ui_font_mono(&bt);
        let pane_id = self.pane_id;
        let pane_key = pane_id.0.as_u64_pair().0;
        let query_non_empty = !self.query_input.read(cx).value().trim().is_empty();
        let glob_non_empty = !self.glob_input.read(cx).value().trim().is_empty();
        let exclude_non_empty = !self.exclude_input.read(cx).value().trim().is_empty();
        let saved = cx.global::<AppThemeState>().settings.search_exclusions.get(&self.root_dir);
        let pinned = saved.is_some_and(|value| value == self.exclude_input.read(cx).value().trim());
        let can_pin = exclude_non_empty || saved.is_some();
        let has_active_filters = glob_non_empty || exclude_non_empty;
        let all_collapsed = !self.grouped_matches.is_empty()
            && self.collapsed_files.len() == self.grouped_matches.len();

        // Single concise summary in header (no duplicate summary strip)
        let header_status: Option<AnyElement> = if self.searching {
            let painter = Painter::of(cx);
            let spinner = mini_gradient_spinner(format!("ps-spin-{pane_key}"), 2.5, painter, cx);
            Some(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(spinner)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child("Searching…"),
                    )
                    .into_any_element(),
            )
        } else if self.total_matches > 0 {
            let file_count = self.grouped_matches.len();
            let label = if self.truncated {
                format!("{}+ · {file_count}f", self.total_matches)
            } else {
                format!("{} · {file_count}f", self.total_matches)
            };
            Some(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(font_mono.clone())
                    .text_size(px(10.5))
                    .text_color(if self.truncated {
                        bt.warning
                    } else {
                        bt.text_faint
                    })
                    .child(label)
                    .into_any_element(),
            )
        } else {
            None
        };

        let header = PaneHeader::new()
            .left_child(bezel_glyph(glyph::Search, px(13.5), bt.text_muted))
            .left_child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(bt.text)
                    .flex_shrink_0()
                    .child("Search"),
            )
            .when_some(header_status, |hdr, status| hdr.left_child(status))
            .when(!self.grouped_matches.is_empty(), |hdr| {
                hdr.right_child(
                    compact_icon_btn(
                        ("ps-toggle-collapse", pane_key),
                        if all_collapsed {
                            glyph::ChevronsUpDown
                        } else {
                            glyph::ChevronsDownUp
                        },
                        if all_collapsed {
                            "Expand All Files"
                        } else {
                            "Collapse All Files"
                        },
                        false,
                        &bt,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_all_groups(cx);
                    })),
                )
            })
            .right_child(
                compact_icon_btn(
                    ("ps-rerun", pane_key),
                    glyph::RefreshCw,
                    "Re-run Search",
                    false,
                    &bt,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.run_search_now(cx);
                })),
            );

        // Search query + Bezel toggle_group (`Aa` / `.*` / `W`) + collapsible Include/Exclude filters
        let toggles = bt
            .toggle_group()
            .child(
                bt.toggle_group_item("Aa", self.case_sensitive)
                    .id(("ps-case", pane_key))
                    .px(px(7.0))
                    .py(px(2.5))
                    .font_family(font_mono.clone())
                    .text_size(px(11.0))
                    .tooltip(|window, cx| Tooltip::text("Match Case", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.case_sensitive = !this.case_sensitive;
                        this.run_search_now(cx);
                    })),
            )
            .child(
                bt.toggle_group_item(".*", self.use_regex)
                    .id(("ps-regex", pane_key))
                    .px(px(7.0))
                    .py(px(2.5))
                    .font_family(font_mono.clone())
                    .text_size(px(11.0))
                    .tooltip(|window, cx| Tooltip::text("Use Regular Expression", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.use_regex = !this.use_regex;
                        this.run_search_now(cx);
                    })),
            )
            .child(
                bt.toggle_group_item("W", self.whole_word)
                    .id(("ps-word", pane_key))
                    .px(px(7.0))
                    .py(px(2.5))
                    .font_family(font_mono.clone())
                    .text_size(px(11.0))
                    .tooltip(|window, cx| Tooltip::text("Match Whole Word", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.whole_word = !this.whole_word;
                        this.run_search_now(cx);
                    })),
            );

        let filter_toggle_btn = compact_icon_btn(
            ("ps-toggle-filters", pane_key),
            glyph::SlidersHorizontal,
            if self.show_filters {
                "Hide File Filters"
            } else {
                "Show File Filters"
            },
            self.show_filters,
            &bt,
        )
        .relative()
        .when(has_active_filters, |el| {
            el.child(
                status_dot(if bt.accent.s > 0.01 {
                    bt.accent
                } else {
                    bt.warning
                })
                .absolute()
                .top(px(2.0))
                .right(px(2.0)),
            )
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.show_filters = !this.show_filters;
            cx.notify();
        }));

        let controls = div()
            .w_full()
            .flex_shrink_0()
            .px(px(10.0))
            .py(px(8.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .w_full()
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(bezel_glyph(glyph::Search, px(12.5), bt.text_faint))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.query_input.clone()),
                    )
                    .when(query_non_empty, |el| {
                        el.child(
                            compact_icon_btn(
                                ("ps-clear-query", pane_key),
                                glyph::X,
                                "Clear Search",
                                false,
                                &bt,
                            )
                            .size(px(18.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.query_input.update(cx, |input, cx| input.clear(cx));
                                this.clear_results(cx);
                            })),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(toggles)
                    .child(filter_toggle_btn),
            )
            .when(self.show_filters, |el| {
                el.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(140.0))
                                .h(px(24.0))
                                .px(px(7.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.border)
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(self.glob_input.clone()),
                                )
                                .when(glob_non_empty, |box_el| {
                                    box_el.child(
                                        compact_icon_btn(
                                            ("ps-clear-glob", pane_key),
                                            glyph::X,
                                            "Clear Include Filter",
                                            false,
                                            &bt,
                                        )
                                        .size(px(16.0))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.glob_input
                                                .update(cx, |input, cx| input.clear(cx));
                                            this.run_search_now(cx);
                                        })),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(140.0))
                                .h(px(24.0))
                                .px(px(7.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.border)
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(self.exclude_input.clone()),
                                )
                                .when(can_pin, |box_el| {
                                    let forget = pinned || !exclude_non_empty;
                                    box_el.child(
                                        compact_icon_btn(
                                            ("ps-save-exclude", pane_key), glyph::Bookmark,
                                            if forget { "Forget saved project exclusions" }
                                            else { "Save exclusions for new searches in this project" },
                                            pinned, &bt,
                                        )
                                        .size(px(16.0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let value = (!forget).then(|| {
                                                this.exclude_input.read(cx).value().trim().to_owned()
                                            });
                                            cx.emit(ProjectSearchEvent::SaveExclusions(this.root_dir.clone(), value));
                                        })),
                                    )
                                })
                                .when(exclude_non_empty, |box_el| {
                                    box_el.child(
                                        compact_icon_btn(
                                            ("ps-clear-exclude", pane_key),
                                            glyph::X,
                                            "Clear Exclude Filter",
                                            false,
                                            &bt,
                                        )
                                        .size(px(16.0))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.exclude_input
                                                .update(cx, |input, cx| input.clear(cx));
                                            this.run_search_now(cx);
                                        })),
                                    )
                                }),
                        ),
                )
            });

        let error_strip: Option<AnyElement> = self.search_error.as_ref().map(|err| {
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(10.0))
                .pt(px(6.0))
                .child(
                    bt.error_strip(err.clone())
                        .mt(px(0.0))
                        .px(px(10.0))
                        .py(px(7.0))
                        .items_center()
                        .child(
                            compact_icon_btn(
                                ("ps-dismiss-err", pane_key),
                                glyph::X,
                                "Dismiss Error",
                                false,
                                &bt,
                            )
                            .ml_auto()
                            .size(px(18.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.search_error = None;
                                cx.notify();
                            })),
                        ),
                )
                .into_any_element()
        });

        let page_status = if self.searching || self.search_error.is_some() {
            None
        } else if self.result_limit < self.total_matches {
            let suffix = if self.truncated { "+" } else { "" };
            Some(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .pt(px(6.0))
                    .text_size(px(11.0))
                    .text_color(bt.text_muted)
                    .child(format!(
                        "Showing {} of {}{suffix}",
                        self.result_limit, self.total_matches
                    ))
                    .child(
                        bt.button("Load more", ButtonStyle::Secondary, None)
                            .id(("ps-load-more", pane_key))
                            .flex_none()
                            .h(px(22.0))
                            .px(px(8.0))
                            .text_size(px(11.0))
                            .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                    )
                    .into_any_element(),
            )
        } else if self.truncated {
            Some(
                bt.warning_strip(format!(
                    "Search capped at {SEARCH_MAX_MATCHES} hits. Narrow your query or include filter."
                ))
                    .mx(px(10.0))
                    .mt(px(6.0))
                    .flex_shrink_0()
                    .into_any_element(),
            )
        } else {
            None
        };

        // De-boxed Zed-style flat list: file headers + indented match rows as direct children
        // of `#ps-scroll` so `scroll_to_item(scroll_child_idx)` hits exact rows.
        let hover_bg = bt.element_hover;
        let match_hl_bg = bt.warning.opacity(0.24);
        let mut flat_items: Vec<AnyElement> = Vec::new();
        let mut visible_flat_idx = 0usize;

        for (g_idx, (group, matches)) in
            paged_groups(&self.grouped_matches, self.result_limit).enumerate()
        {
            let is_collapsed = self.collapsed_files.contains(&group.rel_path);
            let rel_for_toggle = group.rel_path.clone();
            let file_glyph = file_glyph_for_ext(group.extension.as_deref());
            let group_hover_key: SharedString =
                format!("ps-grp-hover-{pane_key}-{g_idx}").into();

            let group_header = div()
                .id(SharedString::from(format!("ps-group-{pane_key}-{g_idx}")))
                .group(group_hover_key.clone())
                .w_full()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(BezelTheme::control_radius()))
                .when(g_idx > 0, |el| {
                    el.mt(px(2.0)).border_t_1().border_color(bt.border_faint)
                })
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_file_group(&rel_for_toggle, cx);
                    cx.stop_propagation();
                }))
                .child(bt.disclosure(!is_collapsed))
                .child(bezel_glyph(file_glyph, px(13.0), bt.text_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_baseline()
                        .gap(px(6.0))
                        .overflow_hidden()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(font_sans.clone())
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child(group.file_name.clone()),
                        )
                        .when(!group.parent_dir.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(font_sans.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(group.parent_dir.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text_faint)
                        .child(if matches.len() < group.matches.len() {
                            format!("{}/{}", matches.len(), group.matches.len())
                        } else {
                            group.matches.len().to_string()
                        }),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "ps-dismiss-grp-{pane_key}-{g_idx}"
                        )))
                        .flex_none()
                        .size(px(18.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.0)
                        .group_hover(group_hover_key, |s| s.opacity(1.0))
                        .hover(move |s| s.bg(hover_bg))
                        .tooltip(|window, cx| Tooltip::text("Dismiss File Results", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dismiss_file_group(g_idx, cx);
                            cx.stop_propagation();
                        }))
                        .child(bezel_glyph(glyph::X, px(11.0), bt.text_muted)),
                )
                .into_any_element();

            flat_items.push(group_header);

            if is_collapsed {
                continue;
            }

            for (m_idx, m) in matches.iter().enumerate() {
                let this_flat_idx = visible_flat_idx;
                visible_flat_idx += 1;
                let is_selected = self.selected_flat_idx == Some(this_flat_idx);
                let abs = m.abs_path.clone();
                let line_no = m.line_number;
                let snippet = &m.snippet;
                let mut combined = String::with_capacity(
                    snippet.before.len() + snippet.matched.len() + snippet.after.len(),
                );
                combined.push_str(&snippet.before);
                let hl_start = combined.len();
                combined.push_str(&snippet.matched);
                let hl_end = combined.len();
                combined.push_str(&snippet.after);

                let highlights = if hl_start < hl_end {
                    vec![(
                        hl_start..hl_end,
                        HighlightStyle {
                            background_color: Some(match_hl_bg),
                            color: Some(bt.text),
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..Default::default()
                        },
                    )]
                } else {
                    Vec::new()
                };

                let row_hover_key: SharedString =
                    format!("ps-row-hover-{pane_key}-{g_idx}-{m_idx}").into();

                let selected_bg = bt.selection.opacity(if bt.appearance.is_dark() {
                    0.32
                } else {
                    0.44
                });
                let dismiss_rest_bg = bt.bg.blend(if is_selected {
                    selected_bg
                } else {
                    hover_bg
                });
                let dismiss_hover_bg = dismiss_rest_bg.blend(bt.element_active);

                let match_row = div()
                    .id(SharedString::from(format!(
                        "ps-match-{pane_key}-{g_idx}-{m_idx}"
                    )))
                    .relative()
                    .group(row_hover_key.clone())
                    .w_full()
                    .pl(px(10.0))
                    .pr(px(6.0))
                    .py(px(3.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .when(is_selected, |el| el.bg(selected_bg))
                    .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_flat_idx = Some(this_flat_idx);
                        cx.emit(ProjectSearchEvent::OpenFileAtLine {
                            path: abs.clone(),
                            line: line_no,
                        });
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .w(px(34.0))
                            .flex_shrink_0()
                            .text_right()
                            .font_family(font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(if is_selected {
                                bt.text
                            } else {
                                bt.text_faint
                            })
                            .child(format!("{}", m.line_number)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(font_mono.clone())
                            .text_size(px(11.5))
                            .text_color(if is_selected {
                                bt.text
                            } else {
                                bt.text_muted
                            })
                            .child(StyledText::new(combined).with_highlights(highlights)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "ps-dismiss-match-{pane_key}-{g_idx}-{m_idx}"
                            )))
                            .absolute()
                            .right(px(4.0))
                            .top_0()
                            .bottom_0()
                            .my_auto()
                            .size(px(18.0))
                            .rounded(px(4.0))
                            .bg(dismiss_rest_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(0.0)
                            .group_hover(row_hover_key, |s| s.opacity(1.0))
                            .hover(move |s| s.bg(dismiss_hover_bg))
                            .tooltip(|window, cx| Tooltip::text("Dismiss Match", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dismiss_single_match(g_idx, m_idx, cx);
                                cx.stop_propagation();
                            }))
                            .child(bezel_glyph(glyph::X, px(11.0), bt.text_muted)),
                    )
                    .into_any_element();

                flat_items.push(match_row);
            }
        }

        let empty_state: Option<AnyElement> =
            if self.grouped_matches.is_empty()
                && !self.truncated
                && !self.searching
                && self.search_error.is_none()
            {
                if query_non_empty && !self.active_query.is_empty() {
                    let detail = if self.files_searched > 0 {
                        format!(
                            "No results for \"{}\" across {} searched files.",
                            self.active_query, self.files_searched
                        )
                    } else {
                        format!("No results for \"{}\" in workspace.", self.active_query)
                    };
                    Some(
                        bt.empty_state(glyph::Search, "No matches found", detail)
                            .into_any_element(),
                    )
                } else {
                    Some(
                        bt.empty_state(
                            glyph::Search,
                            "Search your codebase",
                            "Type to search live with case, regex, whole-word, and glob filters.",
                        )
                        .into_any_element(),
                    )
                }
            } else {
                None
            };

        let results_content = div()
            .id(("ps-scroll", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(6.0))
            .py(px(4.0))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .when_some(empty_state, |el, empty| el.child(empty))
            .children(flat_items);

        let results_viewport = scroll::Viewport::new(
            format!("ps-vp-{pane_key}"),
            results_content,
            Axis::Vertical,
        )
        .fill()
        .track_scroll(&self.results_scroll);

        div()
            .id(("project-search-view", pane_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .font_family(font_sans)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.emit(ProjectSearchEvent::Focused(pane_id));
                }),
            )
            .child(header)
            .child(controls)
            .when_some(error_strip, |el, strip| el.child(strip))
            .when_some(page_status, |el, strip| el.child(strip))
            .child(results_viewport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_match(rel: &str, line: usize, text: &str) -> ProjectSearchMatch {
        ProjectSearchMatch {
            rel_path: rel.to_string(),
            abs_path: PathBuf::from(format!("/repo/{rel}")),
            line_number: line,
            column: 1,
            line_text: text.to_string(),
        }
    }

    #[test]
    fn pages_reveal_cached_rows_without_restoring_dismissed_matches() {
        let extractor = SnippetExtractor::new("hit", false, false);
        let raw = (1..=SEARCH_PAGE_SIZE * 2 + 2)
            .map(|line| sample_match("a.rs", line, "hit"))
            .collect();
        let (mut groups, total, truncated) =
            process_search_matches(raw, "hit", false, &[], &extractor, SEARCH_MAX_MATCHES);
        assert!(!truncated);
        let collapsed = HashSet::new();
        let first = collect_visible_flat_matches(&groups, &collapsed, SEARCH_PAGE_SIZE);
        assert_eq!(first.len(), SEARCH_PAGE_SIZE);
        assert_eq!(dismiss_match_at(&mut groups, 0, 0), Some(None));
        let remaining = total - 1;
        let limit = next_search_limit(SEARCH_PAGE_SIZE, remaining).unwrap();
        assert_eq!(limit, SEARCH_PAGE_SIZE * 2);
        let last = next_search_limit(limit, remaining).unwrap();
        assert_eq!(last, remaining);
        assert_eq!(next_search_limit(last, remaining), None);
        let flat = collect_visible_flat_matches(&groups, &collapsed, last);
        assert_eq!(flat.len(), remaining);
        assert!(flat.iter().enumerate().all(|(i, m)| m.line_number == i + 2));
    }

    #[test]
    fn collapsed_files_keep_their_page_slots_and_hidden_files_have_no_headers() {
        let extractor = SnippetExtractor::new("hit", false, false);
        let raw = vec![
            sample_match("a.rs", 1, "hit"),
            sample_match("b.rs", 2, "hit"),
            sample_match("b.rs", 3, "hit"),
            sample_match("c.rs", 4, "hit"),
        ];
        let (groups, _, _) =
            process_search_matches(raw, "hit", false, &[], &extractor, SEARCH_MAX_MATCHES);
        assert_eq!(paged_groups(&groups, 2).count(), 2);
        let collapsed = HashSet::from(["a.rs".to_string()]);
        let flat = collect_visible_flat_matches(&groups, &collapsed, 2);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].line_number, 2);
        assert_eq!(flat[0].scroll_child_idx, 2);
    }

    #[test]
    fn whole_word_filtering_matches_exact_words_and_rejects_substrings() {
        let extractor = SnippetExtractor::new("cat", false, false);
        // Substring inside "scatter" is rejected when standalone word is absent
        assert!(extract_whole_word_snippet("let scatter = 1;", "cat", &extractor, 80).is_none());
        // Standalone "cat" after "scatter" is found and highlighted accurately
        let hit = extract_whole_word_snippet("let scatter = cat;", "cat", &extractor, 80);
        assert!(hit.is_some());
        if let Some(snip) = hit {
            assert_eq!(snip.matched, "cat");
            assert!(snip.before.contains("scatter"));
            assert_eq!(snip.after, ";");
        }

        // Regex + whole word rejects partial word and matches whole word
        let re_extractor = SnippetExtractor::new("foo|bar", false, true);
        assert!(extract_whole_word_snippet("let foobar = 1;", "foo|bar", &re_extractor, 80).is_none());
        let re_hit =
            extract_whole_word_snippet("let foobar = bar + 1;", "foo|bar", &re_extractor, 80);
        assert!(re_hit.is_some());
        if let Some(snip) = re_hit {
            assert_eq!(snip.matched, "bar");
        }

        // End-to-end process_search_matches filters out substring-only hits
        let raw = vec![
            sample_match("a.rs", 1, "let scatter = 1;"),
            sample_match("a.rs", 2, "let pet = cat;"),
        ];
        let (groups, total, truncated) =
            process_search_matches(raw, "cat", true, &[], &extractor, 20);
        assert!(!truncated);
        assert_eq!(total, 1);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].matches[0].line_number, 2);
        assert_eq!(groups[0].matches[0].snippet.matched, "cat");
    }

    #[test]
    fn whole_word_regex_handles_multibyte_utf8_and_start_anchors_safely() {
        // Multi-byte UTF-8 regression: "_a   🦀ba" with regex "a" + whole_word must not panic
        let a_extractor = SnippetExtractor::new("a", true, true);
        assert_eq!(find_whole_word_span("_a   🦀ba", "a", &a_extractor), None);
        assert!(extract_whole_word_snippet("_a   🦀ba", "a", &a_extractor, 80).is_none());

        // Exact span offset on "_a   ba   a"
        let ascii_line = "_a   ba   a";
        assert_eq!(
            find_whole_word_span(ascii_line, "a", &a_extractor),
            Some((10, 11))
        );
        let ascii_snip = extract_whole_word_snippet(ascii_line, "a", &a_extractor, 80);
        assert_eq!(
            ascii_snip,
            Some(MatchSnippet {
                before: "_a   ba   ".to_string(),
                matched: "a".to_string(),
                after: String::new(),
            })
        );

        // Multi-byte UTF-8 with trailing whole-word match yields exact byte offsets
        let utf8_line = "_a   🦀ba   a";
        let expected_start = utf8_line.len() - 1;
        assert_eq!(
            find_whole_word_span(utf8_line, "a", &a_extractor),
            Some((expected_start, utf8_line.len()))
        );
        let utf8_snip = extract_whole_word_snippet(utf8_line, "a", &a_extractor, 80);
        assert_eq!(
            utf8_snip,
            Some(MatchSnippet {
                before: "_a   🦀ba   ".to_string(),
                matched: "a".to_string(),
                after: String::new(),
            })
        );

        // `^foo` anchor must NOT falsely match midline or indented tokens
        let anchor_extractor = SnippetExtractor::new("^foo", true, true);
        assert_eq!(
            find_whole_word_span("foo_bar foo", "^foo", &anchor_extractor),
            None
        );
        assert_eq!(
            find_whole_word_span("bar foo", "^foo", &anchor_extractor),
            None
        );
        assert_eq!(
            find_whole_word_span("   foo", "^foo", &anchor_extractor),
            None
        );
        assert_eq!(
            find_whole_word_span("foo bar", "^foo", &anchor_extractor),
            Some((0, 3))
        );
        let anchor_snip = extract_whole_word_snippet("foo bar", "^foo", &anchor_extractor, 80);
        assert_eq!(
            anchor_snip,
            Some(MatchSnippet {
                before: String::new(),
                matched: "foo".to_string(),
                after: " bar".to_string(),
            })
        );
    }

    #[test]
    fn exclude_glob_filtering_excludes_wildcards_and_directories() {
        let patterns = parse_exclude_globs("*.lock, dist/**, !generated");
        assert_eq!(patterns, vec!["*.lock", "dist/**", "generated"]);

        assert!(matches_exclude_globs("Cargo.lock", &patterns));
        assert!(matches_exclude_globs("packages/app/yarn.lock", &patterns));
        assert!(matches_exclude_globs("dist/bundle.js", &patterns));
        assert!(matches_exclude_globs("src/generated/types.rs", &patterns));
        assert!(!matches_exclude_globs("src/main.rs", &patterns));

        // Directory/filename segment excludes must not match partial substrings of other names
        let test_patterns = parse_exclude_globs("test");
        assert!(matches_exclude_globs("test/unit.rs", &test_patterns));
        assert!(matches_exclude_globs("src/test/helper.rs", &test_patterns));
        assert!(!matches_exclude_globs("src/latest.rs", &test_patterns));

        let matches = vec![
            sample_match("Cargo.lock", 1, "name = \"foo\""),
            sample_match("src/main.rs", 10, "fn foo() {}"),
            sample_match("dist/app.js", 2, "function foo() {}"),
            sample_match("src/lib.rs", 20, "pub fn foo() {}"),
        ];
        let extractor = SnippetExtractor::new("foo", false, false);
        let (groups, total, truncated) =
            process_search_matches(matches, "foo", false, &patterns, &extractor, 10);
        assert!(!truncated);
        assert_eq!(total, 2);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].rel_path, "src/lib.rs");
        assert_eq!(groups[1].rel_path, "src/main.rs");
    }

    #[test]
    fn flat_index_navigation_respects_collapsed_groups_and_dismissal() {
        let extractor = SnippetExtractor::new("foo", false, false);
        let (mut groups, total, _) = process_search_matches(
            vec![
                sample_match("a.rs", 1, "let foo = 1;"),
                sample_match("a.rs", 5, "let foo = 2;"),
                sample_match("b.rs", 9, "fn foo() {}"),
            ],
            "foo",
            false,
            &[],
            &extractor,
            10,
        );
        assert_eq!(total, 3);
        let mut collapsed = HashSet::new();

        // All expanded: 3 visible matches at scroll child indices 1, 2, 4
        let flat = collect_visible_flat_matches(&groups, &collapsed, total);
        assert_eq!(flat.len(), 3);
        assert_eq!(flat[0].scroll_child_idx, 1);
        assert_eq!(flat[1].scroll_child_idx, 2);
        assert_eq!(flat[2].scroll_child_idx, 4);

        // Step down/up without wrapping
        assert_eq!(step_flat_selection(None, flat.len(), 1), Some(0));
        assert_eq!(step_flat_selection(Some(0), flat.len(), 1), Some(1));
        assert_eq!(step_flat_selection(Some(2), flat.len(), 1), Some(2));
        assert_eq!(step_flat_selection(Some(0), flat.len(), -1), Some(0));
        assert_eq!(step_flat_selection(None, flat.len(), -1), Some(2));

        // Collapsing a.rs hides its 2 matches; only b.rs remains at scroll child idx 2
        collapsed.insert("a.rs".to_string());
        let flat_collapsed = collect_visible_flat_matches(&groups, &collapsed, total);
        assert_eq!(flat_collapsed.len(), 1);
        assert_eq!(flat_collapsed[0].line_number, 9);
        assert_eq!(flat_collapsed[0].scroll_child_idx, 2);
        assert_eq!(clamp_selection(Some(2), flat_collapsed.len()), Some(0));

        // Dismissing sole match in b.rs removes the entire b.rs file group
        let removed_rel = dismiss_match_at(&mut groups, 1, 0);
        assert_eq!(removed_rel, Some(Some("b.rs".to_string())));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].rel_path, "a.rs");

        // Dismissing group 0 leaves empty results
        let removed_group = dismiss_group_at(&mut groups, 0);
        assert!(removed_group.is_some());
        assert!(groups.is_empty());
        assert_eq!(clamp_selection(Some(0), 0), None);
    }
}
