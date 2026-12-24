#![allow(unexpected_cfgs)]

use crate::actions::{Copy, Cut, Paste, SelectAll};
use crate::theme::{bezel_theme, ui_font_mono, ui_font_sans};
use bezel::theme::{HighlightKind, SyntaxPalette as BezelSyntaxPalette, Theme as BezelTheme};
use bezel::ui::scroll;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AvailableSpace, Axis, Bounds, ClipboardEntry, ClipboardItem, ContentMask, Context,
    CursorStyle, Element, ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Font, FontStyle, FontWeight, GlobalElementId, Hsla, InspectorElementId,
    InteractiveElement, IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollHandle, ShapedLine,
    SharedString, StatefulInteractiveElement, Style, Styled, Subscription, Task, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, div, fill, point, px, relative, size,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Once;
use std::time::Duration;
use term_core::{SyntaxKind, is_supported_image_path, tokenize_code_line};

const MAX_UNDO_HISTORY: usize = 64;
const VERTICAL_PADDING: f32 = 8.0;
const FRAMELESS_VERTICAL_PADDING: f32 = 2.0;
const RIGHT_SCROLLBAR_PADDING: f32 = 12.0;

static BEZEL_SYNTAX_INIT: Once = Once::new();

fn ensure_bezel_syntax_grammars() {
    BEZEL_SYNTAX_INIT.call_once(bezel_syntax::grammars::install);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SubmitMode {
    #[default]
    Enter,
    CmdEnter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextAreaEvent {
    Changed,
    Submit,
    Cancel,
    PasteImage { bytes: Vec<u8>, mime_type: String },
    PasteFilePaths(Vec<PathBuf>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UndoSnapshot {
    value: String,
    selected_range: Range<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct UndoHistory {
    undo_stack: Vec<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
    max_entries: usize,
}

impl UndoHistory {
    fn new(max_entries: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_entries: max_entries.max(1),
        }
    }

    fn push(&mut self, value: &str, selected_range: Range<usize>) {
        let snapshot = UndoSnapshot {
            value: value.to_string(),
            selected_range,
        };
        if self.undo_stack.last() == Some(&snapshot) {
            return;
        }
        if self.undo_stack.len() >= self.max_entries {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snapshot);
        self.redo_stack.clear();
    }

    fn undo(&mut self, current_value: &str, current_range: Range<usize>) -> Option<UndoSnapshot> {
        let prev = self.undo_stack.pop()?;
        if self.redo_stack.len() >= self.max_entries {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(UndoSnapshot {
            value: current_value.to_string(),
            selected_range: current_range,
        });
        Some(prev)
    }

    fn redo(&mut self, current_value: &str, current_range: Range<usize>) -> Option<UndoSnapshot> {
        let next = self.redo_stack.pop()?;
        if self.undo_stack.len() >= self.max_entries {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(UndoSnapshot {
            value: current_value.to_string(),
            selected_range: current_range,
        });
        Some(next)
    }

    fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LineSpan {
    start: usize,
    end: usize,
}

type HighlightSpan = (Range<usize>, HighlightKind);

#[derive(Clone, Copy)]
struct SyntaxOverlay<'a> {
    spans: &'a [HighlightSpan],
    palette: &'a BezelSyntaxPalette,
}

#[derive(Debug, Default)]
struct SyntaxHighlightCache {
    revision: u64,
    language: Option<String>,
    valid: bool,
    spans: Rc<Vec<HighlightSpan>>,
}

impl SyntaxHighlightCache {
    fn spans_for(
        &mut self,
        revision: u64,
        language: Option<&str>,
        text: &str,
    ) -> Rc<Vec<HighlightSpan>> {
        let normalized_lang = language
            .map(str::trim)
            .filter(|lang| !lang.is_empty() && *lang != "text");
        if self.valid && self.revision == revision && self.language.as_deref() == normalized_lang {
            return Rc::clone(&self.spans);
        }
        let computed = match normalized_lang {
            Some(lang) => compute_document_highlight_spans(text, lang),
            None => Vec::new(),
        };
        self.revision = revision;
        self.language = normalized_lang.map(str::to_string);
        self.valid = true;
        self.spans = Rc::new(computed);
        Rc::clone(&self.spans)
    }
}

#[derive(Clone)]
struct VisualLine {
    byte_range: Range<usize>,
    shaped: Option<ShapedLine>,
    y_offset: Pixels,
    is_logical_end: bool,
    logical_line: usize,
    is_logical_start: bool,
}

#[derive(Default)]
struct TextAreaLayout {
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    gutter_width: Pixels,
    visual_lines: Vec<VisualLine>,
    last_layout_viewport_h: Pixels,
}

pub struct TextArea {
    value: String,
    revision: u64,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    preferred_col: Option<usize>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    font_size: Pixels,
    monospace: bool,
    syntax_language: Option<String>,
    syntax_cache: SyntaxHighlightCache,
    search_highlights: Vec<Range<usize>>,
    active_search_highlight: Option<usize>,
    fill_height: bool,
    frameless: bool,
    show_line_numbers: bool,
    submit_mode: SubmitMode,
    min_height: Pixels,
    max_height: Pixels,
    history: UndoHistory,
    cursor_visible: bool,
    selecting: bool,
    scroll_to_caret: Rc<Cell<bool>>,
    layout: Rc<RefCell<TextAreaLayout>>,
    _blink_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TextAreaEvent> for TextArea {}

impl Focusable for TextArea {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextArea {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let mut subscriptions = Vec::new();
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }
        if cx.has_global::<crate::theme::AppThemeState>() {
            subscriptions.push(cx.observe_global::<crate::theme::AppThemeState>(|_, cx| cx.notify()));
        }
        Self {
            value: String::new(),
            revision: 0,
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            preferred_col: None,
            focus_handle,
            scroll_handle: ScrollHandle::new(),
            font_size: px(13.0),
            monospace: false,
            syntax_language: None,
            syntax_cache: SyntaxHighlightCache::default(),
            search_highlights: Vec::new(),
            active_search_highlight: None,
            fill_height: false,
            frameless: false,
            show_line_numbers: false,
            submit_mode: SubmitMode::Enter,
            min_height: px(52.0),
            max_height: px(200.0),
            history: UndoHistory::new(MAX_UNDO_HISTORY),
            cursor_visible: true,
            selecting: false,
            scroll_to_caret: Rc::new(Cell::new(false)),
            layout: Rc::new(RefCell::new(TextAreaLayout::default())),
            _blink_task: None,
            _subscriptions: subscriptions,
        }
    }

    fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub fn with_font_size(mut self, font_size: Pixels) -> Self {
        let zoom = crate::theme::app_zoom().max(0.1);
        self.font_size = px(f32::from(font_size) / zoom);
        self
    }

    fn effective_font_size(&self) -> Pixels {
        px(f32::from(self.font_size) * crate::theme::app_zoom())
    }

    pub fn monospace(mut self, monospace: bool) -> Self {
        self.monospace = monospace;
        self
    }

    pub fn submit_mode(mut self, mode: SubmitMode) -> Self {
        self.submit_mode = mode;
        self
    }

    pub fn set_submit_mode(&mut self, mode: SubmitMode, cx: &mut Context<Self>) {
        if self.submit_mode != mode {
            self.submit_mode = mode;
            cx.notify();
        }
    }

    pub fn min_height(mut self, height: Pixels) -> Self {
        let zoom = crate::theme::app_zoom().max(0.1);
        self.min_height = px(f32::from(height) / zoom);
        self
    }

    pub fn max_height(mut self, height: Pixels) -> Self {
        let zoom = crate::theme::app_zoom().max(0.1);
        self.max_height = px(f32::from(height) / zoom);
        self
    }

    pub fn set_height_bounds(
        &mut self,
        min_height: Pixels,
        max_height: Pixels,
        cx: &mut Context<Self>,
    ) {
        let zoom = crate::theme::app_zoom().max(0.1);
        let next_min = px(f32::from(min_height) / zoom);
        let next_max = px(f32::from(max_height) / zoom);
        if self.min_height != next_min || self.max_height != next_max {
            self.min_height = next_min;
            self.max_height = next_max;
            cx.notify();
        }
    }

    pub fn syntax_language(mut self, lang: Option<String>) -> Self {
        self.syntax_language = lang;
        self
    }

    pub fn set_syntax_language(&mut self, lang: Option<String>, cx: &mut Context<Self>) {
        if self.syntax_language != lang {
            self.syntax_language = lang;
            cx.notify();
        }
    }

    pub fn fill_height(mut self, fill: bool) -> Self {
        self.fill_height = fill;
        self
    }

    pub fn frameless(mut self, frameless: bool) -> Self {
        self.frameless = frameless;
        self
    }

    pub fn set_frameless(&mut self, frameless: bool, cx: &mut Context<Self>) {
        if self.frameless != frameless {
            self.frameless = frameless;
            cx.notify();
        }
    }

    pub fn is_frameless(&self) -> bool {
        self.frameless
    }

    pub fn show_line_numbers(mut self, show: bool) -> Self {
        self.show_line_numbers = show;
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn cursor_line_col(&self) -> (usize, usize) {
        let (line, col) = line_and_col_for_offset(&self.value, self.cursor_offset());
        (line + 1, col + 1)
    }

    pub fn line_count(&self) -> usize {
        line_count_of(&self.value)
    }

    pub fn jump_to_line(&mut self, line_1based: usize, cx: &mut Context<Self>) {
        let target_line = line_1based.saturating_sub(1);
        let offset = offset_for_line_and_col(&self.value, target_line, 0);
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_col = None;
        self.scroll_to_caret.set(true);
        self.reset_cursor_blink(cx);
        cx.notify();
    }

    pub fn select_range_bytes(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let start = clamp_char_boundary(&self.value, range.start);
        let end = clamp_char_boundary(&self.value, range.end).max(start);
        self.selected_range = start..end;
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_col = None;
        self.scroll_to_caret.set(true);
        self.reset_cursor_blink(cx);
        cx.notify();
    }

    pub fn set_search_highlights(
        &mut self,
        ranges: Vec<Range<usize>>,
        active_index: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let mut clamped = Vec::with_capacity(ranges.len());
        let mut resolved_active = None;
        for (idx, range) in ranges.into_iter().enumerate() {
            let start = clamp_char_boundary(&self.value, range.start);
            let end = clamp_char_boundary(&self.value, range.end).max(start);
            if start < end {
                if active_index == Some(idx) {
                    resolved_active = Some(clamped.len());
                }
                clamped.push(start..end);
            }
        }
        if self.search_highlights != clamped || self.active_search_highlight != resolved_active {
            self.search_highlights = clamped;
            self.active_search_highlight = resolved_active;
            cx.notify();
        }
    }

    pub fn replace_all_text(
        &mut self,
        new_value: impl Into<String>,
        cursor_offset: usize,
        cx: &mut Context<Self>,
    ) {
        let sanitized = normalize_multiline(&new_value.into());
        if sanitized == self.value {
            return;
        }
        self.history.push(&self.value, self.selected_range.clone());
        self.value = sanitized;
        self.bump_revision();
        let next = clamp_char_boundary(&self.value, cursor_offset);
        self.selected_range = next..next;
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_col = None;
        self.scroll_to_caret.set(true);
        self.reset_cursor_blink(cx);
        cx.emit(TextAreaEvent::Changed);
        cx.notify();
    }

    pub(crate) fn replace_value_undoable(&mut self, value: String, cx: &mut Context<Self>) {
        self.replace_all_text(value, self.cursor_offset(), cx);
    }

    pub(crate) fn take_history(&mut self) -> Option<UndoHistory> {
        if self.history.undo_stack.is_empty() && self.history.redo_stack.is_empty() {
            return None;
        }
        Some(std::mem::replace(&mut self.history, UndoHistory::new(MAX_UNDO_HISTORY)))
    }

    pub(crate) fn restore_history(&mut self, history: UndoHistory) {
        self.history = history;
    }

    pub fn set_value(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.value = normalize_multiline(&value.into());
        self.bump_revision();
        let len = self.value.len();
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_col = None;
        self.history.clear();
        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    pub fn set_value_clean(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.value = normalize_multiline(&value.into());
        self.bump_revision();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_col = None;
        self.history.clear();
        self.scroll_to_caret.set(false);
        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
        if !self.value.is_empty() {
            self.value.clear();
            self.bump_revision();
            self.selected_range = 0..0;
            self.selection_reversed = false;
            self.marked_range = None;
            self.preferred_col = None;
            self.history.clear();
            cx.emit(TextAreaEvent::Changed);
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self
            .marked_range
            .clone()
            .unwrap_or_else(|| self.selected_range.clone());
        self.replace_utf8_range(range, text, cx);
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.value.len();
        self.selection_reversed = false;
        self.preferred_col = None;
        cx.notify();
    }

    fn reset_cursor_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_visible = true;
        self._blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let res = this.update(cx, |area, cx| {
                    area.cursor_visible = !area.cursor_visible;
                    cx.notify();
                });
                if res.is_err() {
                    break;
                }
            }
        }));
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(
        &mut self,
        offset: usize,
        extend: bool,
        preserve_preferred_col: bool,
        cx: &mut Context<Self>,
    ) {
        let clamped = clamp_char_boundary(&self.value, offset);
        if extend {
            let anchor = if self.selection_reversed {
                self.selected_range.end
            } else {
                self.selected_range.start
            };
            if clamped < anchor {
                self.selected_range = clamped..anchor;
                self.selection_reversed = true;
            } else {
                self.selected_range = anchor..clamped;
                self.selection_reversed = false;
            }
        } else {
            self.selected_range = clamped..clamped;
            self.selection_reversed = false;
        }
        if !preserve_preferred_col {
            self.preferred_col = None;
        }
        self.scroll_to_caret.set(true);
        self.reset_cursor_blink(cx);
        cx.notify();
    }

    fn move_vertical_step(&mut self, delta_lines: isize, extend: bool, cx: &mut Context<Self>) {
        let cur = self.cursor_offset();
        let (target, col) = move_vertical(&self.value, cur, self.preferred_col, delta_lines);
        self.preferred_col = Some(col);
        self.move_to(target, extend, true, cx);
    }

    fn replace_utf8_range(&mut self, range: Range<usize>, new_text: &str, cx: &mut Context<Self>) {
        let start = clamp_char_boundary(&self.value, range.start);
        let end = clamp_char_boundary(&self.value, range.end).max(start);
        let sanitized = normalize_multiline(new_text);
        if start == end && sanitized.is_empty() && self.marked_range.is_none() {
            return;
        }
        self.history.push(&self.value, self.selected_range.clone());
        self.value.replace_range(start..end, &sanitized);
        self.bump_revision();
        let next = start + sanitized.len();
        self.selected_range = next..next;
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_col = None;
        self.scroll_to_caret.set(true);
        self.reset_cursor_blink(cx);
        cx.emit(TextAreaEvent::Changed);
        cx.notify();
    }

    pub(crate) fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.history.undo(&self.value, self.selected_range.clone()) {
            self.value = prev.value;
            self.bump_revision();
            let start = clamp_char_boundary(&self.value, prev.selected_range.start);
            let end = clamp_char_boundary(&self.value, prev.selected_range.end).max(start);
            self.selected_range = start..end;
            self.selection_reversed = false;
            self.marked_range = None;
            self.preferred_col = None;
            self.scroll_to_caret.set(true);
            self.reset_cursor_blink(cx);
            cx.emit(TextAreaEvent::Changed);
            cx.notify();
        }
    }

    pub(crate) fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.history.redo(&self.value, self.selected_range.clone()) {
            self.value = next.value;
            self.bump_revision();
            let start = clamp_char_boundary(&self.value, next.selected_range.start);
            let end = clamp_char_boundary(&self.value, next.selected_range.end).max(start);
            self.selected_range = start..end;
            self.selection_reversed = false;
            self.marked_range = None;
            self.preferred_col = None;
            self.scroll_to_caret.set(true);
            self.reset_cursor_blink(cx);
            cx.emit(TextAreaEvent::Changed);
            cx.notify();
        }
    }

    fn selected_slice(&self) -> Option<&str> {
        let start = clamp_char_boundary(&self.value, self.selected_range.start);
        let end = clamp_char_boundary(&self.value, self.selected_range.end).max(start);
        if start == end {
            None
        } else {
            self.value.get(start..end)
        }
    }

    fn copy_selection(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_slice() {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        }
    }

    fn cut_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_slice().map(str::to_string) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            let range = self.selected_range.clone();
            self.replace_utf8_range(range, "", cx);
        }
    }

    fn paste_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let gpui_item = cx.read_from_clipboard();
        let has_gpui_text = gpui_item
            .as_ref()
            .and_then(ClipboardItem::text)
            .is_some_and(|t| !t.trim().is_empty());

        // 1. Check macOS pasteboard `public.file-url` for image files (Finder ⌘C on screenshots).
        #[cfg(target_os = "macos")]
        if let Some(PasteboardMedia::FilePaths(paths)) =
            read_macos_pasteboard_image_or_files(false, false)
        {
            cx.emit(TextAreaEvent::PasteFilePaths(paths));
            return;
        }

        // 2. Check GPUI clipboard entries for image ExternalPaths or raw Image data.
        if let Some(ref item) = gpui_item {
            let mut ext_image_paths = Vec::new();
            for entry in &item.entries {
                if let ClipboardEntry::ExternalPaths(ext) = entry {
                    for path in ext.paths() {
                        if is_supported_image_path(path) && path.is_file() {
                            ext_image_paths.push(path.clone());
                        }
                    }
                }
            }
            if !ext_image_paths.is_empty() {
                cx.emit(TextAreaEvent::PasteFilePaths(ext_image_paths));
                return;
            }
            for entry in &item.entries {
                if let ClipboardEntry::Image(img) = entry
                    && !img.bytes().is_empty()
                {
                    cx.emit(TextAreaEvent::PasteImage {
                        bytes: img.bytes().to_vec(),
                        mime_type: img.format().mime_type().to_string(),
                    });
                    return;
                }
            }
        }

        // 3. Check macOS pasteboard raw image data (`public.png`/`jpeg`/`webp`/`gif`,
        //    or `public.tiff` only when there is no plain text on the clipboard).
        #[cfg(target_os = "macos")]
        if let Some(PasteboardMedia::Image { bytes, mime_type }) =
            read_macos_pasteboard_image_or_files(true, !has_gpui_text)
        {
            cx.emit(TextAreaEvent::PasteImage { bytes, mime_type });
            return;
        }

        // 4. Plain text (or a single-line pasted local image file path).
        if let Some(text) = gpui_item.and_then(|item| item.text()) {
            if let Some(path) = parse_pasted_image_file_path(&text) {
                cx.emit(TextAreaEvent::PasteFilePaths(vec![path]));
            } else {
                self.insert_text(&text, cx);
            }
        }
    }

    fn on_copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    fn on_cut(&mut self, _: &Cut, _window: &mut Window, cx: &mut Context<Self>) {
        self.cut_selection(cx);
    }

    fn on_paste(&mut self, _: &Paste, _window: &mut Window, cx: &mut Context<Self>) {
        self.paste_from_clipboard(cx);
    }

    fn on_select_all(&mut self, _: &SelectAll, _window: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform {
            let key = keystroke.key.to_ascii_lowercase();
            let plain_cmd = !keystroke.modifiers.shift
                && !keystroke.modifiers.alt
                && !keystroke.modifiers.control;
            match key.as_str() {
                "enter" => {
                    cx.emit(TextAreaEvent::Submit);
                    cx.stop_propagation();
                }
                "c" if plain_cmd => {
                    self.copy_selection(cx);
                    cx.stop_propagation();
                }
                "x" if plain_cmd => {
                    self.cut_selection(cx);
                    cx.stop_propagation();
                }
                "v" if plain_cmd => {
                    self.paste_from_clipboard(cx);
                    cx.stop_propagation();
                }
                "a" if plain_cmd => {
                    self.select_all_text(cx);
                    cx.stop_propagation();
                }
                "z" if !keystroke.modifiers.alt && !keystroke.modifiers.control => {
                    if keystroke.modifiers.shift {
                        self.redo(cx);
                    } else {
                        self.undo(cx);
                    }
                    cx.stop_propagation();
                }
                "left" => {
                    let target = line_start_for_offset(&self.value, self.cursor_offset());
                    self.move_to(target, keystroke.modifiers.shift, false, cx);
                    cx.stop_propagation();
                }
                "right" => {
                    let target = line_end_for_offset(&self.value, self.cursor_offset());
                    self.move_to(target, keystroke.modifiers.shift, false, cx);
                    cx.stop_propagation();
                }
                "up" => {
                    self.move_to(0, keystroke.modifiers.shift, false, cx);
                    cx.stop_propagation();
                }
                "down" => {
                    self.move_to(self.value.len(), keystroke.modifiers.shift, false, cx);
                    cx.stop_propagation();
                }
                "backspace" => {
                    let range = if !self.selected_range.is_empty() {
                        self.selected_range.clone()
                    } else {
                        let cur = self.cursor_offset();
                        let line_start = line_start_for_offset(&self.value, cur);
                        if line_start < cur {
                            line_start..cur
                        } else {
                            prev_char_boundary(&self.value, cur)..cur
                        }
                    };
                    if !range.is_empty() {
                        self.replace_utf8_range(range, "", cx);
                    }
                    cx.stop_propagation();
                }
                "w" | "d" | "t" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                    // Prevent destructive global shortcuts from leaking out of a focused editor.
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }

        match keystroke.key.as_str() {
            "escape" => {
                cx.emit(TextAreaEvent::Cancel);
                cx.stop_propagation();
            }
            "enter" => {
                match self.submit_mode {
                    SubmitMode::Enter => {
                        if keystroke.modifiers.shift || keystroke.modifiers.alt {
                            self.insert_text("\n", cx);
                        } else {
                            cx.emit(TextAreaEvent::Submit);
                        }
                    }
                    SubmitMode::CmdEnter => {
                        let indent = leading_indent_at(&self.value, self.selected_range.start);
                        let mut newline = String::with_capacity(1 + indent.len());
                        newline.push('\n');
                        newline.push_str(&indent);
                        self.insert_text(&newline, cx);
                    }
                }
                cx.stop_propagation();
            }
            "tab" if self.monospace
                && !keystroke.modifiers.alt
                && !keystroke.modifiers.control =>
            {
                let indent = tab_indent_str(self.syntax_language.as_deref());
                if keystroke.modifiers.shift {
                    self.unindent_current_line(indent.len(), cx);
                } else {
                    self.insert_text(indent, cx);
                }
                cx.stop_propagation();
            }
            "up" => {
                self.move_vertical_step(-1, keystroke.modifiers.shift, cx);
                cx.stop_propagation();
            }
            "down" => {
                self.move_vertical_step(1, keystroke.modifiers.shift, cx);
                cx.stop_propagation();
            }
            "left" => {
                if !self.selected_range.is_empty() && !keystroke.modifiers.shift {
                    self.move_to(self.selected_range.start, false, false, cx);
                } else {
                    let target = if keystroke.modifiers.alt {
                        prev_word_boundary(&self.value, self.cursor_offset())
                    } else {
                        prev_char_boundary(&self.value, self.cursor_offset())
                    };
                    self.move_to(target, keystroke.modifiers.shift, false, cx);
                }
                cx.stop_propagation();
            }
            "right" => {
                if !self.selected_range.is_empty() && !keystroke.modifiers.shift {
                    self.move_to(self.selected_range.end, false, false, cx);
                } else {
                    let target = if keystroke.modifiers.alt {
                        next_word_boundary(&self.value, self.cursor_offset())
                    } else {
                        next_char_boundary(&self.value, self.cursor_offset())
                    };
                    self.move_to(target, keystroke.modifiers.shift, false, cx);
                }
                cx.stop_propagation();
            }
            "home" => {
                let target = line_start_for_offset(&self.value, self.cursor_offset());
                self.move_to(target, keystroke.modifiers.shift, false, cx);
                cx.stop_propagation();
            }
            "end" => {
                let target = line_end_for_offset(&self.value, self.cursor_offset());
                self.move_to(target, keystroke.modifiers.shift, false, cx);
                cx.stop_propagation();
            }
            "backspace" => {
                let range = if !self.selected_range.is_empty() {
                    self.selected_range.clone()
                } else {
                    let cur = self.cursor_offset();
                    let start = if keystroke.modifiers.alt {
                        prev_word_boundary(&self.value, cur)
                    } else {
                        prev_char_boundary(&self.value, cur)
                    };
                    start..cur
                };
                if !range.is_empty() {
                    self.replace_utf8_range(range, "", cx);
                }
                cx.stop_propagation();
            }
            "delete" => {
                let range = if !self.selected_range.is_empty() {
                    self.selected_range.clone()
                } else {
                    let cur = self.cursor_offset();
                    let end = if keystroke.modifiers.alt {
                        next_word_boundary(&self.value, cur)
                    } else {
                        next_char_boundary(&self.value, cur)
                    };
                    cur..end
                };
                if !range.is_empty() {
                    self.replace_utf8_range(range, "", cx);
                }
                cx.stop_propagation();
            }
            _ if keystroke.modifiers.control => {
                match keystroke.key.as_str() {
                    "a" => {
                        let target = line_start_for_offset(&self.value, self.cursor_offset());
                        self.move_to(target, keystroke.modifiers.shift, false, cx);
                    }
                    "e" => {
                        let target = line_end_for_offset(&self.value, self.cursor_offset());
                        self.move_to(target, keystroke.modifiers.shift, false, cx);
                    }
                    "u" => {
                        let cur = self.cursor_offset();
                        let start = line_start_for_offset(&self.value, cur);
                        if start < cur {
                            self.replace_utf8_range(start..cur, "", cx);
                        }
                    }
                    "k" => {
                        let cur = self.cursor_offset();
                        let end = line_end_for_offset(&self.value, cur);
                        if cur < end {
                            self.replace_utf8_range(cur..end, "", cx);
                        } else if cur < self.value.len() {
                            let next = next_char_boundary(&self.value, cur);
                            self.replace_utf8_range(cur..next, "", cx);
                        }
                    }
                    "w" => {
                        let cur = self.cursor_offset();
                        let start = prev_word_boundary(&self.value, cur);
                        if start < cur {
                            self.replace_utf8_range(start..cur, "", cx);
                        }
                    }
                    "p" => self.move_vertical_step(-1, keystroke.modifiers.shift, cx),
                    "n" => self.move_vertical_step(1, keystroke.modifiers.shift, cx),
                    _ => {}
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn unindent_current_line(&mut self, max_spaces: usize, cx: &mut Context<Self>) {
        let cur = self.cursor_offset();
        let line_start = line_start_for_offset(&self.value, cur);
        let Some(rest) = self.value.get(line_start..) else {
            return;
        };
        let remove_len = if rest.starts_with('\t') {
            1
        } else {
            rest.bytes()
                .take(max_spaces)
                .take_while(|&b| b == b' ')
                .count()
        };
        if remove_len == 0 {
            return;
        }
        let remove_end = line_start + remove_len;
        self.history.push(&self.value, self.selected_range.clone());
        self.value.replace_range(line_start..remove_end, "");
        self.bump_revision();
        let adjust = |pos: usize| {
            if pos >= remove_end {
                pos - remove_len
            } else if pos > line_start {
                line_start
            } else {
                pos
            }
        };
        let new_start = clamp_char_boundary(&self.value, adjust(self.selected_range.start));
        let new_end = clamp_char_boundary(&self.value, adjust(self.selected_range.end)).max(new_start);
        self.selected_range = new_start..new_end;
        self.marked_range = None;
        self.preferred_col = None;
        self.scroll_to_caret.set(true);
        self.reset_cursor_blink(cx);
        cx.emit(TextAreaEvent::Changed);
        cx.notify();
    }

    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        if self.value.is_empty() {
            return 0;
        }
        let layout = self.layout.borrow();
        if layout.visual_lines.is_empty() || f32::from(layout.line_height) <= 0.0 {
            return self.value.len();
        }
        let local_y = position.y - layout.bounds.origin.y;
        let row_idx = if local_y <= px(0.0) {
            0
        } else {
            let raw = (f32::from(local_y) / f32::from(layout.line_height)).floor() as usize;
            raw.min(layout.visual_lines.len().saturating_sub(1))
        };
        let Some(row) = layout.visual_lines.get(row_idx) else {
            return self.value.len();
        };
        let local_x = (position.x - layout.bounds.origin.x - layout.gutter_width).max(px(0.0));
        let rel = row
            .shaped
            .as_ref()
            .map(|line| line.closest_index_for_x(local_x))
            .unwrap_or(0);
        clamp_char_boundary(&self.value, row.byte_range.start + rel)
    }

    fn handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.reset_cursor_blink(cx);
        let idx = self.index_for_position(event.position);
        if event.click_count >= 4 {
            self.selected_range = 0..self.value.len();
            self.selection_reversed = false;
            self.preferred_col = None;
        } else if event.click_count == 3 {
            let start = line_start_for_offset(&self.value, idx);
            let end = line_end_for_offset(&self.value, idx);
            self.selected_range = start..end;
            self.selection_reversed = false;
            self.preferred_col = None;
        } else if event.click_count == 2 {
            self.selected_range = word_range_at(&self.value, idx);
            self.selection_reversed = false;
            self.preferred_col = None;
        } else {
            self.move_to(idx, event.modifiers.shift, false, cx);
            self.selecting = true;
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn handle_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting {
            let idx = self.index_for_position(event.position);
            self.move_to(idx, true, false, cx);
        }
    }

    fn handle_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.selecting = false;
    }

    fn utf8_to_utf16(&self, offset: usize) -> usize {
        let clamped = clamp_char_boundary(&self.value, offset);
        self.value
            .get(..clamped)
            .map(|slice| slice.encode_utf16().count())
            .unwrap_or(0)
    }

    fn utf16_to_utf8(&self, utf16_offset: usize) -> usize {
        let mut utf16_count = 0;
        for (byte_idx, ch) in self.value.char_indices() {
            if utf16_count >= utf16_offset {
                return byte_idx;
            }
            utf16_count += ch.len_utf16();
        }
        self.value.len()
    }

    fn utf8_range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.utf8_to_utf16(range.start)..self.utf8_to_utf16(range.end)
    }

    fn utf16_range_to_utf8(&self, range: &Range<usize>) -> Range<usize> {
        self.utf16_to_utf8(range.start)..self.utf16_to_utf8(range.end)
    }
}

impl EntityInputHandler for TextArea {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.utf16_range_to_utf8(&range_utf16);
        let start = clamp_char_boundary(&self.value, range.start);
        let end = clamp_char_boundary(&self.value, range.end).max(start);
        *adjusted_range = Some(self.utf8_range_to_utf16(&(start..end)));
        self.value.get(start..end).map(str::to_string)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.utf8_range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|r| self.utf8_range_to_utf16(r))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| self.utf16_range_to_utf8(&r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        self.replace_utf8_range(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| self.utf16_range_to_utf8(&r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let start = clamp_char_boundary(&self.value, range.start);
        let end = clamp_char_boundary(&self.value, range.end).max(start);
        let sanitized = normalize_multiline(new_text);
        self.value.replace_range(start..end, &sanitized);
        self.bump_revision();
        if sanitized.is_empty() {
            self.marked_range = None;
            self.selected_range = start..start;
        } else {
            self.marked_range = Some(start..(start + sanitized.len()));
            self.selected_range = new_selected_range_utf16
                .map(|r| {
                    let rel_start = utf16_offset_in_str(&sanitized, r.start);
                    let rel_end = utf16_offset_in_str(&sanitized, r.end).max(rel_start);
                    (start + rel_start)..(start + rel_end)
                })
                .unwrap_or((start + sanitized.len())..(start + sanitized.len()));
        }
        self.selection_reversed = false;
        self.preferred_col = None;
        self.scroll_to_caret.set(true);
        cx.emit(TextAreaEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.borrow();
        let range = self.utf16_range_to_utf8(&range_utf16);
        let target = clamp_char_boundary(&self.value, range.start);
        let row = visual_line_for_offset(&layout.visual_lines, target)?;
        let rel_start = target.saturating_sub(row.byte_range.start);
        let rel_end = range
            .end
            .min(row.byte_range.end)
            .saturating_sub(row.byte_range.start);
        let start_x = row
            .shaped
            .as_ref()
            .map(|line| line.x_for_index(rel_start))
            .unwrap_or(px(0.0));
        let end_x = row
            .shaped
            .as_ref()
            .map(|line| line.x_for_index(rel_end))
            .unwrap_or(start_x + px(4.0));
        let line_height = if f32::from(layout.line_height) > 0.0 {
            layout.line_height
        } else {
            px((f32::from(self.effective_font_size()) * 1.42).ceil())
        };
        Some(Bounds::new(
            point(
                element_bounds.origin.x + layout.gutter_width + start_x,
                element_bounds.origin.y + row.y_offset,
            ),
            size((end_x - start_x).max(px(2.0)), line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let idx = self.index_for_position(position);
        Some(self.utf8_to_utf16(idx))
    }
}

impl Render for TextArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_focused = self.focus_handle.is_focused(window);
        if is_focused && self._blink_task.is_none() {
            self.reset_cursor_blink(cx);
        } else if !is_focused && self._blink_task.is_some() {
            self._blink_task = None;
            self.cursor_visible = false;
        }

        let bt = bezel_theme(cx);
        let font_family = if self.monospace {
            ui_font_mono(&bt)
        } else {
            ui_font_sans(&bt)
        };
        let zoom = crate::theme::app_zoom();
        let v_pad = container_vertical_padding(self.frameless);
        let scaled_min_h = px(f32::from(self.min_height) * zoom);
        let scaled_max_h = px(f32::from(self.max_height) * zoom);
        let (inner_min_h, inner_max_h) = inner_height_bounds(
            self.fill_height,
            self.frameless,
            self.min_height,
            self.max_height,
            zoom,
        );
        let entity_key = cx.entity_id().as_u64();
        let scroll_id = ElementId::Name(SharedString::from(format!(
            "text-area-scroll-{entity_key}"
        )));
        let overlay_id = SharedString::from(format!("text-area-sb-{entity_key}"));
        let highlight_spans = self.syntax_cache.spans_for(
            self.revision,
            self.syntax_language.as_deref(),
            &self.value,
        );
        let active_line_bg = bt.ink(if bt.appearance.is_dark() { 0.045 } else { 0.035 });
        let search_match_bg = bt.warning.opacity(0.24);
        let active_search_bg = bt.accent.opacity(0.35);
        let gutter_active_color = if bt.accent.s > 0.01 {
            bt.accent
        } else {
            bt.text
        };

        let scroll_container = div()
            .id(scroll_id)
            .when(self.fill_height, |el| el.flex_1().min_h_0().size_full())
            .when(!self.fill_height, |el| {
                el.w_full().min_h(inner_min_h).max_h(inner_max_h)
            })
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .child(TextAreaElement {
                view: cx.entity().clone(),
                focus_handle: self.focus_handle.clone(),
                scroll_handle: self.scroll_handle.clone(),
                scroll_to_caret: Rc::clone(&self.scroll_to_caret),
                value: SharedString::from(self.value.clone()),
                placeholder: self.placeholder.clone(),
                selected_range: self.selected_range.clone(),
                cursor_offset: self.cursor_offset(),
                marked_range: self.marked_range.clone(),
                search_highlights: self.search_highlights.clone(),
                active_search_highlight: self.active_search_highlight,
                font_size: self.effective_font_size(),
                font_family,
                text_color: bt.text,
                placeholder_color: bt.text_faint,
                selection_bg: bt.selection,
                cursor_color: bt.caret,
                search_match_bg,
                active_search_bg,
                highlight_spans,
                syntax_palette: bt.syntax.clone(),
                show_line_numbers: self.show_line_numbers,
                gutter_text_color: bt.text_faint,
                gutter_active_color,
                gutter_border_color: bt.border_faint,
                active_line_bg,
                is_focused,
                fill_height: self.fill_height,
                show_cursor: is_focused
                    && self.cursor_visible
                    && self.selected_range.is_empty(),
                min_content_height: inner_min_h,
                layout: Rc::clone(&self.layout),
            });

        let scroll_viewport = div()
            .relative()
            .when(self.fill_height, |el| {
                el.flex_1().min_h_0().size_full().flex().flex_col()
            })
            .when(!self.fill_height, |el| el.w_full())
            .child(scroll_container)
            .child(scroll::Overlay::new(
                overlay_id,
                &self.scroll_handle,
                Axis::Vertical,
            ));

        div()
            .when(self.fill_height, |el| {
                el.flex_1()
                    .min_h_0()
                    .size_full()
                    .flex()
                    .flex_col()
                    .when(!self.frameless, |el| el.bg(bt.bg))
            })
            .when(!self.fill_height && self.frameless, |el| {
                el.w_full()
                    .min_h(scaled_min_h)
                    .max_h(scaled_max_h)
                    .px(crate::theme::px(0.0))
                    .py(crate::theme::px(v_pad))
            })
            .when(!self.fill_height && !self.frameless, |el| {
                el.w_full()
                    .min_h(scaled_min_h)
                    .max_h(scaled_max_h)
                    .px(crate::theme::px(10.0))
                    .py(crate::theme::px(v_pad))
                    .rounded(crate::theme::px(BezelTheme::button_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(if is_focused {
                        bt.ring
                    } else {
                        bt.border
                    })
            })
            .cursor(CursorStyle::IBeam)
            .key_context("TextInput")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_select_all))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .on_mouse_move(cx.listener(Self::handle_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .child(scroll_viewport)
    }
}

struct TextAreaElement {
    view: Entity<TextArea>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    scroll_to_caret: Rc<Cell<bool>>,
    value: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    cursor_offset: usize,
    marked_range: Option<Range<usize>>,
    search_highlights: Vec<Range<usize>>,
    active_search_highlight: Option<usize>,
    font_size: Pixels,
    font_family: SharedString,
    text_color: Hsla,
    placeholder_color: Hsla,
    selection_bg: Hsla,
    cursor_color: Hsla,
    search_match_bg: Hsla,
    active_search_bg: Hsla,
    highlight_spans: Rc<Vec<(Range<usize>, HighlightKind)>>,
    syntax_palette: BezelSyntaxPalette,
    show_line_numbers: bool,
    gutter_text_color: Hsla,
    gutter_active_color: Hsla,
    gutter_border_color: Hsla,
    active_line_bg: Hsla,
    is_focused: bool,
    fill_height: bool,
    show_cursor: bool,
    min_content_height: Pixels,
    layout: Rc<RefCell<TextAreaLayout>>,
}

struct TextAreaPrepaint {
    visual_lines: Vec<VisualLine>,
    placeholder_line: Option<ShapedLine>,
    line_height: Pixels,
    gutter_width: Pixels,
    gutter_labels: Vec<(Point<Pixels>, ShapedLine)>,
    active_line_quads: Vec<Bounds<Pixels>>,
    search_match_quads: Vec<Bounds<Pixels>>,
    active_search_quads: Vec<Bounds<Pixels>>,
    selection_quads: Vec<Bounds<Pixels>>,
    cursor_quad: Option<Bounds<Pixels>>,
}

impl TextAreaElement {
    fn font(&self) -> Font {
        Font {
            family: self.font_family.clone(),
            features: Default::default(),
            fallbacks: None,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        }
    }

    fn line_height(&self) -> Pixels {
        px((f32::from(self.font_size) * 1.42).ceil())
    }

    fn gutter_width(&self) -> Pixels {
        compute_gutter_width(self.show_line_numbers, line_count_of(&self.value), self.font_size)
    }
}

impl Element for TextAreaElement {
    type RequestLayoutState = ();
    type PrepaintState = TextAreaPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        let value = self.value.clone();
        let font = self.font();
        let font_size = self.font_size;
        let line_height = self.line_height();
        let gutter_width = self.gutter_width();
        let text_color = self.text_color;
        let cursor_color = self.cursor_color;
        let marked_range = self.marked_range.clone();
        let min_content_height = self.min_content_height;
        let fill_height = self.fill_height;
        let scroll_handle = self.scroll_handle.clone();
        let layout = Rc::clone(&self.layout);

        let layout_id = window.request_measured_layout(
            style,
            move |known_dimensions, available_space, window, _cx| {
                let width = known_dimensions.width.unwrap_or_else(|| match available_space.width {
                    AvailableSpace::Definite(w) => w,
                    AvailableSpace::MinContent | AvailableSpace::MaxContent => px(320.0),
                });
                let wrap_width =
                    (width - gutter_width - px(RIGHT_SCROLLBAR_PADDING)).max(px(40.0));
                let visual_lines = shape_wrapped_lines(
                    &value,
                    wrap_width,
                    &font,
                    font_size,
                    line_height,
                    text_color,
                    None,
                    marked_range.as_ref(),
                    cursor_color,
                    window,
                );
                let natural_height = line_height * (visual_lines.len().max(1) as f32);
                let (min_h, used_viewport_h) = if fill_height {
                    let tracked_viewport_h = scroll_handle.bounds().size.height;
                    let viewport_height = if tracked_viewport_h > px(0.0) {
                        tracked_viewport_h
                    } else {
                        known_dimensions
                            .height
                            .or(match available_space.height {
                                AvailableSpace::Definite(h) if h > px(0.0) => Some(h),
                                _ => None,
                            })
                            .unwrap_or(px(0.0))
                    };
                    (min_content_height.max(viewport_height), viewport_height)
                } else {
                    (min_content_height, px(0.0))
                };
                layout.borrow_mut().last_layout_viewport_h = used_viewport_h;
                size(width, natural_height.max(min_h))
            },
        );
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let font = self.font();
        let line_height = self.line_height();
        let gutter_width = self.gutter_width();
        let text_origin_x = bounds.origin.x + gutter_width;
        let is_empty = self.value.is_empty();
        let wrap_width =
            (bounds.size.width - gutter_width - px(RIGHT_SCROLLBAR_PADDING)).max(px(40.0));
        let syntax = (!self.highlight_spans.is_empty()).then_some(SyntaxOverlay {
            spans: self.highlight_spans.as_slice(),
            palette: &self.syntax_palette,
        });

        let visual_lines = shape_wrapped_lines(
            &self.value,
            wrap_width,
            &font,
            self.font_size,
            line_height,
            self.text_color,
            syntax,
            self.marked_range.as_ref(),
            self.cursor_color,
            window,
        );

        let placeholder_line = if is_empty && !self.placeholder.is_empty() {
            let runs = vec![TextRun {
                len: self.placeholder.len(),
                font: font.clone(),
                color: self.placeholder_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            Some(window.text_system().shape_line(
                self.placeholder.clone(),
                self.font_size,
                &runs,
                None,
            ))
        } else {
            None
        };

        let active_logical_line = line_and_col_for_offset(&self.value, self.cursor_offset).0 + 1;

        let mut active_line_quads = Vec::new();
        if self.show_line_numbers {
            for row in &visual_lines {
                if row.logical_line == active_logical_line {
                    active_line_quads.push(Bounds::new(
                        point(bounds.origin.x, bounds.origin.y + row.y_offset),
                        size(bounds.size.width, line_height),
                    ));
                }
            }
        }

        let mut search_match_quads = Vec::new();
        let mut active_search_quads = Vec::new();
        if !is_empty && !self.search_highlights.is_empty() {
            for (idx, range) in self.search_highlights.iter().enumerate() {
                let start = clamp_char_boundary(&self.value, range.start);
                let end = clamp_char_boundary(&self.value, range.end).max(start);
                if start >= end {
                    continue;
                }
                let target = if self.active_search_highlight == Some(idx) {
                    &mut active_search_quads
                } else {
                    &mut search_match_quads
                };
                collect_range_quads(
                    start..end,
                    &visual_lines,
                    bounds,
                    text_origin_x,
                    line_height,
                    false,
                    target,
                );
            }
        }

        let mut selection_quads = Vec::new();
        if !is_empty && !self.selected_range.is_empty() {
            collect_range_quads(
                self.selected_range.clone(),
                &visual_lines,
                bounds,
                text_origin_x,
                line_height,
                true,
                &mut selection_quads,
            );
        }

        let caret_pos = visual_line_for_offset(&visual_lines, self.cursor_offset).map(|row| {
            let rel = self.cursor_offset.saturating_sub(row.byte_range.start);
            let x = row
                .shaped
                .as_ref()
                .map(|line| line.x_for_index(rel))
                .unwrap_or(px(0.0));
            (x, row.y_offset)
        });

        let natural_height = line_height * (visual_lines.len().max(1) as f32);
        let viewport_h = self.scroll_handle.bounds().size.height;
        let last_layout_viewport_h = self.layout.borrow().last_layout_viewport_h;
        if self.fill_height
            && viewport_h > px(0.0)
            && (f32::from(viewport_h) - f32::from(last_layout_viewport_h)).abs() > 0.5
            && natural_height.max(self.min_content_height) < viewport_h
        {
            window.on_next_frame(|window, _| window.refresh());
        }
        if self.scroll_to_caret.get()
            && let Some((_, caret_y)) = caret_pos
            && viewport_h > px(0.0)
        {
            self.scroll_to_caret.set(false);
            let current_offset = self.scroll_handle.offset();
            let scroll_top = -current_offset.y;
            let content_height = natural_height.max(self.min_content_height);
            let max_scroll = (content_height - viewport_h).max(px(0.0));
            let mut next_scroll_top = scroll_top;
            if caret_y < scroll_top {
                next_scroll_top = caret_y;
            } else if caret_y + line_height > scroll_top + viewport_h {
                next_scroll_top = caret_y + line_height - viewport_h;
            }
            next_scroll_top = next_scroll_top.clamp(px(0.0), max_scroll);
            if next_scroll_top != scroll_top {
                self.scroll_handle
                    .set_offset(point(current_offset.x, -next_scroll_top));
            }
        }

        let mut gutter_labels = Vec::new();
        if self.show_line_numbers {
            let gutter_font_size = (self.font_size - px(1.0)).max(px(10.0));
            let scroll_top = -self.scroll_handle.offset().y;
            let cull_margin = line_height * 6.0;
            let gutter_right_x = bounds.origin.x + gutter_width - px(12.0);
            for row in &visual_lines {
                if !row.is_logical_start {
                    continue;
                }
                if viewport_h > px(0.0)
                    && (row.y_offset + line_height < scroll_top - cull_margin
                        || row.y_offset > scroll_top + viewport_h + cull_margin)
                {
                    continue;
                }
                let label = row.logical_line.to_string();
                let color = if row.logical_line == active_logical_line {
                    self.gutter_active_color
                } else {
                    self.gutter_text_color
                };
                let runs = vec![TextRun {
                    len: label.len(),
                    font: font.clone(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let shaped_num = window.text_system().shape_line(
                    SharedString::from(label),
                    gutter_font_size,
                    &runs,
                    None,
                );
                let num_x = (gutter_right_x - shaped_num.width).max(bounds.origin.x + px(4.0));
                gutter_labels.push((point(num_x, bounds.origin.y + row.y_offset), shaped_num));
            }
        }

        let cursor_quad = if self.show_cursor {
            caret_pos.map(|(caret_x, caret_y)| {
                Bounds::new(
                    point(
                        text_origin_x + caret_x,
                        bounds.origin.y + caret_y + px(1.5),
                    ),
                    size(px(1.5), (line_height - px(3.0)).max(px(8.0))),
                )
            })
        } else {
            None
        };

        *self.layout.borrow_mut() = TextAreaLayout {
            bounds,
            line_height,
            gutter_width,
            visual_lines: visual_lines.clone(),
            last_layout_viewport_h,
        };

        TextAreaPrepaint {
            visual_lines,
            placeholder_line,
            line_height,
            gutter_width,
            gutter_labels,
            active_line_quads,
            search_match_quads,
            active_search_quads,
            selection_quads,
            cursor_quad,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.handle_input(
            &self.focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        let text_origin_x = bounds.origin.x + prepaint.gutter_width;
        let selection_color = if self.is_focused {
            self.selection_bg
        } else {
            let mut dimmed = self.selection_bg;
            dimmed.a *= 0.72;
            dimmed
        };

        window.with_content_mask(Some(ContentMask::new(bounds)), |window| {
            for row_bounds in &prepaint.active_line_quads {
                window.paint_quad(fill(*row_bounds, self.active_line_bg));
            }
            if self.show_line_numbers && prepaint.gutter_width > px(0.0) {
                let sep_x = bounds.origin.x + prepaint.gutter_width - px(6.0);
                window.paint_quad(fill(
                    Bounds::new(
                        point(sep_x, bounds.origin.y),
                        size(px(1.0), bounds.size.height),
                    ),
                    self.gutter_border_color,
                ));
                for (origin, shaped_num) in &prepaint.gutter_labels {
                    if let Err(err) = shaped_num.paint(
                        *origin,
                        prepaint.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    ) {
                        tracing::warn!(?err, "failed to paint text area line number");
                    }
                }
            }
            for match_bounds in &prepaint.search_match_quads {
                window.paint_quad(fill(*match_bounds, self.search_match_bg));
            }
            for active_bounds in &prepaint.active_search_quads {
                window.paint_quad(fill(*active_bounds, self.active_search_bg));
            }
            for sel_bounds in &prepaint.selection_quads {
                window.paint_quad(fill(*sel_bounds, selection_color));
            }
            if let Some(placeholder) = &prepaint.placeholder_line {
                if let Err(err) = placeholder.paint(
                    point(text_origin_x, bounds.origin.y),
                    prepaint.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                ) {
                    tracing::warn!(?err, "failed to paint text area placeholder");
                }
            } else {
                for row in &prepaint.visual_lines {
                    if let Some(shaped) = &row.shaped {
                        let origin = point(text_origin_x, bounds.origin.y + row.y_offset);
                        if let Err(err) = shaped.paint(
                            origin,
                            prepaint.line_height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        ) {
                            tracing::warn!(?err, "failed to paint text area line");
                        }
                    }
                }
            }
            if let Some(cursor_bounds) = prepaint.cursor_quad {
                window.paint_quad(fill(cursor_bounds, self.cursor_color));
            }
        });
    }
}

fn collect_range_quads(
    range: Range<usize>,
    visual_lines: &[VisualLine],
    bounds: Bounds<Pixels>,
    text_origin_x: Pixels,
    line_height: Pixels,
    include_newline_cap: bool,
    out: &mut Vec<Bounds<Pixels>>,
) {
    let sel_start = range.start;
    let sel_end = range.end;
    if sel_start >= sel_end || visual_lines.is_empty() {
        return;
    }
    let first_idx = visual_lines.partition_point(|row| row.byte_range.end < sel_start);
    for row in visual_lines.get(first_idx..).unwrap_or(&[]) {
        let row_start = row.byte_range.start;
        let row_end = row.byte_range.end;
        if row_start > sel_end {
            break;
        }
        let crosses_newline =
            include_newline_cap && row.is_logical_end && sel_end > row_end && sel_start <= row_end;
        let overlaps_row = sel_start < row_end && sel_end > row_start;
        if !overlaps_row && !crosses_newline {
            continue;
        }
        let local_start = sel_start.max(row_start).saturating_sub(row_start);
        let local_end = sel_end.min(row_end).saturating_sub(row_start);
        let start_x = row
            .shaped
            .as_ref()
            .map(|line| line.x_for_index(local_start))
            .unwrap_or(px(0.0));
        let mut end_x = row
            .shaped
            .as_ref()
            .map(|line| line.x_for_index(local_end))
            .unwrap_or(start_x);
        if crosses_newline {
            end_x += px(5.0);
        }
        let quad_width = (end_x - start_x).max(px(2.0));
        out.push(Bounds::new(
            point(text_origin_x + start_x, bounds.origin.y + row.y_offset),
            size(quad_width, line_height),
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn shape_wrapped_lines(
    text: &str,
    wrap_width: Pixels,
    font: &Font,
    font_size: Pixels,
    line_height: Pixels,
    text_color: Hsla,
    syntax: Option<SyntaxOverlay<'_>>,
    marked_range: Option<&Range<usize>>,
    underline_color: Hsla,
    window: &mut Window,
) -> Vec<VisualLine> {
    let spans = compute_line_spans(text);
    let mut visual_lines = Vec::with_capacity(spans.len());
    let mut row_index = 0usize;

    for (line_idx, span) in spans.into_iter().enumerate() {
        let logical_line = line_idx + 1;
        if span.start == span.end {
            visual_lines.push(VisualLine {
                byte_range: span.start..span.end,
                shaped: None,
                y_offset: line_height * (row_index as f32),
                is_logical_end: true,
                logical_line,
                is_logical_start: true,
            });
            row_index += 1;
            continue;
        }

        let mut cursor = span.start;
        let mut is_first_row = true;
        while cursor < span.end {
            let Some(remaining) = text.get(cursor..span.end) else {
                break;
            };
            let local_marked = marked_range.and_then(|r| {
                let s = r.start.max(cursor);
                let e = r.end.min(span.end);
                if s < e {
                    Some((s - cursor)..(e - cursor))
                } else {
                    None
                }
            });
            let runs = build_colored_runs(
                remaining,
                cursor,
                syntax,
                font.clone(),
                text_color,
                local_marked,
                underline_color,
            );
            let shaped = window.text_system().shape_line(
                SharedString::from(remaining.to_string()),
                font_size,
                &runs,
                None,
            );

            if shaped.width <= wrap_width || remaining.chars().count() <= 1 {
                visual_lines.push(VisualLine {
                    byte_range: cursor..span.end,
                    shaped: Some(shaped),
                    y_offset: line_height * (row_index as f32),
                    is_logical_end: true,
                    logical_line,
                    is_logical_start: is_first_row,
                });
                row_index += 1;
                break;
            }

            let mut raw_split =
                clamp_char_boundary(remaining, shaped.closest_index_for_x(wrap_width));
            if raw_split > 0 && shaped.x_for_index(raw_split) > wrap_width {
                raw_split = prev_char_boundary(remaining, raw_split);
            }
            if raw_split == 0 {
                raw_split = next_char_boundary(remaining, 0);
            }
            let split_len = find_wrap_break(remaining, raw_split);
            let slice_end = cursor + split_len;

            if slice_end >= span.end {
                visual_lines.push(VisualLine {
                    byte_range: cursor..span.end,
                    shaped: Some(shaped),
                    y_offset: line_height * (row_index as f32),
                    is_logical_end: true,
                    logical_line,
                    is_logical_start: is_first_row,
                });
                row_index += 1;
                break;
            }

            let Some(chunk) = text.get(cursor..slice_end) else {
                break;
            };
            let chunk_marked = marked_range.and_then(|r| {
                let s = r.start.max(cursor);
                let e = r.end.min(slice_end);
                if s < e {
                    Some((s - cursor)..(e - cursor))
                } else {
                    None
                }
            });
            let chunk_runs = build_colored_runs(
                chunk,
                cursor,
                syntax,
                font.clone(),
                text_color,
                chunk_marked,
                underline_color,
            );
            let chunk_shaped = window.text_system().shape_line(
                SharedString::from(chunk.to_string()),
                font_size,
                &chunk_runs,
                None,
            );
            visual_lines.push(VisualLine {
                byte_range: cursor..slice_end,
                shaped: Some(chunk_shaped),
                y_offset: line_height * (row_index as f32),
                is_logical_end: false,
                logical_line,
                is_logical_start: is_first_row,
            });
            row_index += 1;
            is_first_row = false;
            cursor = slice_end;
        }
    }

    visual_lines
}

fn find_wrap_break(remaining: &str, raw_split: usize) -> usize {
    let clamped = clamp_char_boundary(remaining, raw_split);
    if clamped == 0 {
        return next_char_boundary(remaining, 0);
    }
    if clamped >= remaining.len() {
        return remaining.len();
    }
    if let Some(prefix) = remaining.get(..clamped)
        && let Some((ws_idx, ws_ch)) = prefix
            .char_indices()
            .rev()
            .find(|(_, ch)| ch.is_whitespace())
    {
        let after_ws = ws_idx + ws_ch.len_utf8();
        if after_ws > 0 {
            return after_ws;
        }
    }
    clamped
}

fn visual_line_for_offset(visual_lines: &[VisualLine], offset: usize) -> Option<&VisualLine> {
    if visual_lines.is_empty() {
        return None;
    }
    let mut fallback = visual_lines.first();
    for row in visual_lines {
        if offset >= row.byte_range.start && offset <= row.byte_range.end {
            fallback = Some(row);
            if offset < row.byte_range.end || row.is_logical_end {
                return Some(row);
            }
        }
    }
    fallback.or_else(|| visual_lines.last())
}

fn compute_gutter_width(show_line_numbers: bool, line_count: usize, font_size: Pixels) -> Pixels {
    if !show_line_numbers {
        return px(0.0);
    }
    let digits = line_count.max(1).to_string().len().max(3);
    px((digits as f32) * (f32::from(font_size) * 0.62) + 22.0)
}

fn line_count_of(text: &str) -> usize {
    text.bytes().filter(|&b| b == b'\n').count() + 1
}

fn tab_indent_str(lang: Option<&str>) -> &'static str {
    match lang.map(str::to_ascii_lowercase).as_deref() {
        Some(
            "typescript" | "ts" | "tsx" | "javascript" | "js" | "jsx" | "json" | "yaml" | "yml"
            | "html" | "css" | "scss",
        ) => "  ",
        _ => "    ",
    }
}

fn leading_indent_at(text: &str, offset: usize) -> String {
    let clamped = clamp_char_boundary(text, offset);
    let line_start = line_start_for_offset(text, clamped);
    let Some(prefix) = text.get(line_start..clamped) else {
        return String::new();
    };
    prefix
        .chars()
        .take_while(|ch| *ch == ' ' || *ch == '\t')
        .collect()
}

fn map_fallback_syntax_kind(kind: SyntaxKind) -> Option<HighlightKind> {
    match kind {
        SyntaxKind::Plain => None,
        SyntaxKind::Keyword => Some(HighlightKind::Keyword),
        SyntaxKind::TypeName => Some(HighlightKind::TypeName),
        SyntaxKind::StringLit => Some(HighlightKind::String),
        SyntaxKind::Comment => Some(HighlightKind::Comment),
        SyntaxKind::Number => Some(HighlightKind::Number),
        SyntaxKind::Function => Some(HighlightKind::Function),
        SyntaxKind::Macro => Some(HighlightKind::MacroName),
    }
}

/// Sanitizes highlight spans into strictly sorted, non-overlapping, UTF-8 char-boundary ranges
/// within `0..text.len()`.
fn sanitize_highlight_spans(
    text: &str,
    mut raw: Vec<(Range<usize>, HighlightKind)>,
) -> Vec<(Range<usize>, HighlightKind)> {
    if text.is_empty() || raw.is_empty() {
        return Vec::new();
    }
    raw.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out = Vec::with_capacity(raw.len());
    let mut cursor = 0usize;
    for (range, kind) in raw {
        let start = clamp_char_boundary(text, range.start).max(cursor);
        let end = clamp_char_boundary(text, range.end);
        if start < end {
            out.push((start..end, kind));
            cursor = end;
        }
    }
    out
}

/// Highlights an entire document using `bezel_syntax` (tree-sitter) when a grammar is compiled in,
/// falling back cleanly to `term_core::tokenize_code_line` mapped onto `bezel::theme::HighlightKind`
/// for all remaining languages (JSON, TOML, YAML, Bash, Go, SQL, HTML, CSS, etc.).
fn compute_document_highlight_spans(
    text: &str,
    lang: &str,
) -> Vec<(Range<usize>, HighlightKind)> {
    if text.is_empty() || lang.is_empty() || lang == "text" {
        return Vec::new();
    }
    ensure_bezel_syntax_grammars();
    if let Some(spans) = bezel_syntax::highlight(text, lang) {
        return sanitize_highlight_spans(text, spans);
    }

    let mut out = Vec::new();
    for line_span in compute_line_spans(text) {
        if line_span.start == line_span.end {
            continue;
        }
        let Some(line_text) = text.get(line_span.start..line_span.end) else {
            continue;
        };
        let tokens = tokenize_code_line(line_text, lang);
        let mut local_pos = 0usize;
        for token in tokens {
            if token.text.is_empty() {
                continue;
            }
            let local_end =
                clamp_char_boundary(line_text, local_pos.saturating_add(token.text.len()));
            if local_end > local_pos {
                if let Some(kind) = map_fallback_syntax_kind(token.kind) {
                    let doc_start = line_span.start + local_pos;
                    let doc_end = line_span.start + local_end;
                    if text.is_char_boundary(doc_start) && text.is_char_boundary(doc_end) {
                        out.push((doc_start..doc_end, kind));
                    }
                }
                local_pos = local_end;
            }
        }
    }
    out
}

fn build_colored_runs(
    text: &str,
    slice_start_in_doc: usize,
    syntax: Option<SyntaxOverlay<'_>>,
    font: Font,
    default_color: Hsla,
    marked_range: Option<Range<usize>>,
    underline_color: Hsla,
) -> Vec<TextRun> {
    if text.is_empty() {
        return Vec::new();
    }
    let Some(SyntaxOverlay {
        spans: doc_spans,
        palette,
    }) = syntax.filter(|s| !s.spans.is_empty())
    else {
        return build_runs(text, font, default_color, marked_range, underline_color);
    };

    let marked_clamped = marked_range.map(|m| {
        let s = clamp_char_boundary(text, m.start);
        let e = clamp_char_boundary(text, m.end).max(s);
        s..e
    });
    let slice_end_in_doc = slice_start_in_doc.saturating_add(text.len());
    let first_idx = doc_spans.partition_point(|(r, _)| r.end <= slice_start_in_doc);
    let mut runs = Vec::new();
    let mut local_cursor = 0usize;

    for (span_range, kind) in doc_spans.get(first_idx..).unwrap_or(&[]) {
        if span_range.start >= slice_end_in_doc {
            break;
        }
        let raw_start = span_range.start.max(slice_start_in_doc) - slice_start_in_doc;
        let raw_end = span_range.end.min(slice_end_in_doc) - slice_start_in_doc;
        let seg_start = clamp_char_boundary(text, raw_start);
        let seg_end = clamp_char_boundary(text, raw_end).max(seg_start);
        if seg_start > local_cursor {
            push_run_with_marked(
                &mut runs,
                local_cursor..seg_start,
                &font,
                default_color,
                marked_clamped.as_ref(),
                underline_color,
            );
            local_cursor = seg_start;
        }
        if seg_end > local_cursor {
            push_run_with_marked(
                &mut runs,
                local_cursor..seg_end,
                &font,
                palette.color(*kind),
                marked_clamped.as_ref(),
                underline_color,
            );
            local_cursor = seg_end;
        }
    }

    if local_cursor < text.len() {
        push_run_with_marked(
            &mut runs,
            local_cursor..text.len(),
            &font,
            default_color,
            marked_clamped.as_ref(),
            underline_color,
        );
    }

    runs
}

fn push_run_with_marked(
    runs: &mut Vec<TextRun>,
    seg: Range<usize>,
    font: &Font,
    color: Hsla,
    marked: Option<&Range<usize>>,
    underline_color: Hsla,
) {
    if seg.start >= seg.end {
        return;
    }
    let Some(m) = marked else {
        runs.push(TextRun {
            len: seg.end - seg.start,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        return;
    };
    let overlap_start = seg.start.max(m.start);
    let overlap_end = seg.end.min(m.end);
    if overlap_start >= overlap_end {
        runs.push(TextRun {
            len: seg.end - seg.start,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        return;
    }
    if overlap_start > seg.start {
        runs.push(TextRun {
            len: overlap_start - seg.start,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs.push(TextRun {
        len: overlap_end - overlap_start,
        font: font.clone(),
        color,
        background_color: None,
        underline: Some(UnderlineStyle {
            thickness: px(1.5),
            color: Some(underline_color),
            wavy: false,
        }),
        strikethrough: None,
    });
    if seg.end > overlap_end {
        runs.push(TextRun {
            len: seg.end - overlap_end,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
}

fn build_runs(
    text: &str,
    font: Font,
    color: Hsla,
    marked_range: Option<Range<usize>>,
    underline_color: Hsla,
) -> Vec<TextRun> {
    let Some(marked) = marked_range else {
        return vec![TextRun {
            len: text.len(),
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    };

    let start = clamp_char_boundary(text, marked.start);
    let end = clamp_char_boundary(text, marked.end).max(start);
    let mut runs = Vec::new();
    if start > 0 {
        runs.push(TextRun {
            len: start,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    if end > start {
        runs.push(TextRun {
            len: end - start,
            font: font.clone(),
            color,
            background_color: None,
            underline: Some(UnderlineStyle {
                thickness: px(1.5),
                color: Some(underline_color),
                wavy: false,
            }),
            strikethrough: None,
        });
    }
    if end < text.len() {
        runs.push(TextRun {
            len: text.len() - end,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs
}

fn normalize_multiline(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn compute_line_spans(text: &str) -> Vec<LineSpan> {
    let mut spans = Vec::new();
    let mut start = 0;
    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            spans.push(LineSpan { start, end: idx });
            start = idx + 1;
        }
    }
    spans.push(LineSpan {
        start,
        end: text.len(),
    });
    spans
}

fn line_start_for_offset(text: &str, offset: usize) -> usize {
    let clamped = clamp_char_boundary(text, offset);
    text.get(..clamped)
        .and_then(|prefix| prefix.rfind('\n').map(|idx| idx + 1))
        .unwrap_or(0)
}

fn line_end_for_offset(text: &str, offset: usize) -> usize {
    let clamped = clamp_char_boundary(text, offset);
    text.get(clamped..)
        .and_then(|suffix| suffix.find('\n').map(|rel| clamped + rel))
        .unwrap_or(text.len())
}

fn line_and_col_for_offset(text: &str, offset: usize) -> (usize, usize) {
    let clamped = clamp_char_boundary(text, offset);
    let spans = compute_line_spans(text);
    for (line_idx, span) in spans.iter().enumerate() {
        if clamped >= span.start && clamped <= span.end {
            let col = text
                .get(span.start..clamped)
                .map(|slice| slice.chars().count())
                .unwrap_or(0);
            return (line_idx, col);
        }
    }
    (spans.len().saturating_sub(1), 0)
}

fn offset_for_line_and_col(text: &str, line_idx: usize, char_col: usize) -> usize {
    let spans = compute_line_spans(text);
    let Some(span) = spans
        .get(line_idx)
        .or_else(|| spans.last())
    else {
        return 0;
    };
    let Some(line_text) = text.get(span.start..span.end) else {
        return span.start;
    };
    line_text
        .char_indices()
        .nth(char_col)
        .map(|(rel, _)| span.start + rel)
        .unwrap_or(span.end)
}

fn move_vertical(
    text: &str,
    offset: usize,
    preferred_col: Option<usize>,
    delta_lines: isize,
) -> (usize, usize) {
    let (cur_line, cur_col) = line_and_col_for_offset(text, offset);
    let target_col = preferred_col.unwrap_or(cur_col);
    if delta_lines < 0 {
        let step = delta_lines.unsigned_abs();
        if cur_line == 0 {
            return (0, target_col);
        }
        let next_line = cur_line.saturating_sub(step);
        return (offset_for_line_and_col(text, next_line, target_col), target_col);
    }
    let spans = compute_line_spans(text);
    let last_line = spans.len().saturating_sub(1);
    if cur_line >= last_line {
        return (text.len(), target_col);
    }
    let next_line = cur_line.saturating_add(delta_lines as usize).min(last_line);
    (offset_for_line_and_col(text, next_line, target_col), target_col)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Space,
    Newline,
    Punct,
}

fn classify_char(ch: char) -> CharClass {
    if ch == '\n' || ch == '\r' {
        CharClass::Newline
    } else if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else if ch.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Punct
    }
}

fn word_range_at(text: &str, idx: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let clamped = clamp_char_boundary(text, idx);
    let pivot = if clamped < text.len() {
        clamped
    } else {
        prev_char_boundary(text, text.len())
    };
    let Some(pivot_char) = text.get(pivot..).and_then(|s| s.chars().next()) else {
        return 0..0;
    };
    let target_class = classify_char(pivot_char);
    if target_class == CharClass::Newline {
        return pivot..pivot;
    }

    let mut start = pivot;
    if let Some(prefix) = text.get(..pivot) {
        for (byte_idx, ch) in prefix.char_indices().rev() {
            if classify_char(ch) == target_class {
                start = byte_idx;
            } else {
                break;
            }
        }
    }

    let mut end = pivot + pivot_char.len_utf8();
    if let Some(suffix) = text.get(end..) {
        for (rel_idx, ch) in suffix.char_indices() {
            if classify_char(ch) == target_class {
                end = pivot + pivot_char.len_utf8() + rel_idx + ch.len_utf8();
            } else {
                break;
            }
        }
    }

    start..end
}

fn clamp_char_boundary(text: &str, offset: usize) -> usize {
    let mut idx = offset.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn prev_char_boundary(text: &str, offset: usize) -> usize {
    let clamped = clamp_char_boundary(text, offset);
    text.get(..clamped)
        .and_then(|s| s.char_indices().next_back())
        .map(|(idx, _)| idx)
        .unwrap_or(0)
}

fn next_char_boundary(text: &str, offset: usize) -> usize {
    let clamped = clamp_char_boundary(text, offset);
    if clamped >= text.len() {
        return text.len();
    }
    text.get(clamped..)
        .and_then(|s| s.chars().next())
        .map(|ch| clamped + ch.len_utf8())
        .unwrap_or(text.len())
}

fn prev_word_boundary(text: &str, offset: usize) -> usize {
    let clamped = clamp_char_boundary(text, offset);
    let Some(prefix) = text.get(..clamped) else {
        return 0;
    };
    let mut iter = prefix.char_indices().rev().peekable();
    while let Some(&(_, ch)) = iter.peek() {
        if ch.is_whitespace() || is_word_sep(ch) {
            iter.next();
        } else {
            break;
        }
    }
    let mut result = 0;
    for (idx, ch) in iter {
        if ch.is_whitespace() || is_word_sep(ch) {
            result = idx + ch.len_utf8();
            break;
        }
    }
    result
}

fn next_word_boundary(text: &str, offset: usize) -> usize {
    let clamped = clamp_char_boundary(text, offset);
    let Some(suffix) = text.get(clamped..) else {
        return text.len();
    };
    let mut iter = suffix.char_indices().peekable();
    while let Some(&(_, ch)) = iter.peek() {
        if ch.is_whitespace() || is_word_sep(ch) {
            iter.next();
        } else {
            break;
        }
    }
    for (rel_idx, ch) in iter {
        if ch.is_whitespace() || is_word_sep(ch) {
            return clamped + rel_idx;
        }
    }
    text.len()
}

fn is_word_sep(ch: char) -> bool {
    matches!(
        ch,
        '/' | '\\' | '.' | '-' | ':' | ',' | ';' | '(' | ')' | '[' | ']'
    )
}

fn utf16_offset_in_str(text: &str, utf16_offset: usize) -> usize {
    let mut count = 0;
    for (idx, ch) in text.char_indices() {
        if count >= utf16_offset {
            return idx;
        }
        count += ch.len_utf16();
    }
    text.len()
}

fn container_vertical_padding(frameless: bool) -> f32 {
    if frameless {
        FRAMELESS_VERTICAL_PADDING
    } else {
        VERTICAL_PADDING
    }
}

fn inner_height_bounds(
    fill_height: bool,
    frameless: bool,
    min_height: Pixels,
    max_height: Pixels,
    zoom: f32,
) -> (Pixels, Pixels) {
    let safe_zoom = if zoom.is_finite() { zoom.max(0.1) } else { 1.0 };
    let v_pad = container_vertical_padding(frameless) * safe_zoom;
    let scaled_min_h = px(f32::from(min_height) * safe_zoom);
    let scaled_max_h = px(f32::from(max_height) * safe_zoom);
    let inner_min_h = if fill_height {
        px(24.0 * safe_zoom)
    } else {
        (scaled_min_h - px(v_pad * 2.0)).max(px(20.0 * safe_zoom))
    };
    let inner_max_h = (scaled_max_h - px(v_pad * 2.0)).max(inner_min_h);
    (inner_min_h, inner_max_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiline_newline_normalization_preserves_lf() {
        assert_eq!(normalize_multiline("a\r\nb\rc\nd"), "a\nb\nc\nd");
        assert_eq!(normalize_multiline("line1\r\n\r\nline2"), "line1\n\nline2");
    }

    #[test]
    fn line_and_column_vertical_navigation_preserves_preferred_column() {
        let text = "hello world\nhi\nthird line here";
        // Start at col 8 on line 0 ('r' in "world")
        let start = offset_for_line_and_col(text, 0, 8);
        assert_eq!(line_and_col_for_offset(text, start), (0, 8));

        // Move down to short line "hi" -> clamps to col 2, remembers preferred_col = 8
        let (down1, pref1) = move_vertical(text, start, None, 1);
        assert_eq!(pref1, 8);
        assert_eq!(line_and_col_for_offset(text, down1), (1, 2));

        // Move down again to "third line here" -> restores col 8
        let (down2, pref2) = move_vertical(text, down1, Some(pref1), 1);
        assert_eq!(pref2, 8);
        assert_eq!(line_and_col_for_offset(text, down2), (2, 8));

        // Moving down past last line lands at end of buffer
        let (down3, _) = move_vertical(text, down2, Some(pref2), 1);
        assert_eq!(down3, text.len());

        // Moving up from first line lands at 0
        let (up0, _) = move_vertical(text, start, None, -1);
        assert_eq!(up0, 0);
    }

    #[test]
    fn line_start_and_end_helpers_handle_boundaries_and_empty_lines() {
        let text = "alpha\n\ngamma";
        assert_eq!(line_start_for_offset(text, 3), 0);
        assert_eq!(line_end_for_offset(text, 3), 5);
        // Empty middle line at byte 6
        assert_eq!(line_start_for_offset(text, 6), 6);
        assert_eq!(line_end_for_offset(text, 6), 6);
        // Third line "gamma" at bytes 7..12
        assert_eq!(line_start_for_offset(text, 9), 7);
        assert_eq!(line_end_for_offset(text, 9), 12);
    }

    #[test]
    fn word_range_at_respects_char_classes_and_does_not_cross_newlines() {
        let text = "foo bar\n  baz_1::qux";
        assert_eq!(&text[word_range_at(text, 4)], "bar");
        assert_eq!(&text[word_range_at(text, 0)], "foo");
        assert_eq!(&text[word_range_at(text, 3)], " ");
        // Newline stops selection cleanly
        assert_eq!(word_range_at(text, 7), 7..7);
        // Indentation spaces on second line don't merge with newline
        assert_eq!(&text[word_range_at(text, 8)], "  ");
        assert_eq!(&text[word_range_at(text, 10)], "baz_1");
        assert_eq!(&text[word_range_at(text, 15)], "::");
        assert_eq!(&text[word_range_at(text, 17)], "qux");
    }

    #[test]
    fn undo_history_roundtrips_branches_and_caps_at_64() {
        let mut history = UndoHistory::new(MAX_UNDO_HISTORY);
        for i in 0..75 {
            history.push(&format!("step {i}"), i..i);
        }
        assert_eq!(history.undo_stack.len(), MAX_UNDO_HISTORY);
        let prev = history.undo("step 75", 7..7);
        assert_eq!(
            prev,
            Some(UndoSnapshot {
                value: "step 74".to_string(),
                selected_range: 74..74,
            })
        );
        let redone = history.redo("step 74", 74..74);
        assert_eq!(
            redone,
            Some(UndoSnapshot {
                value: "step 75".to_string(),
                selected_range: 7..7,
            })
        );
        // Pushing after undo clears redo branch
        let _ = history.undo("step 75", 7..7);
        history.push("branched", 0..0);
        assert!(history.redo("branched", 0..0).is_none());
    }

    #[test]
    fn wrap_break_prefers_whitespace_and_always_advances() {
        assert_eq!(find_wrap_break("hello world again", 11), 6);
        assert_eq!(find_wrap_break("superlongword", 5), 5);
        assert_eq!(find_wrap_break("éa", 0), "é".len());
    }

    #[test]
    fn tab_indent_and_auto_indent_helpers_work_across_languages() {
        assert_eq!(tab_indent_str(Some("rust")), "    ");
        assert_eq!(tab_indent_str(Some("python")), "    ");
        assert_eq!(tab_indent_str(None), "    ");
        assert_eq!(tab_indent_str(Some("typescript")), "  ");
        assert_eq!(tab_indent_str(Some("ts")), "  ");
        assert_eq!(tab_indent_str(Some("javascript")), "  ");
        assert_eq!(tab_indent_str(Some("json")), "  ");
        assert_eq!(tab_indent_str(Some("yaml")), "  ");
        assert_eq!(tab_indent_str(Some("html")), "  ");
        assert_eq!(tab_indent_str(Some("css")), "  ");

        let code = "fn main() {\n    let x = 1;\n}";
        assert_eq!(leading_indent_at(code, 26), "    ");
        // Cursor at column 0 of indented line should not duplicate indentation
        assert_eq!(leading_indent_at(code, 12), "");
        assert_eq!(leading_indent_at(code, 14), "  ");
    }

    #[test]
    fn line_count_and_gutter_width_scale_cleanly() {
        assert_eq!(line_count_of(""), 1);
        assert_eq!(line_count_of("one"), 1);
        assert_eq!(line_count_of("a\nb\nc"), 3);
        assert_eq!(line_count_of("a\nb\n"), 3);

        assert_eq!(compute_gutter_width(false, 100, px(12.5)), px(0.0));
        let w_small = compute_gutter_width(true, 10, px(12.5));
        let w_large = compute_gutter_width(true, 10000, px(12.5));
        assert!(w_small > px(30.0));
        assert!(w_large > w_small);
    }

    #[test]
    fn syntax_colored_runs_cover_exact_byte_length_with_wrapping_and_ime() {
        let bt_dark = BezelTheme::dark();
        let bt_light = BezelTheme::light();
        let doc = "pub fn greet() {\n    let n: usize = 42;\n    println!(\"héllo 世界 🚀\", n);\n} // note";
        let spans = compute_document_highlight_spans(doc, "rust");
        assert!(!spans.is_empty());
        for (range, _) in &spans {
            assert!(doc.is_char_boundary(range.start));
            assert!(doc.is_char_boundary(range.end));
            assert!(range.start < range.end);
        }
        // Verify tree-sitter distinguishes keywords, types, constants, macros, strings, and comments
        assert!(spans.iter().any(|(_, k)| *k == HighlightKind::Keyword));
        assert!(spans.iter().any(|(_, k)| *k == HighlightKind::TypeBuiltin));
        assert!(spans.iter().any(|(_, k)| *k == HighlightKind::Constant));
        assert!(spans.iter().any(|(_, k)| *k == HighlightKind::MacroName));
        assert!(spans.iter().any(|(_, k)| *k == HighlightKind::String));
        assert!(spans.iter().any(|(_, k)| *k == HighlightKind::Comment));

        let font = Font {
            family: bt_dark.font_mono.clone(),
            features: Default::default(),
            fallbacks: None,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        };
        // Full document with IME marked range spanning across UTF-8 & tokens
        let runs_dark = build_colored_runs(
            doc,
            0,
            Some(SyntaxOverlay {
                spans: &spans,
                palette: &bt_dark.syntax,
            }),
            font.clone(),
            bt_dark.text,
            Some(4..24),
            bt_dark.caret,
        );
        assert_eq!(runs_dark.iter().map(|r| r.len).sum::<usize>(), doc.len());
        assert!(runs_dark.iter().any(|r| r.underline.is_some()));

        // Wrapped chunk in the middle of the third line with multi-byte UTF-8 chars
        let chunk_start = clamp_char_boundary(doc, 38);
        let chunk_end = clamp_char_boundary(doc, 68);
        let chunk = doc.get(chunk_start..chunk_end).unwrap_or("");
        let chunk_runs = build_colored_runs(
            chunk,
            chunk_start,
            Some(SyntaxOverlay {
                spans: &spans,
                palette: &bt_light.syntax,
            }),
            font,
            bt_light.text,
            None,
            bt_light.caret,
        );
        assert_eq!(
            chunk_runs.iter().map(|r| r.len).sum::<usize>(),
            chunk.len()
        );
    }

    #[test]
    fn bezel_syntax_cache_reuses_spans_for_same_revision_and_invalidates_on_change() {
        let mut cache = SyntaxHighlightCache::default();
        let src = "def add(a: int, b: int) -> int:\n    return a + b\n";
        let first = cache.spans_for(1, Some("python"), src);
        assert!(!first.is_empty());

        // Same revision + same language hits cache (exact Rc pointer reuse, no re-parse)
        let second = cache.spans_for(1, Some("python"), src);
        assert!(Rc::ptr_eq(&first, &second));

        // Bumping revision invalidates cache
        let edited = "def sub(a: int, b: int) -> int:\n    return a - b\n";
        let third = cache.spans_for(2, Some("python"), edited);
        assert!(!Rc::ptr_eq(&first, &third));
        assert!(!third.is_empty());

        // Switching language invalidates cache and supports fallback languages (e.g., YAML/JSON/SQL)
        let json_src = "{\n  \"name\": \"bezel\",\n  \"count\": 42\n}";
        let fourth = cache.spans_for(2, Some("json"), json_src);
        assert!(!Rc::ptr_eq(&third, &fourth));
        assert!(fourth.iter().any(|(_, k)| *k == HighlightKind::String));
        assert!(fourth.iter().any(|(_, k)| *k == HighlightKind::Number));

        // Plain text / None clears spans
        let plain = cache.spans_for(2, None, json_src);
        assert!(plain.is_empty());
    }

    #[test]
    fn sanitize_highlight_spans_handles_overlapping_and_mid_char_ranges() {
        let text = "a🦀b"; // 'a'=0..1, '🦀'=1..5, 'b'=5..6
        let raw = vec![
            (2..6, HighlightKind::String),
            (0..3, HighlightKind::Keyword),
            (4..100, HighlightKind::Comment),
        ];
        let clean = sanitize_highlight_spans(text, raw);
        let mut prev_end = 0;
        for (range, _) in &clean {
            assert!(text.is_char_boundary(range.start));
            assert!(text.is_char_boundary(range.end));
            assert!(range.start >= prev_end);
            assert!(range.start < range.end);
            prev_end = range.end;
        }
    }

    #[test]
    fn frameless_mode_uses_minimal_vertical_padding_and_preserves_zoom_bounds() {
        assert_eq!(container_vertical_padding(false), VERTICAL_PADDING);
        assert_eq!(container_vertical_padding(true), FRAMELESS_VERTICAL_PADDING);
        assert!(container_vertical_padding(true) < container_vertical_padding(false));

        let (framed_min, framed_max) =
            inner_height_bounds(false, false, px(52.0), px(200.0), 1.0);
        let (frameless_min, frameless_max) =
            inner_height_bounds(false, true, px(52.0), px(200.0), 1.0);
        assert_eq!(framed_min, px(36.0));
        assert_eq!(framed_max, px(184.0));
        assert_eq!(frameless_min, px(48.0));
        assert_eq!(frameless_max, px(196.0));

        // Zoom scaling across full 70%–175% range keeps inner bounds strictly ordered.
        for zoom in [0.70_f32, 1.0, 1.5, 1.75] {
            let (min_h, max_h) = inner_height_bounds(false, true, px(44.0), px(180.0), zoom);
            assert!(min_h >= px(20.0 * zoom));
            assert!(max_h >= min_h);
        }
    }

    #[test]
    fn parse_pasted_image_file_path_handles_plain_urls_quotes_and_escapes() {
        let base = std::env::temp_dir().join(format!(
            "term-emu-paste-img-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        assert!(std::fs::create_dir_all(&base).is_ok());

        let plain_path = base.join("img.png");
        let spaced_path = base.join("Screenshot 1.png");
        let escaped_target = base.join("Screen Shot 2026.png");
        let txt_path = base.join("notes.txt");
        let missing_path = base.join("missing.png");

        assert!(std::fs::write(&plain_path, b"png").is_ok());
        assert!(std::fs::write(&spaced_path, b"png").is_ok());
        assert!(std::fs::write(&escaped_target, b"png").is_ok());
        assert!(std::fs::write(&txt_path, b"hello").is_ok());

        // Plain path
        assert_eq!(
            parse_pasted_image_file_path(&plain_path.to_string_lossy()),
            Some(plain_path.clone())
        );

        // file:// URL with percent-encoded space
        let encoded_url = format!(
            "file://{}",
            spaced_path.to_string_lossy().replace(' ', "%20")
        );
        assert_eq!(
            parse_pasted_image_file_path(&encoded_url),
            Some(spaced_path.clone())
        );

        // Single-quoted and double-quoted paths
        let single_quoted = format!("'{}'", spaced_path.to_string_lossy());
        let double_quoted = format!("\"{}\"", spaced_path.to_string_lossy());
        assert_eq!(
            parse_pasted_image_file_path(&single_quoted),
            Some(spaced_path.clone())
        );
        assert_eq!(
            parse_pasted_image_file_path(&double_quoted),
            Some(spaced_path.clone())
        );

        // Shell-escaped spaces
        let shell_escaped = escaped_target.to_string_lossy().replace(' ', "\\ ");
        assert_eq!(
            parse_pasted_image_file_path(&shell_escaped),
            Some(escaped_target)
        );

        // Non-image file rejected
        assert_eq!(
            parse_pasted_image_file_path(&txt_path.to_string_lossy()),
            None
        );

        // Non-existent image path rejected
        assert_eq!(
            parse_pasted_image_file_path(&missing_path.to_string_lossy()),
            None
        );

        // Multi-line text rejected
        let multiline = format!(
            "{}\n{}",
            plain_path.to_string_lossy(),
            spaced_path.to_string_lossy()
        );
        assert_eq!(parse_pasted_image_file_path(&multiline), None);

        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Parses a single-line pasted local image path (`file://` URLs, quoted paths,
/// shell-escaped paths, or plain paths) and returns `Some(path)` only when it
/// points to an existing supported image file.
pub fn parse_pasted_image_file_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }

    let (unquoted, was_quoted) = if (trimmed.starts_with('\'') && trimmed.ends_with('\''))
        || (trimmed.starts_with('"') && trimmed.ends_with('"'))
    {
        if trimmed.len() < 2 {
            return None;
        }
        (&trimmed[1..trimmed.len() - 1], true)
    } else {
        (trimmed, false)
    };

    if unquoted.is_empty() {
        return None;
    }

    let is_file_url = unquoted.len() >= 7 && unquoted[..7].eq_ignore_ascii_case("file://");
    let candidate = if is_file_url {
        let rest = &unquoted[7..];
        let path_part = if rest.len() >= 10 && rest[..10].eq_ignore_ascii_case("localhost/") {
            &rest[9..]
        } else {
            rest
        };
        percent_decode_utf8(path_part)
    } else {
        unquoted.to_string()
    };

    let direct = PathBuf::from(&candidate);
    if is_supported_image_path(&direct) && direct.is_file() {
        return Some(direct);
    }

    if !was_quoted && !is_file_url && candidate.contains('\\') {
        let unescaped = unescape_shell_path(&candidate);
        let unescaped_path = PathBuf::from(unescaped);
        if is_supported_image_path(&unescaped_path) && unescaped_path.is_file() {
            return Some(unescaped_path);
        }
    }

    None
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    match String::from_utf8(out) {
        Ok(s) => s,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    }
}

fn unescape_shell_path(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next()
        {
            out.push(next);
            continue;
        }
        out.push(ch);
    }
    out
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
enum PasteboardMedia {
    FilePaths(Vec<PathBuf>),
    Image { bytes: Vec<u8>, mime_type: String },
}

#[cfg(target_os = "macos")]
fn read_macos_pasteboard_image_or_files(
    check_raw_images: bool,
    allow_tiff: bool,
) -> Option<PasteboardMedia> {
    use cocoa::base::{id, nil};
    use cocoa::foundation::NSString;
    use objc::runtime::{BOOL, Class, NO};
    use objc::{msg_send, sel, sel_impl};
    use std::ffi::CStr;
    use std::os::raw::c_char;

    struct OwnedNsObject(id);
    impl OwnedNsObject {
        unsafe fn from_str(text: &str) -> Option<Self> {
            let obj = unsafe { NSString::alloc(nil).init_str(text) };
            if obj.is_null() { None } else { Some(Self(obj)) }
        }
    }
    impl Drop for OwnedNsObject {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _: () = msg_send![self.0, release];
                }
                self.0 = nil;
            }
        }
    }

    struct AutoreleasePool(id);
    impl AutoreleasePool {
        fn new() -> Option<Self> {
            let cls = Class::get("NSAutoreleasePool")?;
            let pool: id = unsafe { msg_send![cls, new] };
            if pool.is_null() {
                None
            } else {
                Some(Self(pool))
            }
        }
    }
    impl Drop for AutoreleasePool {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _: () = msg_send![self.0, drain];
                }
                self.0 = nil;
            }
        }
    }

    unsafe fn ns_string_to_rust(ns_str: id) -> Option<String> {
        if ns_str.is_null() {
            return None;
        }
        let ptr: *const c_char = unsafe { msg_send![ns_str, UTF8String] };
        if ptr.is_null() {
            return None;
        }
        Some(unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned())
    }

    let _pool = AutoreleasePool::new();
    let pb_cls = Class::get("NSPasteboard")?;
    let pb: id = unsafe { msg_send![pb_cls, generalPasteboard] };
    if pb.is_null() {
        return None;
    }

    // 1. Inspect pasteboard items for `public.file-url` (handles Finder ⌘C on screenshots).
    if !check_raw_images {
        let items: id = unsafe { msg_send![pb, pasteboardItems] };
        let file_url_uti = unsafe { OwnedNsObject::from_str("public.file-url") }?;
        let nsurl_cls = Class::get("NSURL")?;
        if !items.is_null() {
            let count: usize = unsafe { msg_send![items, count] };
            let mut image_paths = Vec::new();
            for idx in 0..count {
                let item: id = unsafe { msg_send![items, objectAtIndex: idx] };
                if item.is_null() {
                    continue;
                }
                let url_str: id = unsafe { msg_send![item, stringForType: file_url_uti.0] };
                if url_str.is_null() {
                    continue;
                }
                let url: id = unsafe { msg_send![nsurl_cls, URLWithString: url_str] };
                if url.is_null() {
                    continue;
                }
                let is_file: BOOL = unsafe { msg_send![url, isFileURL] };
                if is_file == NO {
                    continue;
                }
                let file_path_url: id = unsafe { msg_send![url, filePathURL] };
                let resolved = if !file_path_url.is_null() {
                    file_path_url
                } else {
                    url
                };
                let path_ns: id = unsafe { msg_send![resolved, path] };
                if let Some(path_str) = unsafe { ns_string_to_rust(path_ns) } {
                    let path = PathBuf::from(path_str);
                    if is_supported_image_path(&path) && path.is_file() {
                        image_paths.push(path);
                    }
                }
            }
            if !image_paths.is_empty() {
                return Some(PasteboardMedia::FilePaths(image_paths));
            }
        }
        return None;
    }

    // 2. Inspect raw image UTIs on the pasteboard.
    const MAX_CLIPBOARD_IMAGE_READ: usize = 64 * 1024 * 1024;
    let image_utis: &[(&str, &str)] = if allow_tiff {
        &[
            ("public.png", "image/png"),
            ("public.jpeg", "image/jpeg"),
            ("org.webmproject.webp", "image/webp"),
            ("com.compuserve.gif", "image/gif"),
            ("public.tiff", "image/tiff"),
        ]
    } else {
        &[
            ("public.png", "image/png"),
            ("public.jpeg", "image/jpeg"),
            ("org.webmproject.webp", "image/webp"),
            ("com.compuserve.gif", "image/gif"),
        ]
    };

    for (uti, mime_type) in image_utis {
        let Some(uti_ns) = (unsafe { OwnedNsObject::from_str(uti) }) else {
            continue;
        };
        let data: id = unsafe { msg_send![pb, dataForType: uti_ns.0] };
        if data.is_null() {
            continue;
        }
        let len: usize = unsafe { msg_send![data, length] };
        let ptr: *const u8 = unsafe { msg_send![data, bytes] };
        if len > 0 && len <= MAX_CLIPBOARD_IMAGE_READ && !ptr.is_null() {
            let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
            return Some(PasteboardMedia::Image {
                bytes,
                mime_type: (*mime_type).to_string(),
            });
        }
    }

    None
}
