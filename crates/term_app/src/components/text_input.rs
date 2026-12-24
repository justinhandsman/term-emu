use crate::actions::{Copy, Cut, Paste, SelectAll};
use crate::theme::{bezel_theme, ui_font_sans};
use bezel::theme::Theme as BezelTheme;
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font,
    FontStyle, FontWeight, GlobalElementId, Hsla, InspectorElementId, InteractiveElement,
    IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Render, ShapedLine, SharedString, Style, Styled,
    Subscription, Task, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, div, fill, point, px,
    relative, size,
};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

const MAX_UNDO_HISTORY: usize = 64;
const MASK_CHAR: char = '•';

#[derive(Debug, Clone)]
pub enum TextInputEvent {
    Changed,
    Submit,
    Cancel,
    Tab,
    ShiftTab,
    MoveUp,
    MoveDown,
}

#[derive(Default)]
struct TextInputLayout {
    bounds: Bounds<Pixels>,
    shaped: Option<ShapedLine>,
    scroll_x: Pixels,
}

pub struct TextInput {
    value: String,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    focus_handle: FocusHandle,
    font_size: Pixels,
    font_weight: FontWeight,
    font_family: Option<SharedString>,
    text_color: Option<Hsla>,
    masked: bool,
    scroll_x: Pixels,
    undo_stack: Vec<(String, Range<usize>)>,
    redo_stack: Vec<(String, Range<usize>)>,
    cursor_visible: bool,
    selecting: bool,
    layout: Rc<RefCell<TextInputLayout>>,
    _blink_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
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
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            focus_handle,
            font_size: px(12.5),
            font_weight: FontWeight::NORMAL,
            font_family: None,
            text_color: None,
            masked: false,
            scroll_x: px(0.0),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            cursor_visible: true,
            selecting: false,
            layout: Rc::new(RefCell::new(TextInputLayout::default())),
            _blink_task: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn with_font_size(mut self, font_size: Pixels) -> Self {
        // Callers pass zoomed `crate::theme::px(...)`; store unscaled base size so live
        // app zoom changes rescale existing inputs without compounding.
        let zoom = crate::theme::app_zoom().max(0.1);
        self.font_size = px(f32::from(font_size) / zoom);
        self
    }

    fn effective_font_size(&self) -> Pixels {
        px(f32::from(self.font_size) * crate::theme::app_zoom())
    }

    pub fn with_font_weight(mut self, weight: FontWeight) -> Self {
        self.font_weight = weight;
        self
    }

    pub fn with_font_family(mut self, family: impl Into<SharedString>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    pub fn with_text_color(mut self, color: Hsla) -> Self {
        self.text_color = Some(color);
        self
    }

    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub fn set_value(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.value = normalize_single_line(&value.into());
        let len = self.value.len();
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        self.scroll_x = px(0.0);
        self.layout.borrow_mut().scroll_x = px(0.0);
        self.undo_stack.clear();
        self.redo_stack.clear();
        cx.notify();
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.value.len();
        self.selection_reversed = false;
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.scroll_x = px(0.0);
        self.layout.borrow_mut().scroll_x = px(0.0);
        if !self.value.is_empty() {
            self.value.clear();
            self.selected_range = 0..0;
            self.selection_reversed = false;
            self.marked_range = None;
            self.undo_stack.clear();
            self.redo_stack.clear();
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.reset_cursor_blink(cx);
        cx.notify();
    }

    fn reset_cursor_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_visible = true;
        self._blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let res = this.update(cx, |input, cx| {
                    input.cursor_visible = !input.cursor_visible;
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

    fn push_undo_snapshot(&mut self) {
        push_history_snapshot(
            &mut self.undo_stack,
            &mut self.redo_stack,
            self.value.clone(),
            self.selected_range.clone(),
        );
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some((prev_value, prev_range)) = pop_history_snapshot(
            &mut self.undo_stack,
            &mut self.redo_stack,
            self.value.clone(),
            self.selected_range.clone(),
        ) {
            self.value = prev_value;
            let start = clamp_char_boundary(&self.value, prev_range.start);
            let end = clamp_char_boundary(&self.value, prev_range.end).max(start);
            self.selected_range = start..end;
            self.selection_reversed = false;
            self.marked_range = None;
            self.reset_cursor_blink(cx);
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some((next_value, next_range)) = pop_history_snapshot(
            &mut self.redo_stack,
            &mut self.undo_stack,
            self.value.clone(),
            self.selected_range.clone(),
        ) {
            self.value = next_value;
            let start = clamp_char_boundary(&self.value, next_range.start);
            let end = clamp_char_boundary(&self.value, next_range.end).max(start);
            self.selected_range = start..end;
            self.selection_reversed = false;
            self.marked_range = None;
            self.reset_cursor_blink(cx);
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn move_to(&mut self, offset: usize, extend: bool, cx: &mut Context<Self>) {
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
        self.reset_cursor_blink(cx);
        cx.notify();
    }

    fn replace_utf8_range(&mut self, range: Range<usize>, new_text: &str, cx: &mut Context<Self>) {
        let start = clamp_char_boundary(&self.value, range.start);
        let end = clamp_char_boundary(&self.value, range.end).max(start);
        let sanitized = normalize_single_line(new_text);
        if start == end && sanitized.is_empty() && self.marked_range.is_none() {
            return;
        }
        self.push_undo_snapshot();
        self.value.replace_range(start..end, &sanitized);
        let next = start + sanitized.len();
        self.selected_range = next..next;
        self.selection_reversed = false;
        self.marked_range = None;
        self.reset_cursor_blink(cx);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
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
        if self.masked {
            return;
        }
        if let Some(text) = self.selected_slice() {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        }
    }

    fn cut_selection(&mut self, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        if let Some(text) = self.selected_slice().map(str::to_string) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            let range = self.selected_range.clone();
            self.replace_utf8_range(range, "", cx);
        }
    }

    fn paste_from_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard()
            && let Some(text) = item.text()
        {
            let range = self
                .marked_range
                .clone()
                .unwrap_or_else(|| self.selected_range.clone());
            self.replace_utf8_range(range, &text, cx);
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
                    self.move_to(0, keystroke.modifiers.shift, cx);
                    cx.stop_propagation();
                }
                "right" => {
                    self.move_to(self.value.len(), keystroke.modifiers.shift, cx);
                    cx.stop_propagation();
                }
                "backspace" => {
                    let end = self.cursor_offset();
                    let range = if !self.selected_range.is_empty() {
                        self.selected_range.clone()
                    } else {
                        0..end
                    };
                    if !range.is_empty() {
                        self.replace_utf8_range(range, "", cx);
                    }
                    cx.stop_propagation();
                }
                "w" | "d" | "t" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                    // Prevent destructive global pane/tab shortcuts from leaking out of a focused input.
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }

        match keystroke.key.as_str() {
            "escape" => {
                cx.emit(TextInputEvent::Cancel);
                cx.stop_propagation();
            }
            "enter" => {
                cx.emit(TextInputEvent::Submit);
                cx.stop_propagation();
            }
            "tab" => {
                if keystroke.modifiers.shift {
                    cx.emit(TextInputEvent::ShiftTab);
                } else {
                    cx.emit(TextInputEvent::Tab);
                }
                cx.stop_propagation();
            }
            "up" => {
                cx.emit(TextInputEvent::MoveUp);
                cx.stop_propagation();
            }
            "down" => {
                cx.emit(TextInputEvent::MoveDown);
                cx.stop_propagation();
            }
            "left" => {
                if !self.selected_range.is_empty() && !keystroke.modifiers.shift {
                    self.move_to(self.selected_range.start, false, cx);
                } else {
                    let target = if keystroke.modifiers.alt {
                        prev_word_boundary(&self.value, self.cursor_offset())
                    } else {
                        prev_char_boundary(&self.value, self.cursor_offset())
                    };
                    self.move_to(target, keystroke.modifiers.shift, cx);
                }
                cx.stop_propagation();
            }
            "right" => {
                if !self.selected_range.is_empty() && !keystroke.modifiers.shift {
                    self.move_to(self.selected_range.end, false, cx);
                } else {
                    let target = if keystroke.modifiers.alt {
                        next_word_boundary(&self.value, self.cursor_offset())
                    } else {
                        next_char_boundary(&self.value, self.cursor_offset())
                    };
                    self.move_to(target, keystroke.modifiers.shift, cx);
                }
                cx.stop_propagation();
            }
            "home" => {
                self.move_to(0, keystroke.modifiers.shift, cx);
                cx.stop_propagation();
            }
            "end" => {
                self.move_to(self.value.len(), keystroke.modifiers.shift, cx);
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
                    "a" => self.move_to(0, keystroke.modifiers.shift, cx),
                    "e" => self.move_to(self.value.len(), keystroke.modifiers.shift, cx),
                    "u" => {
                        let cur = self.cursor_offset();
                        if cur > 0 {
                            self.replace_utf8_range(0..cur, "", cx);
                        }
                    }
                    "k" => {
                        let cur = self.cursor_offset();
                        let len = self.value.len();
                        if cur < len {
                            self.replace_utf8_range(cur..len, "", cx);
                        }
                    }
                    "w" => {
                        let cur = self.cursor_offset();
                        let start = prev_word_boundary(&self.value, cur);
                        if start < cur {
                            self.replace_utf8_range(start..cur, "", cx);
                        }
                    }
                    "p" => cx.emit(TextInputEvent::MoveUp),
                    "n" => cx.emit(TextInputEvent::MoveDown),
                    _ => {}
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        if self.value.is_empty() {
            return 0;
        }
        let layout = self.layout.borrow();
        let Some(shaped) = &layout.shaped else {
            return self.value.len();
        };
        let local_x = position.x - layout.bounds.origin.x + layout.scroll_x;
        let display_idx = shaped.closest_index_for_x(local_x.max(px(0.0)));
        display_byte_to_value_byte(&self.value, display_idx, self.masked)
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
        if event.click_count >= 3 {
            self.selected_range = 0..self.value.len();
            self.selection_reversed = false;
        } else if event.click_count == 2 {
            self.selected_range = if self.masked {
                0..self.value.len()
            } else {
                word_range_at(&self.value, idx)
            };
            self.selection_reversed = false;
        } else {
            self.move_to(idx, event.modifiers.shift, cx);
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
            self.move_to(idx, true, cx);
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

impl EntityInputHandler for TextInput {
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
        let sanitized = normalize_single_line(new_text);
        self.value.replace_range(start..end, &sanitized);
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
        cx.emit(TextInputEvent::Changed);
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
        let display_range = display_range_for_value_range(&self.value, &range, self.masked);
        let start_x = layout
            .shaped
            .as_ref()
            .map(|line| line.x_for_index(display_range.start))
            .unwrap_or(px(0.0));
        let end_x = layout
            .shaped
            .as_ref()
            .map(|line| line.x_for_index(display_range.end))
            .unwrap_or(start_x + px(4.0));
        let origin_x = element_bounds.origin.x + start_x - layout.scroll_x;
        let width = (end_x - start_x).max(px(2.0));
        Some(Bounds::new(
            point(origin_x, element_bounds.origin.y),
            size(width, element_bounds.size.height),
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

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_focused = self.focus_handle.is_focused(window);
        if is_focused && self._blink_task.is_none() {
            self.reset_cursor_blink(cx);
        } else if !is_focused && self._blink_task.is_some() {
            self._blink_task = None;
            self.cursor_visible = false;
        }

        // Sync persisted horizontal scroll offset from the previous prepaint layout pass.
        self.scroll_x = self.layout.borrow().scroll_x;

        let bt = bezel_theme(cx);
        let text_color = self.text_color.unwrap_or(bt.text);
        let font_family = self
            .font_family
            .clone()
            .unwrap_or_else(|| ui_font_sans(&bt));

        let font_size = self.effective_font_size();
        let line_height = text_input_line_height(font_size);

        div()
            .w_full()
            .h_full()
            .min_h(line_height)
            .flex()
            .items_center()
            .overflow_hidden()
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
            .child(TextInputElement {
                view: cx.entity().clone(),
                focus_handle: self.focus_handle.clone(),
                value: SharedString::from(self.value.clone()),
                placeholder: self.placeholder.clone(),
                selected_range: self.selected_range.clone(),
                cursor_offset: self.cursor_offset(),
                marked_range: self.marked_range.clone(),
                font_size,
                font_weight: self.font_weight,
                font_family,
                masked: self.masked,
                is_focused,
                scroll_x: self.scroll_x,
                text_color,
                placeholder_color: bt.text_faint,
                selection_bg: bt.selection,
                cursor_color: bt.caret,
                show_cursor: is_focused && self.cursor_visible && self.selected_range.is_empty(),
                layout: Rc::clone(&self.layout),
            })
    }
}

struct TextInputElement {
    view: Entity<TextInput>,
    focus_handle: FocusHandle,
    value: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    cursor_offset: usize,
    marked_range: Option<Range<usize>>,
    font_size: Pixels,
    font_weight: FontWeight,
    font_family: SharedString,
    masked: bool,
    is_focused: bool,
    scroll_x: Pixels,
    text_color: Hsla,
    placeholder_color: Hsla,
    selection_bg: Hsla,
    cursor_color: Hsla,
    show_cursor: bool,
    layout: Rc<RefCell<TextInputLayout>>,
}

struct TextInputPrepaint {
    shaped: Option<ShapedLine>,
    line_origin: Point<Pixels>,
    line_height: Pixels,
    selection_quad: Option<Bounds<Pixels>>,
    cursor_quad: Option<Bounds<Pixels>>,
}

impl Element for TextInputElement {
    type RequestLayoutState = ();
    type PrepaintState = TextInputPrepaint;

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
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        style.min_size.height = text_input_line_height(self.font_size).into();
        (window.request_layout(style, [], cx), ())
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
        let font = Font {
            family: self.font_family.clone(),
            features: Default::default(),
            fallbacks: None,
            weight: self.font_weight,
            style: FontStyle::Normal,
        };
        let line_height = text_input_line_height(self.font_size);
        let y_offset = ((bounds.size.height - line_height) * 0.5).max(px(0.0));

        let is_empty = self.value.is_empty();
        let display_text = if is_empty {
            self.placeholder.clone()
        } else if self.masked {
            SharedString::from(MASK_CHAR.to_string().repeat(self.value.chars().count()))
        } else {
            self.value.clone()
        };

        let display_marked_range = if is_empty {
            None
        } else {
            self.marked_range
                .as_ref()
                .map(|r| display_range_for_value_range(&self.value, r, self.masked))
        };

        let shaped = if display_text.is_empty() {
            None
        } else {
            let runs = build_runs(
                &display_text,
                font,
                if is_empty {
                    self.placeholder_color
                } else {
                    self.text_color
                },
                display_marked_range,
                self.cursor_color,
            );
            Some(
                window
                    .text_system()
                    .shape_line(display_text, self.font_size, &runs, None),
            )
        };

        let display_cursor_offset =
            value_byte_to_display_byte(&self.value, self.cursor_offset, self.masked);

        let caret_x = if is_empty {
            px(0.0)
        } else {
            shaped
                .as_ref()
                .map(|line| line.x_for_index(display_cursor_offset))
                .unwrap_or(px(0.0))
        };

        let total_line_width = if is_empty {
            px(0.0)
        } else {
            shaped.as_ref().map(|line| line.width).unwrap_or(px(0.0))
        };

        let visible_width = (bounds.size.width - px(2.0)).max(px(1.0));
        let scroll_x = compute_scroll_x(
            self.scroll_x,
            caret_x,
            visible_width,
            total_line_width,
            self.is_focused,
        );

        let selection_quad = if self.is_focused && !is_empty && !self.selected_range.is_empty() {
            let display_sel =
                display_range_for_value_range(&self.value, &self.selected_range, self.masked);
            shaped.as_ref().map(|line| {
                let start_x = line.x_for_index(display_sel.start);
                let end_x = line.x_for_index(display_sel.end);
                Bounds::new(
                    point(bounds.origin.x + start_x - scroll_x, bounds.origin.y + y_offset),
                    size((end_x - start_x).max(px(2.0)), line_height),
                )
            })
        } else {
            None
        };

        let cursor_quad = if self.show_cursor {
            Some(Bounds::new(
                point(
                    bounds.origin.x + caret_x - scroll_x,
                    bounds.origin.y + y_offset + px(1.0),
                ),
                size(px(1.5), (line_height - px(2.0)).max(px(8.0))),
            ))
        } else {
            None
        };

        *self.layout.borrow_mut() = TextInputLayout {
            bounds,
            shaped: if is_empty { None } else { shaped.clone() },
            scroll_x,
        };

        TextInputPrepaint {
            shaped,
            line_origin: point(bounds.origin.x - scroll_x, bounds.origin.y + y_offset),
            line_height,
            selection_quad,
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

        window.with_content_mask(Some(ContentMask::new(bounds)), |window| {
            if let Some(sel_bounds) = prepaint.selection_quad {
                window.paint_quad(fill(sel_bounds, self.selection_bg));
            }
            if let Some(shaped) = &prepaint.shaped
                && let Err(err) = shaped.paint(
                    prepaint.line_origin,
                    prepaint.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
            {
                tracing::warn!(?err, "failed to paint text input line");
            }
            if let Some(cursor_bounds) = prepaint.cursor_quad {
                window.paint_quad(fill(cursor_bounds, self.cursor_color));
            }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Space,
    Punct,
}

fn classify_char(ch: char) -> CharClass {
    if ch.is_alphanumeric() || ch == '_' {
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

fn compute_scroll_x(
    current_scroll_x: Pixels,
    caret_x: Pixels,
    visible_width: Pixels,
    total_line_width: Pixels,
    is_focused: bool,
) -> Pixels {
    let mut scroll_x = current_scroll_x;
    let margin = px(8.0).min(visible_width * 0.25);
    if is_focused {
        if caret_x < scroll_x {
            scroll_x = (caret_x - margin).max(px(0.0));
        } else if caret_x > scroll_x + visible_width - margin {
            scroll_x = caret_x - visible_width + margin;
        }
    }
    let max_scroll = (total_line_width - visible_width).max(px(0.0));
    scroll_x.clamp(px(0.0), max_scroll)
}

fn normalize_single_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

fn value_byte_to_display_byte(value: &str, value_byte: usize, masked: bool) -> usize {
    let clamped = clamp_char_boundary(value, value_byte);
    if !masked {
        return clamped;
    }
    let char_count = value
        .get(..clamped)
        .map(|s| s.chars().count())
        .unwrap_or(0);
    char_count * MASK_CHAR.len_utf8()
}

fn display_byte_to_value_byte(value: &str, display_byte: usize, masked: bool) -> usize {
    if !masked {
        return clamp_char_boundary(value, display_byte);
    }
    let mask_len = MASK_CHAR.len_utf8();
    let char_idx = display_byte / mask_len;
    value
        .char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(value.len())
}

fn display_range_for_value_range(
    value: &str,
    range: &Range<usize>,
    masked: bool,
) -> Range<usize> {
    let start = value_byte_to_display_byte(value, range.start, masked);
    let end = value_byte_to_display_byte(value, range.end, masked).max(start);
    start..end
}

fn push_history_snapshot(
    undo_stack: &mut Vec<(String, Range<usize>)>,
    redo_stack: &mut Vec<(String, Range<usize>)>,
    value: String,
    selected_range: Range<usize>,
) {
    let snapshot = (value, selected_range);
    if undo_stack.last() == Some(&snapshot) {
        return;
    }
    if undo_stack.len() >= MAX_UNDO_HISTORY {
        undo_stack.remove(0);
    }
    undo_stack.push(snapshot);
    redo_stack.clear();
}

fn pop_history_snapshot(
    source_stack: &mut Vec<(String, Range<usize>)>,
    opposite_stack: &mut Vec<(String, Range<usize>)>,
    current_value: String,
    current_range: Range<usize>,
) -> Option<(String, Range<usize>)> {
    let restored = source_stack.pop()?;
    if opposite_stack.len() >= MAX_UNDO_HISTORY {
        opposite_stack.remove(0);
    }
    opposite_stack.push((current_value, current_range));
    Some(restored)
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

fn text_input_line_height(font_size: Pixels) -> Pixels {
    px((f32::from(font_size) * 1.35).ceil().max(12.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_input_line_height_prevents_zero_height_collapse() {
        assert_eq!(text_input_line_height(px(12.0)), px(17.0));
        assert_eq!(text_input_line_height(px(14.0)), px(19.0));
        assert!(f32::from(text_input_line_height(px(0.0))) >= 12.0);
    }

    #[test]
    fn word_range_at_selects_contiguous_char_class_only() {
        let text = "foo bar";
        assert_eq!(&text[word_range_at(text, 4)], "bar");
        assert_eq!(&text[word_range_at(text, 5)], "bar");
        assert_eq!(&text[word_range_at(text, 0)], "foo");
        assert_eq!(&text[word_range_at(text, 3)], " ");
        assert_eq!(&text[word_range_at(text, text.len())], "bar");

        let code = "foo_bar::baz()";
        assert_eq!(&code[word_range_at(code, 2)], "foo_bar");
        assert_eq!(&code[word_range_at(code, 7)], "::");
        assert_eq!(&code[word_range_at(code, 10)], "baz");
        assert_eq!(&code[word_range_at(code, 12)], "()");
        assert_eq!(word_range_at("", 0), 0..0);
    }

    #[test]
    fn normalize_single_line_replaces_newlines_with_single_space() {
        assert_eq!(normalize_single_line("hello\r\nworld"), "hello world");
        assert_eq!(normalize_single_line("hello\nworld"), "hello world");
        assert_eq!(normalize_single_line("hello\rworld"), "hello world");
        assert_eq!(normalize_single_line("a\r\nb\nc"), "a b c");
    }

    #[test]
    fn compute_scroll_x_scrolls_minimally_and_preserves_unfocused_origin() {
        // Unfocused pre-filled input stays at scroll_x = 0 even if caret is at end.
        assert_eq!(
            compute_scroll_x(px(0.0), px(300.0), px(120.0), px(300.0), false),
            px(0.0)
        );
        // Focused input with caret inside visible range does not move scroll_x.
        assert_eq!(
            compute_scroll_x(px(40.0), px(80.0), px(120.0), px(300.0), true),
            px(40.0)
        );
        // Caret moving past right edge scrolls minimally.
        assert_eq!(
            compute_scroll_x(px(0.0), px(140.0), px(120.0), px(300.0), true),
            px(28.0)
        );
        // Caret moving past left edge scrolls back minimally.
        assert_eq!(
            compute_scroll_x(px(60.0), px(40.0), px(120.0), px(300.0), true),
            px(32.0)
        );
        // Clamped to max scroll when total line width shrinks.
        assert_eq!(
            compute_scroll_x(px(200.0), px(150.0), px(120.0), px(180.0), true),
            px(60.0)
        );
    }

    #[test]
    fn masked_byte_mapping_handles_multibyte_utf8() {
        let secret = "päss🔑!";
        let mask_len = MASK_CHAR.len_utf8();
        for (char_i, (byte_i, _)) in secret.char_indices().enumerate() {
            let display_byte = value_byte_to_display_byte(secret, byte_i, true);
            assert_eq!(display_byte, char_i * mask_len);
            assert_eq!(display_byte_to_value_byte(secret, display_byte, true), byte_i);
        }
        let end_display = value_byte_to_display_byte(secret, secret.len(), true);
        assert_eq!(end_display, secret.chars().count() * mask_len);
        assert_eq!(
            display_byte_to_value_byte(secret, end_display, true),
            secret.len()
        );
    }

    #[test]
    fn undo_redo_history_caps_at_64_and_roundtrips() {
        let mut undo = Vec::new();
        let mut redo = Vec::new();
        for i in 0..80 {
            push_history_snapshot(&mut undo, &mut redo, format!("v{i}"), i..i);
        }
        assert_eq!(undo.len(), MAX_UNDO_HISTORY);
        assert_eq!(undo.first().map(|(s, _)| s.as_str()), Some("v16"));
        assert_eq!(undo.last().map(|(s, _)| s.as_str()), Some("v79"));

        let restored = pop_history_snapshot(&mut undo, &mut redo, "v80".to_string(), 3..3);
        assert_eq!(restored, Some(("v79".to_string(), 79..79)));
        assert_eq!(redo.last(), Some(&("v80".to_string(), 3..3)));

        let redone = pop_history_snapshot(&mut redo, &mut undo, "v79".to_string(), 79..79);
        assert_eq!(redone, Some(("v80".to_string(), 3..3)));
    }
}
