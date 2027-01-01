use crate::theme::{AppThemeState, ThemeTokens, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{
    Backspace, Copy, Delete, DeleteToBeginningOfLine, DeleteToEndOfLine, DeleteToNextWordEnd,
    DeleteToPreviousWordStart, Editor, EditorState, HighlightStyleResolver, Indent, InputEdit,
    InputEvent, InputHighlighter, MoveDown, MoveEnd, MoveHome, MoveLeft, MovePageDown, MovePageUp,
    MoveRight, MoveToEnd, MoveToNextWord, MoveToPreviousWord, MoveToStart, MoveUp, Outdent, Paste,
    Position, Redo, Search, SelectAll, TabSize, Undo,
};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Rope, RopeExt as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Action, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, HighlightStyle, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    Keystroke, MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div,
};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use term_core::{
    EditorKeymap, FileViewerContent, PaneId, load_directory_for_viewer, load_file_for_viewer,
};

#[derive(Debug, Clone)]
pub enum FilePreviewEvent {
    Focused(PaneId),
    Saved { filename: String },
    SaveError { message: String },
    CloseRequested(PaneId),
    CycleKeymap,
    OpenPath(PathBuf),
    PathChanged { pane_id: PaneId, path: PathBuf },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalSubMode {
    Normal,
    Insert,
    Visual,
    VisualLine,
    Command,
}

#[derive(Debug, Clone)]
struct EditorKeymapRuntime {
    last_keymap: EditorKeymap,
    modal_mode: ModalSubMode,
    pending_count: Option<usize>,
    pending_op: Option<char>,
    visual_anchor: Option<usize>,
    yank_linewise: bool,
    command_buf: String,
    emacs_mark: Option<usize>,
    emacs_ctrl_x: bool,
    status_hint: Option<String>,
}

impl EditorKeymapRuntime {
    fn new(keymap: EditorKeymap) -> Self {
        Self {
            last_keymap: keymap,
            modal_mode: match keymap {
                EditorKeymap::Vim | EditorKeymap::Helix => ModalSubMode::Normal,
                EditorKeymap::Direct | EditorKeymap::Emacs | EditorKeymap::Nano => {
                    ModalSubMode::Insert
                }
            },
            pending_count: None,
            pending_op: None,
            visual_anchor: None,
            yank_linewise: false,
            command_buf: String::new(),
            emacs_mark: None,
            emacs_ctrl_x: false,
            status_hint: None,
        }
    }

    fn sync_keymap(&mut self, keymap: EditorKeymap) {
        if self.last_keymap != keymap {
            *self = Self::new(keymap);
        }
    }

    fn clear_pending(&mut self) {
        self.pending_count = None;
        self.pending_op = None;
        self.emacs_ctrl_x = false;
    }

    fn take_count(&mut self) -> usize {
        self.pending_count.take().unwrap_or(1).max(1)
    }

    fn pending_display(&self) -> Option<String> {
        if self.emacs_ctrl_x {
            return Some("C-x-".to_string());
        }
        let mut out = String::new();
        if let Some(c) = self.pending_count {
            out.push_str(&c.to_string());
        }
        if let Some(op) = self.pending_op {
            out.push(op);
        }
        (!out.is_empty()).then_some(out)
    }
}

enum DeferredEditorAction {
    Dispatch(Box<dyn Action>),
}

/// Returns a VS Code-inspired Lucide icon and theme-aware tint color for a filename.
pub fn language_icon_and_color(name: &str, tokens: &ThemeTokens) -> (IconName, Hsla) {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "rs" => (IconName::FileCode, tokens.ansi_palette[1]),
        "ts" | "tsx" => (IconName::FileCode, tokens.ansi_palette[4]),
        "js" | "jsx" | "mjs" | "cjs" => (IconName::FileCode, tokens.ansi_palette[3]),
        "py" | "sh" | "zsh" | "bash" => (IconName::FileCode, tokens.ansi_palette[2]),
        "go" | "css" | "scss" | "html" | "svg" => (IconName::FileCode, tokens.ansi_palette[6]),
        "json" | "toml" | "yaml" | "yml" => (IconName::Braces, tokens.ansi_palette[3]),
        "md" | "txt" | "lock" => (IconName::FileText, tokens.ansi_palette[4]),
        _ => (IconName::FileText, tokens.text_faint),
    }
}

/// Pure-Rust incremental `InputHighlighter` adapter plugging directly into
/// `gpui_kit::component::input::EditorState` — zero extra crates, live-synced
/// with all 26 color schemes through `cx.theme().highlight_theme`.
struct PaneCodeHighlighter {
    ext: String,
    spans: Vec<(Range<usize>, &'static str)>,
}

impl PaneCodeHighlighter {
    fn new(ext: &str) -> Self {
        Self {
            ext: ext.to_ascii_lowercase(),
            spans: Vec::new(),
        }
    }

    fn rebuild(&mut self, text: &Rope) {
        self.spans.clear();
        let full = text.to_string();
        let mut offset = 0usize;
        let mut in_block_comment = false;
        for chunk in full.split_inclusive('\n') {
            let line = chunk.strip_suffix('\n').unwrap_or(chunk);
            let line = line.strip_suffix('\r').unwrap_or(line);
            tokenize_code_line(line, offset, &self.ext, &mut in_block_comment, &mut self.spans);
            offset += chunk.len();
        }
    }
}

impl InputHighlighter for PaneCodeHighlighter {
    fn language(&self) -> SharedString {
        SharedString::from(self.ext.clone())
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.rebuild(text);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut out = Vec::new();
        let mut cursor = range.start;
        let start_idx = self.spans.partition_point(|(r, _)| r.end <= range.start);
        for (span_range, name) in &self.spans[start_idx..] {
            if span_range.start >= range.end {
                break;
            }
            let s = span_range.start.max(range.start);
            let e = span_range.end.min(range.end);
            if s >= e {
                continue;
            }
            if cursor < s {
                out.push((cursor..s, HighlightStyle::default()));
            }
            let style = resolver.style(name).unwrap_or_default();
            out.push((s..e, style));
            cursor = e;
        }
        if cursor < range.end {
            out.push((cursor..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<gpui_kit::component::input::FoldRange> {
        Vec::new()
    }
}

/// Editable VS Code-style code editor pane living directly inside the split tree.
/// Handles full text editing, undo/redo, selection, copy/paste, find (`⌘F`), save (`⌘S`),
/// syntax highlighting, binary preview fallback, and read-only protection for >512 KB files.
pub struct FilePreviewPaneView {
    pub pane_id: PaneId,
    pub path: PathBuf,
    editor: Option<Entity<EditorState>>,
    fallback: Option<Result<FileViewerContent, String>>,
    language_label: String,
    size_bytes: u64,
    saved_text: String,
    pub is_dirty: bool,
    pub is_truncated: bool,
    pub copied_feedback: bool,
    dir_show_hidden: bool,
    pub focus_handle: FocusHandle,
    keymap_rt: EditorKeymapRuntime,
    consumed_keystroke: bool,
    last_line_numbers: bool,
    last_word_wrap: bool,
    last_tab_size: u8,
    last_insert_spaces: bool,
    _copy_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FilePreviewEvent> for FilePreviewPaneView {}

impl Focusable for FilePreviewPaneView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if let Some(editor) = &self.editor {
            editor.read(cx).focus_handle(cx)
        } else {
            self.focus_handle.clone()
        }
    }
}

impl FilePreviewPaneView {
    pub fn new(
        pane_id: PaneId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let (show_nums, word_wrap, tab_size, insert_spaces, initial_keymap, show_hidden) = {
            let s = &cx.global::<AppThemeState>().settings;
            (
                s.viewer_line_numbers,
                s.editor_word_wrap,
                s.editor_tab_size,
                s.editor_insert_spaces,
                s.editor_keymap,
                s.show_hidden_files,
            )
        };
        let loaded = if path.is_dir() {
            load_directory_for_viewer(&path, show_hidden).map_err(|e| e.to_string())
        } else {
            load_file_for_viewer(&path).map_err(|e| e.to_string())
        };
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        let mut subs = Vec::new();
        let (editor, fallback, language_label, size_bytes, saved_text, is_truncated) = match loaded
        {
            Ok(FileViewerContent::Text {
                text,
                language,
                size_bytes,
                truncated,
                ..
            }) => {
                let lang_name = language.unwrap_or_else(|| "Plain Text".into());
                let lang_id = if ext.is_empty() {
                    "plaintext".to_string()
                } else {
                    ext.clone()
                };
                let initial = text.clone();
                let ext_for_factory = ext.clone();
                let state = cx.new(|cx| {
                    let mut st = EditorState::new(window, cx)
                        .language(lang_id.clone())
                        .line_number(show_nums)
                        .soft_wrap(word_wrap)
                        .searchable(true)
                        .default_value(text);
                    st.set_tab_size(
                        TabSize {
                            tab_size: tab_size as usize,
                            hard_tabs: !insert_spaces,
                        },
                        cx,
                    );
                    st.set_highlighter_factory(
                        Rc::new(move |lang| Some(Box::new(PaneCodeHighlighter::new(
                            if lang.is_empty() || lang == "plaintext" {
                                &ext_for_factory
                            } else {
                                lang
                            },
                        )))),
                        cx,
                    );
                    st.set_highlighter(lang_id, cx);
                    st
                });

                let sub = cx.subscribe(&state, |this, state_entity, ev: &InputEvent, cx| match ev {
                    InputEvent::Focus => {
                        cx.emit(FilePreviewEvent::Focused(this.pane_id));
                        cx.notify();
                    }
                    InputEvent::Change => {
                        let current = state_entity.read(cx).value();
                        this.size_bytes = current.len() as u64;
                        let next_dirty = !this.is_truncated && current.as_ref() != this.saved_text;
                        if next_dirty != this.is_dirty {
                            this.is_dirty = next_dirty;
                        }
                        cx.notify();
                    }
                    _ => {}
                });
                subs.push(sub);

                let weak_self = cx.entity().downgrade();
                let key_sub = cx.intercept_keystrokes(move |event, window, cx| {
                    let mut deferred: Vec<DeferredEditorAction> = Vec::new();
                    let mut consumed = false;
                    let _ = weak_self.update(cx, |this, cx| {
                        let Some(ed) = this.editor.clone() else {
                            return;
                        };
                        if !ed.read(cx).focus_handle(cx).is_focused(window) {
                            return;
                        }
                        let keymap = cx.global::<AppThemeState>().settings.editor_keymap;
                        this.keymap_rt.sync_keymap(keymap);
                        if this.intercept_editor_keystroke(
                            &event.keystroke,
                            keymap,
                            &ed,
                            &mut deferred,
                            window,
                            cx,
                        ) {
                            this.consumed_keystroke = true;
                            consumed = true;
                        }
                    });
                    if consumed {
                        cx.stop_propagation();
                    }
                    for action in deferred {
                        match action {
                            DeferredEditorAction::Dispatch(act) => {
                                window.dispatch_action(act, cx);
                            }
                        }
                    }
                });
                subs.push(key_sub);

                (Some(state), None, lang_name, size_bytes, initial, truncated)
            }
            other => {
                let (label, bytes) = match &other {
                    Ok(FileViewerContent::Directory { .. }) => ("Folder".into(), 0),
                    Ok(FileViewerContent::Binary { size_bytes, .. }) => ("Binary".into(), *size_bytes),
                    Err(_) => ("Error".into(), 0),
                    _ => ("Plain Text".into(), 0),
                };
                let focus_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
                    cx.emit(FilePreviewEvent::Focused(this.pane_id));
                    cx.notify();
                });
                subs.push(focus_sub);
                (None, Some(other), label, bytes, String::new(), false)
            }
        };

        Self {
            pane_id,
            path,
            editor,
            fallback,
            language_label,
            size_bytes,
            saved_text,
            is_dirty: false,
            is_truncated,
            copied_feedback: false,
            dir_show_hidden: show_hidden,
            focus_handle,
            keymap_rt: EditorKeymapRuntime::new(initial_keymap),
            consumed_keystroke: false,
            last_line_numbers: show_nums,
            last_word_wrap: word_wrap,
            last_tab_size: tab_size,
            last_insert_spaces: insert_spaces,
            _copy_task: None,
            _subs: subs,
        }
    }

    pub fn navigate_directory(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if !dir.is_dir() {
            return;
        }
        self.path = dir.clone();
        self.editor = None;
        self.fallback = Some(
            load_directory_for_viewer(&dir, self.dir_show_hidden).map_err(|e| e.to_string()),
        );
        self.language_label = "Folder".to_string();
        self.size_bytes = 0;
        self.is_dirty = false;
        self.is_truncated = false;
        cx.emit(FilePreviewEvent::PathChanged {
            pane_id: self.pane_id,
            path: dir,
        });
        cx.notify();
    }

    pub fn filename(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.path.display().to_string())
    }

    pub fn can_edit(&self) -> bool {
        self.editor.is_some() && !self.is_truncated
    }

    pub fn buffer_text(&self, cx: &App) -> Option<String> {
        if let Some(ed) = &self.editor {
            Some(ed.read(cx).value().to_string())
        } else {
            std::fs::read_to_string(&self.path).ok()
        }
    }

    pub fn jump_to_line_col(
        &mut self,
        line_1based: usize,
        col_1based: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ed) = &self.editor {
            let pos = Position::new(
                line_1based.saturating_sub(1) as u32,
                col_1based.unwrap_or(1).saturating_sub(1) as u32,
            );
            ed.update(cx, |st, cx| {
                st.set_cursor_position(pos, window, cx);
            });
            cx.notify();
        }
    }

    pub fn copy_contents(&mut self, cx: &mut Context<Self>) {
        let text = if let Some(ed) = &self.editor {
            Some(ed.read(cx).value().to_string())
        } else {
            None
        };
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.copied_feedback = true;
            cx.notify();
            self._copy_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1200))
                    .await;
                let _ = this.update(cx, |v, cx| {
                    v.copied_feedback = false;
                    cx.notify();
                });
            }));
        }
    }

    pub fn jump_to_line(
        &mut self,
        line_1based: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ed) = &self.editor {
            let pos = Position::new(line_1based.saturating_sub(1) as u32, 0);
            ed.update(cx, |st, cx| {
                st.set_cursor_position(pos, window, cx);
            });
            cx.notify();
        }
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ed) = &self.editor {
            window.focus(&ed.read(cx).focus_handle(cx), cx);
            window.dispatch_action(Box::new(Search), cx);
        }
    }

    pub fn save_to_disk(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = &self.editor else {
            return;
        };
        if self.is_truncated {
            cx.emit(FilePreviewEvent::SaveError {
                message: "Truncated preview is read-only".into(),
            });
            return;
        }
        let (trim_ws, final_nl) = {
            let s = &cx.global::<AppThemeState>().settings;
            (
                s.editor_trim_trailing_whitespace,
                s.editor_insert_final_newline,
            )
        };
        let mut content = ed.read(cx).value().to_string();
        if trim_ws {
            let had_trailing_nl = content.ends_with('\n');
            content = content
                .lines()
                .map(str::trim_end)
                .collect::<Vec<_>>()
                .join("\n");
            if had_trailing_nl {
                content.push('\n');
            }
        }
        if final_nl && !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        match std::fs::write(&self.path, &content) {
            Ok(()) => {
                self.size_bytes = content.len() as u64;
                self.saved_text = content;
                self.is_dirty = false;
                cx.emit(FilePreviewEvent::Saved {
                    filename: self.filename(),
                });
                cx.notify();
            }
            Err(err) => {
                cx.emit(FilePreviewEvent::SaveError {
                    message: format!("Save failed: {err}"),
                });
            }
        }
    }

    // ── Multi-Keymap Editor Engine (Direct / Vim / Emacs / Helix / Nano) ───

    fn intercept_editor_keystroke(
        &mut self,
        ks: &Keystroke,
        keymap: EditorKeymap,
        ed: &Entity<EditorState>,
        deferred: &mut Vec<DeferredEditorAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Never interfere with macOS Cmd shortcuts or bare modifier presses.
        if ks.modifiers.platform || is_bare_modifier_key(&ks.key) {
            return false;
        }
        self.keymap_rt.status_hint = None;

        match keymap {
            EditorKeymap::Direct => false,
            EditorKeymap::Vim => self.handle_vim_key(ks, ed, deferred, window, cx),
            EditorKeymap::Emacs => self.handle_emacs_key(ks, ed, deferred, window, cx),
            EditorKeymap::Helix => self.handle_helix_key(ks, ed, deferred, window, cx),
            EditorKeymap::Nano => self.handle_nano_key(ks, ed, deferred, window, cx),
        }
    }

    fn execute_ex_command(
        &mut self,
        raw_cmd: &str,
        ed: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match parse_ex_command(raw_cmd) {
            ExCommand::Write => {
                self.save_to_disk(cx);
                self.keymap_rt.status_hint = Some("Written".to_string());
            }
            ExCommand::Quit => {
                cx.emit(FilePreviewEvent::CloseRequested(self.pane_id));
            }
            ExCommand::WriteQuit => {
                self.save_to_disk(cx);
                cx.emit(FilePreviewEvent::CloseRequested(self.pane_id));
            }
            ExCommand::JumpLine(line) => {
                let target = line.max(1);
                let pos = Position::new(target.saturating_sub(1) as u32, 0);
                ed.update(cx, |st, cx| st.set_cursor_position(pos, window, cx));
            }
            ExCommand::NoOp => {}
            ExCommand::Unknown(cmd) => {
                self.keymap_rt.status_hint = Some(format!("Unknown :{cmd}"));
            }
        }
    }

    fn handle_command_bar_key(
        &mut self,
        ks: &Keystroke,
        ed: &Entity<EditorState>,
        return_mode: ModalSubMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = ks.key.as_str();
        if key == "escape" || (ks.modifiers.control && key == "[") {
            self.keymap_rt.command_buf.clear();
            self.keymap_rt.modal_mode = return_mode;
            cx.notify();
            return true;
        }
        if key == "enter" {
            let cmd = std::mem::take(&mut self.keymap_rt.command_buf);
            self.keymap_rt.modal_mode = return_mode;
            self.execute_ex_command(&cmd, ed, window, cx);
            cx.notify();
            return true;
        }
        if key == "backspace" {
            if self.keymap_rt.command_buf.pop().is_none() {
                self.keymap_rt.modal_mode = return_mode;
            }
            cx.notify();
            return true;
        }
        if !ks.modifiers.control && !ks.modifiers.alt {
            if let Some(ch) = ks.key_char.as_deref() {
                self.keymap_rt.command_buf.push_str(ch);
                cx.notify();
            } else if key == "space" {
                self.keymap_rt.command_buf.push(' ');
                cx.notify();
            } else if key.len() == 1 {
                self.keymap_rt.command_buf.push_str(key);
                cx.notify();
            }
        }
        true
    }

    fn handle_vim_key(
        &mut self,
        ks: &Keystroke,
        ed: &Entity<EditorState>,
        deferred: &mut Vec<DeferredEditorAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = ks.key.as_str();
        let ctrl = ks.modifiers.control;
        let alt = ks.modifiers.alt;
        let shift = ks.modifiers.shift;
        let no_ctrl_alt = !ctrl && !alt;
        let key_ch = effective_char(ks);

        match self.keymap_rt.modal_mode {
            ModalSubMode::Insert => {
                if (key == "escape" && !ctrl && !alt && !shift) || (ctrl && key == "[") {
                    self.keymap_rt.modal_mode = ModalSubMode::Normal;
                    self.keymap_rt.clear_pending();
                    ed.update(cx, |st, cx| st.unselect(window, cx));
                    cx.notify();
                    return true;
                }
                false
            }
            ModalSubMode::Command => {
                self.handle_command_bar_key(ks, ed, ModalSubMode::Normal, window, cx)
            }
            ModalSubMode::Visual | ModalSubMode::VisualLine => {
                let is_linewise = self.keymap_rt.modal_mode == ModalSubMode::VisualLine;
                if key == "escape" || (ctrl && key == "[") {
                    self.keymap_rt.modal_mode = ModalSubMode::Normal;
                    self.keymap_rt.visual_anchor = None;
                    self.keymap_rt.clear_pending();
                    ed.update(cx, |st, cx| st.unselect(window, cx));
                    cx.notify();
                    return true;
                }
                if no_ctrl_alt && key_ch == Some('v') {
                    if !is_linewise {
                        self.keymap_rt.modal_mode = ModalSubMode::Normal;
                        self.keymap_rt.visual_anchor = None;
                        ed.update(cx, |st, cx| st.unselect(window, cx));
                    } else {
                        self.keymap_rt.modal_mode = ModalSubMode::Visual;
                    }
                    cx.notify();
                    return true;
                }
                if no_ctrl_alt && key_ch == Some('V') {
                    if is_linewise {
                        self.keymap_rt.modal_mode = ModalSubMode::Normal;
                        self.keymap_rt.visual_anchor = None;
                        ed.update(cx, |st, cx| st.unselect(window, cx));
                    } else {
                        self.keymap_rt.modal_mode = ModalSubMode::VisualLine;
                        self.refresh_visual_selection(ed, true, cx);
                    }
                    cx.notify();
                    return true;
                }
                if no_ctrl_alt {
                    match key_ch {
                        Some('y') => {
                            let sel = ed.read(cx).selected_value().to_string();
                            if !sel.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(sel));
                                self.keymap_rt.yank_linewise = is_linewise;
                            }
                            self.keymap_rt.modal_mode = ModalSubMode::Normal;
                            self.keymap_rt.visual_anchor = None;
                            ed.update(cx, |st, cx| st.unselect(window, cx));
                            cx.notify();
                            return true;
                        }
                        Some('d') | Some('x') => {
                            if self.can_edit() {
                                let sel = ed.read(cx).selected_value().to_string();
                                if !sel.is_empty() {
                                    cx.write_to_clipboard(ClipboardItem::new_string(sel));
                                    self.keymap_rt.yank_linewise = is_linewise;
                                }
                                ed.update(cx, |st, cx| st.replace("", window, cx));
                            }
                            self.keymap_rt.modal_mode = ModalSubMode::Normal;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('c') | Some('s') => {
                            if self.can_edit() {
                                let sel = ed.read(cx).selected_value().to_string();
                                if !sel.is_empty() {
                                    cx.write_to_clipboard(ClipboardItem::new_string(sel));
                                    self.keymap_rt.yank_linewise = is_linewise;
                                }
                                ed.update(cx, |st, cx| st.replace("", window, cx));
                                self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            } else {
                                self.keymap_rt.modal_mode = ModalSubMode::Normal;
                            }
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('>') => {
                            if self.can_edit() {
                                deferred.push(DeferredEditorAction::Dispatch(Box::new(Indent)));
                            }
                            self.keymap_rt.modal_mode = ModalSubMode::Normal;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('<') => {
                            if self.can_edit() {
                                deferred.push(DeferredEditorAction::Dispatch(Box::new(Outdent)));
                            }
                            self.keymap_rt.modal_mode = ModalSubMode::Normal;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        _ => {}
                    }
                }
                if let Some(target) = self.resolve_vim_motion(ks, ed, cx) {
                    let anchor = self.keymap_rt.visual_anchor.unwrap_or_else(|| ed.read(cx).cursor());
                    self.apply_visual_range(ed, anchor, target, is_linewise, cx);
                    cx.notify();
                }
                true
            }
            ModalSubMode::Normal => {
                if key == "escape" || (ctrl && key == "[") {
                    self.keymap_rt.clear_pending();
                    ed.update(cx, |st, cx| st.unselect(window, cx));
                    cx.notify();
                    return true;
                }

                // Accumulate numeric repeat counts (e.g. `5j`, `12G`, `3dd`).
                if no_ctrl_alt && let Some(ch) = key_ch {
                    if ch.is_ascii_digit() && (ch != '0' || self.keymap_rt.pending_count.is_some()) {
                        let d = (ch as u8 - b'0') as usize;
                        let next = self
                            .keymap_rt
                            .pending_count
                            .unwrap_or(0)
                            .saturating_mul(10)
                            .saturating_add(d)
                            .min(9999);
                        self.keymap_rt.pending_count = Some(next);
                        cx.notify();
                        return true;
                    }
                }

                // Pending `g` chord (`gg`).
                if self.keymap_rt.pending_op == Some('g') {
                    self.keymap_rt.pending_op = None;
                    if no_ctrl_alt && key_ch == Some('g') {
                        let line = self.keymap_rt.pending_count.take().unwrap_or(1);
                        let pos = Position::new(line.saturating_sub(1) as u32, 0);
                        ed.update(cx, |st, cx| st.set_cursor_position(pos, window, cx));
                    } else {
                        self.keymap_rt.pending_count = None;
                    }
                    cx.notify();
                    return true;
                }

                // Pending operator (`d`, `c`, `y`, `>`, `<`).
                if let Some(op) = self.keymap_rt.pending_op {
                    self.keymap_rt.pending_op = None;
                    if no_ctrl_alt && key_ch == Some(op) {
                        let count = self.keymap_rt.take_count();
                        match op {
                            'd' => self.vim_delete_lines(ed, count, false, window, cx),
                            'c' => self.vim_delete_lines(ed, count, true, window, cx),
                            'y' => self.vim_yank_lines(ed, count, cx),
                            '>' if self.can_edit() => {
                                for _ in 0..count {
                                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Indent)));
                                }
                            }
                            '<' if self.can_edit() => {
                                for _ in 0..count {
                                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Outdent)));
                                }
                            }
                            _ => {}
                        }
                        cx.notify();
                        return true;
                    }
                    if let Some(target) = self.resolve_vim_motion(ks, ed, cx) {
                        let start = ed.read(cx).cursor();
                        let range = if start <= target {
                            start..target
                        } else {
                            target..start
                        };
                        match op {
                            'd' => self.vim_delete_range(ed, range, false, window, cx),
                            'c' => self.vim_delete_range(ed, range, true, window, cx),
                            'y' => self.vim_yank_range(ed, range, false, cx),
                            _ => {}
                        }
                        cx.notify();
                        return true;
                    }
                    self.keymap_rt.pending_count = None;
                    cx.notify();
                    return true;
                }

                // Ctrl chords in Normal mode.
                if ctrl && !alt {
                    match key {
                        "r" if self.can_edit() => {
                            let count = self.keymap_rt.take_count();
                            for _ in 0..count {
                                deferred.push(DeferredEditorAction::Dispatch(Box::new(Redo)));
                            }
                            cx.notify();
                            return true;
                        }
                        "d" => {
                            let count = self.keymap_rt.take_count();
                            self.move_lines(ed, (12 * count) as isize, window, cx);
                            cx.notify();
                            return true;
                        }
                        "u" => {
                            let count = self.keymap_rt.take_count();
                            self.move_lines(ed, -((12 * count) as isize), window, cx);
                            cx.notify();
                            return true;
                        }
                        "f" => {
                            deferred.push(DeferredEditorAction::Dispatch(Box::new(MovePageDown)));
                            cx.notify();
                            return true;
                        }
                        "b" => {
                            deferred.push(DeferredEditorAction::Dispatch(Box::new(MovePageUp)));
                            cx.notify();
                            return true;
                        }
                        _ => return true,
                    }
                }

                // Unmodified Normal commands.
                if no_ctrl_alt {
                    match key_ch {
                        Some('i') if self.can_edit() => {
                            self.keymap_rt.clear_pending();
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            cx.notify();
                            return true;
                        }
                        Some('a') if self.can_edit() => {
                            self.keymap_rt.clear_pending();
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let next = next_char_on_line(&text, cur);
                            ed.update(cx, |st, cx| st.set_selected_range(next..next, cx));
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            cx.notify();
                            return true;
                        }
                        Some('I') if self.can_edit() => {
                            self.keymap_rt.clear_pending();
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let col = first_non_blank_on_line(&text, cur);
                            ed.update(cx, |st, cx| st.set_selected_range(col..col, cx));
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            cx.notify();
                            return true;
                        }
                        Some('A') if self.can_edit() => {
                            self.keymap_rt.clear_pending();
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let end = line_bounds_at(&text, cur).1;
                            ed.update(cx, |st, cx| st.set_selected_range(end..end, cx));
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            cx.notify();
                            return true;
                        }
                        Some('o') if self.can_edit() => {
                            self.keymap_rt.clear_pending();
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let (ls, le) = line_bounds_at(&text, cur);
                            let indent = leading_whitespace(&text[ls..le]);
                            let insert_str = format!("\n{indent}");
                            ed.update(cx, |st, cx| {
                                st.set_selected_range(le..le, cx);
                                st.replace(insert_str, window, cx);
                            });
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            cx.notify();
                            return true;
                        }
                        Some('O') if self.can_edit() => {
                            self.keymap_rt.clear_pending();
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let (ls, le) = line_bounds_at(&text, cur);
                            let indent = leading_whitespace(&text[ls..le]);
                            let insert_str = format!("{indent}\n");
                            let target_cur = ls + indent.len();
                            ed.update(cx, |st, cx| {
                                st.set_selected_range(ls..ls, cx);
                                st.replace(insert_str, window, cx);
                                st.set_selected_range(target_cur..target_cur, cx);
                            });
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            cx.notify();
                            return true;
                        }
                        Some('v') => {
                            self.keymap_rt.clear_pending();
                            let cur = ed.read(cx).cursor();
                            self.keymap_rt.visual_anchor = Some(cur);
                            self.keymap_rt.modal_mode = ModalSubMode::Visual;
                            let text = ed.read(cx).value().to_string();
                            let end = next_char_boundary(&text, cur);
                            ed.update(cx, |st, cx| st.set_selected_range(cur..end, cx));
                            cx.notify();
                            return true;
                        }
                        Some('V') => {
                            self.keymap_rt.clear_pending();
                            let cur = ed.read(cx).cursor();
                            self.keymap_rt.visual_anchor = Some(cur);
                            self.keymap_rt.modal_mode = ModalSubMode::VisualLine;
                            self.refresh_visual_selection(ed, true, cx);
                            cx.notify();
                            return true;
                        }
                        Some('d') | Some('c') | Some('y') | Some('>') | Some('<') | Some('g') => {
                            self.keymap_rt.pending_op = key_ch;
                            cx.notify();
                            return true;
                        }
                        Some('x') if self.can_edit() => {
                            let count = self.keymap_rt.take_count();
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let (_, le) = line_bounds_at(&text, cur);
                            let mut end = cur;
                            for _ in 0..count {
                                if end >= le {
                                    break;
                                }
                                end = next_char_boundary(&text, end);
                            }
                            if end > cur {
                                self.vim_delete_range(ed, cur..end, false, window, cx);
                            }
                            cx.notify();
                            return true;
                        }
                        Some('X') if self.can_edit() => {
                            let count = self.keymap_rt.take_count();
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let (ls, _) = line_bounds_at(&text, cur);
                            let mut start = cur;
                            for _ in 0..count {
                                if start <= ls {
                                    break;
                                }
                                start = prev_char_boundary(&text, start);
                            }
                            if cur > start {
                                self.vim_delete_range(ed, start..cur, false, window, cx);
                            }
                            cx.notify();
                            return true;
                        }
                        Some('D') => {
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let (_, le) = line_bounds_at(&text, cur);
                            self.vim_delete_range(ed, cur..le, false, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('C') => {
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let (_, le) = line_bounds_at(&text, cur);
                            self.vim_delete_range(ed, cur..le, true, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('Y') => {
                            let count = self.keymap_rt.take_count();
                            self.vim_yank_lines(ed, count, cx);
                            cx.notify();
                            return true;
                        }
                        Some('s') if self.can_edit() => {
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let (_, le) = line_bounds_at(&text, cur);
                            let end = if cur < le {
                                next_char_boundary(&text, cur)
                            } else {
                                cur
                            };
                            self.vim_delete_range(ed, cur..end, true, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('S') => {
                            let count = self.keymap_rt.take_count();
                            self.vim_delete_lines(ed, count, true, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('p') if self.can_edit() => {
                            self.vim_paste(ed, false, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('P') if self.can_edit() => {
                            self.vim_paste(ed, true, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('u') if self.can_edit() => {
                            let count = self.keymap_rt.take_count();
                            for _ in 0..count {
                                deferred.push(DeferredEditorAction::Dispatch(Box::new(Undo)));
                            }
                            cx.notify();
                            return true;
                        }
                        Some('J') if self.can_edit() => {
                            self.keymap_rt.clear_pending();
                            self.join_current_line(ed, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('/') => {
                            self.keymap_rt.clear_pending();
                            deferred.push(DeferredEditorAction::Dispatch(Box::new(Search)));
                            cx.notify();
                            return true;
                        }
                        Some(':') => {
                            self.keymap_rt.clear_pending();
                            self.keymap_rt.command_buf.clear();
                            self.keymap_rt.modal_mode = ModalSubMode::Command;
                            cx.notify();
                            return true;
                        }
                        _ => {}
                    }
                }

                // Pure motion in Normal mode.
                if let Some(target) = self.resolve_vim_motion(ks, ed, cx) {
                    ed.update(cx, |st, cx| st.set_selected_range(target..target, cx));
                    cx.notify();
                }
                true
            }
        }
    }

    fn handle_emacs_key(
        &mut self,
        ks: &Keystroke,
        ed: &Entity<EditorState>,
        deferred: &mut Vec<DeferredEditorAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = ks.key.as_str();
        let ctrl = ks.modifiers.control;
        let alt = ks.modifiers.alt;
        let shift = ks.modifiers.shift;

        // Handle pending `C-x` chord first.
        if self.keymap_rt.emacs_ctrl_x {
            self.keymap_rt.emacs_ctrl_x = false;
            if (ctrl && key == "s") || (!ctrl && !alt && key == "s") {
                self.save_to_disk(cx);
                cx.notify();
                return true;
            }
            if (ctrl && key == "c") || (!ctrl && !alt && key == "k") {
                cx.emit(FilePreviewEvent::CloseRequested(self.pane_id));
                cx.notify();
                return true;
            }
            if !ctrl && !alt && key == "h" {
                self.keymap_rt.emacs_mark = None;
                deferred.push(DeferredEditorAction::Dispatch(Box::new(SelectAll)));
                cx.notify();
                return true;
            }
            if !ctrl && !alt && key == "u" && self.can_edit() {
                deferred.push(DeferredEditorAction::Dispatch(Box::new(Undo)));
                cx.notify();
                return true;
            }
            cx.notify();
            return true;
        }

        // Ctrl chords (without Alt).
        if ctrl && !alt {
            match key {
                "x" => {
                    self.keymap_rt.emacs_ctrl_x = true;
                    cx.notify();
                    return true;
                }
                "space" | "2" => {
                    let cur = ed.read(cx).cursor();
                    if self.keymap_rt.emacs_mark == Some(cur) {
                        self.keymap_rt.emacs_mark = None;
                        ed.update(cx, |st, cx| st.unselect(window, cx));
                    } else {
                        self.keymap_rt.emacs_mark = Some(cur);
                    }
                    cx.notify();
                    return true;
                }
                "g" => {
                    self.keymap_rt.emacs_mark = None;
                    self.keymap_rt.emacs_ctrl_x = false;
                    ed.update(cx, |st, cx| st.unselect(window, cx));
                    cx.notify();
                    return true;
                }
                "f" => {
                    self.emacs_move(ed, |text, cur| next_char_boundary(text, cur), cx);
                    return true;
                }
                "b" => {
                    self.emacs_move(ed, |text, cur| prev_char_boundary(text, cur), cx);
                    return true;
                }
                "n" => {
                    self.emacs_move(ed, |text, cur| move_vertical_offset(text, cur, 1), cx);
                    return true;
                }
                "p" => {
                    self.emacs_move(ed, |text, cur| move_vertical_offset(text, cur, -1), cx);
                    return true;
                }
                "a" => {
                    self.emacs_move(ed, |text, cur| line_bounds_at(text, cur).0, cx);
                    return true;
                }
                "e" => {
                    self.emacs_move(ed, |text, cur| line_bounds_at(text, cur).1, cx);
                    return true;
                }
                "v" => {
                    self.emacs_move(ed, |text, cur| move_vertical_offset(text, cur, 20), cx);
                    return true;
                }
                "d" if self.can_edit() => {
                    self.keymap_rt.emacs_mark = None;
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Delete)));
                    return true;
                }
                "h" if self.can_edit() => {
                    self.keymap_rt.emacs_mark = None;
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Backspace)));
                    return true;
                }
                "k" if self.can_edit() => {
                    self.keymap_rt.emacs_mark = None;
                    let text = ed.read(cx).value().to_string();
                    let cur = ed.read(cx).cursor();
                    let (_, le) = line_bounds_at(&text, cur);
                    let end = if cur == le && le < text.len() {
                        next_char_boundary(&text, le)
                    } else {
                        le
                    };
                    if end > cur {
                        cx.write_to_clipboard(ClipboardItem::new_string(text[cur..end].to_string()));
                        ed.update(cx, |st, cx| {
                            st.set_selected_range(cur..end, cx);
                            st.replace("", window, cx);
                        });
                    }
                    cx.notify();
                    return true;
                }
                "u" if self.can_edit() => {
                    self.keymap_rt.emacs_mark = None;
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(
                        DeleteToBeginningOfLine,
                    )));
                    return true;
                }
                "w" if self.can_edit() => {
                    let sel = ed.read(cx).selected_value().to_string();
                    self.keymap_rt.emacs_mark = None;
                    if !sel.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(sel));
                        ed.update(cx, |st, cx| st.replace("", window, cx));
                    } else {
                        deferred.push(DeferredEditorAction::Dispatch(Box::new(
                            DeleteToPreviousWordStart,
                        )));
                    }
                    cx.notify();
                    return true;
                }
                "y" if self.can_edit() => {
                    self.keymap_rt.emacs_mark = None;
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Paste)));
                    return true;
                }
                "o" if self.can_edit() => {
                    self.keymap_rt.emacs_mark = None;
                    let cur = ed.read(cx).cursor();
                    ed.update(cx, |st, cx| {
                        st.set_selected_range(cur..cur, cx);
                        st.replace("\n", window, cx);
                        st.set_selected_range(cur..cur, cx);
                    });
                    return true;
                }
                "t" if self.can_edit() => {
                    self.keymap_rt.emacs_mark = None;
                    let text = ed.read(cx).value().to_string();
                    let cur = ed.read(cx).cursor();
                    let prev = prev_char_boundary(&text, cur);
                    let next = next_char_boundary(&text, cur);
                    if prev < cur && cur < next && &text[prev..cur] != "\n" && &text[cur..next] != "\n" {
                        let swapped = format!("{}{}", &text[cur..next], &text[prev..cur]);
                        ed.update(cx, |st, cx| {
                            st.set_selected_range(prev..next, cx);
                            st.replace(swapped, window, cx);
                        });
                    }
                    return true;
                }
                "s" => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Search)));
                    return true;
                }
                "/" | "-" if self.can_edit() => {
                    self.keymap_rt.emacs_mark = None;
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Undo)));
                    return true;
                }
                _ => {}
            }
        }

        // Meta (Alt/Option) chords in Emacs.
        if alt && !ctrl {
            match key {
                "f" => {
                    self.emacs_move(ed, next_word_start, cx);
                    return true;
                }
                "b" => {
                    self.emacs_move(ed, prev_word_start, cx);
                    return true;
                }
                "v" => {
                    self.emacs_move(ed, |text, cur| move_vertical_offset(text, cur, -20), cx);
                    return true;
                }
                "d" if self.can_edit() => {
                    self.keymap_rt.emacs_mark = None;
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(
                        DeleteToNextWordEnd,
                    )));
                    return true;
                }
                "w" => {
                    let sel = ed.read(cx).selected_value().to_string();
                    if !sel.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(sel));
                    }
                    self.keymap_rt.emacs_mark = None;
                    ed.update(cx, |st, cx| st.unselect(window, cx));
                    cx.notify();
                    return true;
                }
                "," if shift => {
                    self.emacs_move(ed, |_, _| 0, cx);
                    return true;
                }
                "." if shift => {
                    self.emacs_move(ed, |text, _| text.len(), cx);
                    return true;
                }
                _ => {}
            }
        }

        false
    }

    fn handle_helix_key(
        &mut self,
        ks: &Keystroke,
        ed: &Entity<EditorState>,
        deferred: &mut Vec<DeferredEditorAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = ks.key.as_str();
        let ctrl = ks.modifiers.control;
        let alt = ks.modifiers.alt;
        let shift = ks.modifiers.shift;
        let no_ctrl_alt = !ctrl && !alt;
        let key_ch = effective_char(ks);

        match self.keymap_rt.modal_mode {
            ModalSubMode::Insert => {
                if (key == "escape" && !ctrl && !alt && !shift) || (ctrl && key == "[") {
                    self.keymap_rt.modal_mode = ModalSubMode::Normal;
                    self.keymap_rt.clear_pending();
                    ed.update(cx, |st, cx| st.unselect(window, cx));
                    cx.notify();
                    return true;
                }
                false
            }
            ModalSubMode::Command => {
                self.handle_command_bar_key(ks, ed, ModalSubMode::Normal, window, cx)
            }
            ModalSubMode::Normal | ModalSubMode::Visual | ModalSubMode::VisualLine => {
                let selecting = self.keymap_rt.modal_mode == ModalSubMode::Visual;
                if key == "escape" || (ctrl && key == "[") {
                    self.keymap_rt.modal_mode = ModalSubMode::Normal;
                    self.keymap_rt.visual_anchor = None;
                    self.keymap_rt.clear_pending();
                    ed.update(cx, |st, cx| st.unselect(window, cx));
                    cx.notify();
                    return true;
                }

                // Pending `g` goto prefix (`gg`, `ge`, `gh`, `gl`, `gs`).
                if self.keymap_rt.pending_op == Some('g') {
                    self.keymap_rt.pending_op = None;
                    let text = ed.read(cx).value().to_string();
                    let cur = ed.read(cx).cursor();
                    let target = match key_ch {
                        Some('g') => Some(0),
                        Some('e') => Some(text.len()),
                        Some('h') => Some(line_bounds_at(&text, cur).0),
                        Some('l') => Some(line_bounds_at(&text, cur).1),
                        Some('s') => Some(first_non_blank_on_line(&text, cur)),
                        _ => None,
                    };
                    if let Some(pos) = target {
                        if selecting {
                            let anchor = self.keymap_rt.visual_anchor.unwrap_or(cur);
                            self.apply_visual_range(ed, anchor, pos, false, cx);
                        } else {
                            ed.update(cx, |st, cx| st.set_selected_range(pos..pos, cx));
                        }
                    }
                    cx.notify();
                    return true;
                }

                if no_ctrl_alt {
                    match key_ch {
                        Some('g') => {
                            self.keymap_rt.pending_op = Some('g');
                            cx.notify();
                            return true;
                        }
                        Some('v') => {
                            if selecting {
                                self.keymap_rt.modal_mode = ModalSubMode::Normal;
                                self.keymap_rt.visual_anchor = None;
                            } else {
                                self.keymap_rt.modal_mode = ModalSubMode::Visual;
                                self.keymap_rt.visual_anchor = Some(ed.read(cx).cursor());
                            }
                            cx.notify();
                            return true;
                        }
                        Some(';') => {
                            let cur = ed.read(cx).cursor();
                            self.keymap_rt.modal_mode = ModalSubMode::Normal;
                            self.keymap_rt.visual_anchor = None;
                            ed.update(cx, |st, cx| st.set_selected_range(cur..cur, cx));
                            cx.notify();
                            return true;
                        }
                        Some('%') => {
                            deferred.push(DeferredEditorAction::Dispatch(Box::new(SelectAll)));
                            cx.notify();
                            return true;
                        }
                        Some('x') => {
                            let text = ed.read(cx).value().to_string();
                            let sel = ed.read(cx).selected_range();
                            let (ls, _) = line_bounds_at(&text, sel.start);
                            let (_, le) = line_bounds_at(&text, sel.end.min(text.len()));
                            let mut next_end = if le < text.len() { le + 1 } else { le };
                            if sel.start == ls && sel.end >= next_end && next_end < text.len() {
                                let (_, next_le) = line_bounds_at(&text, next_end);
                                next_end = if next_le < text.len() {
                                    next_le + 1
                                } else {
                                    next_le
                                };
                            }
                            self.keymap_rt.yank_linewise = true;
                            ed.update(cx, |st, cx| st.set_selected_range(ls..next_end, cx));
                            cx.notify();
                            return true;
                        }
                        Some('w') => {
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let end = next_word_start(&text, cur);
                            let start = if selecting {
                                self.keymap_rt.visual_anchor.unwrap_or(cur)
                            } else {
                                cur
                            };
                            let range = if start <= end { start..end } else { end..start };
                            ed.update(cx, |st, cx| st.set_selected_range(range, cx));
                            cx.notify();
                            return true;
                        }
                        Some('b') => {
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let target = prev_word_start(&text, cur);
                            let anchor = if selecting {
                                self.keymap_rt.visual_anchor.unwrap_or(cur)
                            } else {
                                cur
                            };
                            let range = if target <= anchor {
                                target..anchor
                            } else {
                                anchor..target
                            };
                            ed.update(cx, |st, cx| st.set_selected_range(range, cx));
                            cx.notify();
                            return true;
                        }
                        Some('e') => {
                            let text = ed.read(cx).value().to_string();
                            let cur = ed.read(cx).cursor();
                            let end = next_word_end_inclusive(&text, cur);
                            let start = if selecting {
                                self.keymap_rt.visual_anchor.unwrap_or(cur)
                            } else {
                                cur
                            };
                            let range = if start <= end { start..end } else { end..start };
                            ed.update(cx, |st, cx| st.set_selected_range(range, cx));
                            cx.notify();
                            return true;
                        }
                        Some('d') if self.can_edit() => {
                            let sel = ed.read(cx).selected_range();
                            let text = ed.read(cx).value().to_string();
                            let range = if sel.is_empty() {
                                let end = next_char_boundary(&text, sel.start);
                                sel.start..end
                            } else {
                                sel
                            };
                            self.vim_delete_range(ed, range, false, window, cx);
                            self.keymap_rt.modal_mode = ModalSubMode::Normal;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('c') if self.can_edit() => {
                            let sel = ed.read(cx).selected_range();
                            let text = ed.read(cx).value().to_string();
                            let range = if sel.is_empty() {
                                let end = next_char_boundary(&text, sel.start);
                                sel.start..end
                            } else {
                                sel
                            };
                            self.vim_delete_range(ed, range, true, window, cx);
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('y') => {
                            let sel = ed.read(cx).selected_value().to_string();
                            if !sel.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(sel));
                            }
                            self.keymap_rt.modal_mode = ModalSubMode::Normal;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('p') if self.can_edit() => {
                            self.vim_paste(ed, false, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('P') if self.can_edit() => {
                            self.vim_paste(ed, true, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('u') if self.can_edit() => {
                            deferred.push(DeferredEditorAction::Dispatch(Box::new(Undo)));
                            return true;
                        }
                        Some('U') if self.can_edit() => {
                            deferred.push(DeferredEditorAction::Dispatch(Box::new(Redo)));
                            return true;
                        }
                        Some('i') if self.can_edit() => {
                            let start = ed.read(cx).selected_range().start;
                            ed.update(cx, |st, cx| st.set_selected_range(start..start, cx));
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('a') if self.can_edit() => {
                            let sel = ed.read(cx).selected_range();
                            let text = ed.read(cx).value().to_string();
                            let end = if sel.is_empty() {
                                next_char_on_line(&text, sel.end)
                            } else {
                                sel.end
                            };
                            ed.update(cx, |st, cx| st.set_selected_range(end..end, cx));
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('I') if self.can_edit() => {
                            let text = ed.read(cx).value().to_string();
                            let col = first_non_blank_on_line(&text, ed.read(cx).cursor());
                            ed.update(cx, |st, cx| st.set_selected_range(col..col, cx));
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('A') if self.can_edit() => {
                            let text = ed.read(cx).value().to_string();
                            let (_, le) = line_bounds_at(&text, ed.read(cx).cursor());
                            ed.update(cx, |st, cx| st.set_selected_range(le..le, cx));
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('o') if self.can_edit() => {
                            let text = ed.read(cx).value().to_string();
                            let (ls, le) = line_bounds_at(&text, ed.read(cx).cursor());
                            let indent = leading_whitespace(&text[ls..le]);
                            ed.update(cx, |st, cx| {
                                st.set_selected_range(le..le, cx);
                                st.replace(format!("\n{indent}"), window, cx);
                            });
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('O') if self.can_edit() => {
                            let text = ed.read(cx).value().to_string();
                            let (ls, le) = line_bounds_at(&text, ed.read(cx).cursor());
                            let indent = leading_whitespace(&text[ls..le]);
                            let target = ls + indent.len();
                            ed.update(cx, |st, cx| {
                                st.set_selected_range(ls..ls, cx);
                                st.replace(format!("{indent}\n"), window, cx);
                                st.set_selected_range(target..target, cx);
                            });
                            self.keymap_rt.modal_mode = ModalSubMode::Insert;
                            self.keymap_rt.visual_anchor = None;
                            cx.notify();
                            return true;
                        }
                        Some('>') if self.can_edit() => {
                            deferred.push(DeferredEditorAction::Dispatch(Box::new(Indent)));
                            return true;
                        }
                        Some('<') if self.can_edit() => {
                            deferred.push(DeferredEditorAction::Dispatch(Box::new(Outdent)));
                            return true;
                        }
                        Some('J') if self.can_edit() => {
                            self.join_current_line(ed, window, cx);
                            cx.notify();
                            return true;
                        }
                        Some('/') => {
                            deferred.push(DeferredEditorAction::Dispatch(Box::new(Search)));
                            return true;
                        }
                        Some(':') => {
                            self.keymap_rt.command_buf.clear();
                            self.keymap_rt.modal_mode = ModalSubMode::Command;
                            cx.notify();
                            return true;
                        }
                        _ => {}
                    }
                }

                if let Some(target) = self.resolve_vim_motion(ks, ed, cx) {
                    if selecting {
                        let anchor = self
                            .keymap_rt
                            .visual_anchor
                            .unwrap_or_else(|| ed.read(cx).cursor());
                        self.apply_visual_range(ed, anchor, target, false, cx);
                    } else {
                        ed.update(cx, |st, cx| st.set_selected_range(target..target, cx));
                    }
                    cx.notify();
                }
                true
            }
        }
    }

    fn handle_nano_key(
        &mut self,
        ks: &Keystroke,
        ed: &Entity<EditorState>,
        deferred: &mut Vec<DeferredEditorAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.keymap_rt.modal_mode == ModalSubMode::Command {
            return self.handle_command_bar_key(ks, ed, ModalSubMode::Insert, window, cx);
        }

        let key = ks.key.as_str();
        let ctrl = ks.modifiers.control;
        let alt = ks.modifiers.alt;

        if ctrl && !alt {
            match key {
                "o" => {
                    self.save_to_disk(cx);
                    return true;
                }
                "x" => {
                    cx.emit(FilePreviewEvent::CloseRequested(self.pane_id));
                    return true;
                }
                "k" if self.can_edit() => {
                    self.vim_delete_lines(ed, 1, false, window, cx);
                    return true;
                }
                "u" if self.can_edit() => {
                    self.vim_paste(ed, true, window, cx);
                    return true;
                }
                "w" => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Search)));
                    return true;
                }
                "a" => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(MoveHome)));
                    return true;
                }
                "e" => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(MoveEnd)));
                    return true;
                }
                "y" => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(MovePageUp)));
                    return true;
                }
                "v" => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(MovePageDown)));
                    return true;
                }
                "d" if self.can_edit() => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Delete)));
                    return true;
                }
                "h" if self.can_edit() => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Backspace)));
                    return true;
                }
                "-" | "/" => {
                    self.keymap_rt.command_buf.clear();
                    self.keymap_rt.modal_mode = ModalSubMode::Command;
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }
        if alt && !ctrl {
            match key {
                "u" if self.can_edit() => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Undo)));
                    return true;
                }
                "e" if self.can_edit() => {
                    deferred.push(DeferredEditorAction::Dispatch(Box::new(Redo)));
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn resolve_vim_motion(
        &mut self,
        ks: &Keystroke,
        ed: &Entity<EditorState>,
        cx: &Context<Self>,
    ) -> Option<usize> {
        if ks.modifiers.control || ks.modifiers.alt {
            return None;
        }
        let text = ed.read(cx).value().to_string();
        let cur = ed.read(cx).cursor().min(text.len());
        let key = ks.key.as_str();
        let ch = effective_char(ks);

        // `G` uses count as absolute 1-based line number (or EOF if no count).
        if ch == Some('G') {
            return if let Some(line) = self.keymap_rt.pending_count.take() {
                Some(offset_of_line(&text, line.saturating_sub(1)))
            } else {
                Some(text.len())
            };
        }

        let count = self.keymap_rt.take_count();
        match (key, ch) {
            ("left" | "backspace", _) | (_, Some('h')) => {
                let mut pos = cur;
                for _ in 0..count {
                    pos = prev_char_on_line(&text, pos);
                }
                Some(pos)
            }
            ("right" | "space", _) | (_, Some('l')) => {
                let mut pos = cur;
                for _ in 0..count {
                    pos = next_char_on_line(&text, pos);
                }
                Some(pos)
            }
            ("down" | "enter", _) | (_, Some('j')) => {
                Some(move_vertical_offset(&text, cur, count as isize))
            }
            ("up", _) | (_, Some('k')) => {
                Some(move_vertical_offset(&text, cur, -(count as isize)))
            }
            ("home", _) | (_, Some('0')) => Some(line_bounds_at(&text, cur).0),
            (_, Some('^')) => Some(first_non_blank_on_line(&text, cur)),
            ("end", _) | (_, Some('$')) => Some(line_bounds_at(&text, cur).1),
            (_, Some('w')) => {
                let mut pos = cur;
                for _ in 0..count {
                    pos = next_word_start(&text, pos);
                }
                Some(pos)
            }
            (_, Some('b')) => {
                let mut pos = cur;
                for _ in 0..count {
                    pos = prev_word_start(&text, pos);
                }
                Some(pos)
            }
            (_, Some('e')) => {
                let mut pos = cur;
                for _ in 0..count {
                    pos = next_word_end_inclusive(&text, pos);
                }
                Some(pos)
            }
            ("pageup", _) => Some(move_vertical_offset(&text, cur, -(20 * count as isize))),
            ("pagedown", _) => Some(move_vertical_offset(&text, cur, 20 * count as isize)),
            _ => None,
        }
    }

    fn move_lines(
        &self,
        ed: &Entity<EditorState>,
        delta: isize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = ed.read(cx).value().to_string();
        let cur = ed.read(cx).cursor();
        let target = move_vertical_offset(&text, cur, delta);
        ed.update(cx, |st, cx| st.set_selected_range(target..target, cx));
    }

    fn apply_visual_range(
        &self,
        ed: &Entity<EditorState>,
        anchor: usize,
        head: usize,
        linewise: bool,
        cx: &mut Context<Self>,
    ) {
        let text = ed.read(cx).value().to_string();
        let (start, end) = if linewise {
            let lo = anchor.min(head).min(text.len());
            let hi = anchor.max(head).min(text.len());
            let (ls, _) = line_bounds_at(&text, lo);
            let (_, le) = line_bounds_at(&text, hi);
            let end = if le < text.len() { le + 1 } else { le };
            (ls, end)
        } else {
            let lo = anchor.min(head).min(text.len());
            let hi = anchor.max(head).min(text.len());
            let end = if hi < text.len() && lo == hi {
                next_char_boundary(&text, hi)
            } else {
                hi
            };
            (lo, end)
        };
        ed.update(cx, |st, cx| st.set_selected_range(start..end, cx));
    }

    fn refresh_visual_selection(
        &self,
        ed: &Entity<EditorState>,
        linewise: bool,
        cx: &mut Context<Self>,
    ) {
        let cur = ed.read(cx).cursor();
        let anchor = self.keymap_rt.visual_anchor.unwrap_or(cur);
        self.apply_visual_range(ed, anchor, cur, linewise, cx);
    }

    fn vim_delete_range(
        &mut self,
        ed: &Entity<EditorState>,
        range: Range<usize>,
        enter_insert: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit() {
            return;
        }
        let text = ed.read(cx).value().to_string();
        let start = range.start.min(text.len());
        let end = range.end.min(text.len());
        if end > start {
            cx.write_to_clipboard(ClipboardItem::new_string(text[start..end].to_string()));
            self.keymap_rt.yank_linewise = false;
            ed.update(cx, |st, cx| {
                st.set_selected_range(start..end, cx);
                st.replace("", window, cx);
            });
        }
        if enter_insert {
            self.keymap_rt.modal_mode = ModalSubMode::Insert;
        }
    }

    fn vim_yank_range(
        &mut self,
        ed: &Entity<EditorState>,
        range: Range<usize>,
        linewise: bool,
        cx: &mut Context<Self>,
    ) {
        let text = ed.read(cx).value().to_string();
        let start = range.start.min(text.len());
        let end = range.end.min(text.len());
        if end > start {
            cx.write_to_clipboard(ClipboardItem::new_string(text[start..end].to_string()));
            self.keymap_rt.yank_linewise = linewise;
        }
    }

    fn vim_delete_lines(
        &mut self,
        ed: &Entity<EditorState>,
        count: usize,
        enter_insert: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit() {
            return;
        }
        let text = ed.read(cx).value().to_string();
        let cur = ed.read(cx).cursor().min(text.len());
        let (ls, mut le) = line_bounds_at(&text, cur);
        for _ in 1..count {
            if le + 1 <= text.len() && text.as_bytes().get(le) == Some(&b'\n') {
                le = line_bounds_at(&text, le + 1).1;
            } else {
                break;
            }
        }
        if enter_insert {
            // `cc`: preserve indentation and enter insert on cleared line.
            let indent = leading_whitespace(&text[ls..le]).to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(format!("{}\n", &text[ls..le])));
            self.keymap_rt.yank_linewise = true;
            ed.update(cx, |st, cx| {
                st.set_selected_range(ls..le, cx);
                st.replace(indent, window, cx);
            });
            self.keymap_rt.modal_mode = ModalSubMode::Insert;
        } else {
            let del_range = if le < text.len() && text.as_bytes().get(le) == Some(&b'\n') {
                ls..(le + 1)
            } else if ls > 0 && text.as_bytes().get(ls - 1) == Some(&b'\n') {
                (ls - 1)..le
            } else {
                ls..le
            };
            let yanked = format!("{}\n", &text[ls..le]);
            cx.write_to_clipboard(ClipboardItem::new_string(yanked));
            self.keymap_rt.yank_linewise = true;
            ed.update(cx, |st, cx| {
                st.set_selected_range(del_range, cx);
                st.replace("", window, cx);
            });
        }
    }

    fn vim_yank_lines(&mut self, ed: &Entity<EditorState>, count: usize, cx: &mut Context<Self>) {
        let text = ed.read(cx).value().to_string();
        let cur = ed.read(cx).cursor().min(text.len());
        let (ls, mut le) = line_bounds_at(&text, cur);
        for _ in 1..count {
            if le + 1 <= text.len() && text.as_bytes().get(le) == Some(&b'\n') {
                le = line_bounds_at(&text, le + 1).1;
            } else {
                break;
            }
        }
        let yanked = format!("{}\n", &text[ls..le]);
        cx.write_to_clipboard(ClipboardItem::new_string(yanked));
        self.keymap_rt.yank_linewise = true;
    }

    fn vim_paste(
        &mut self,
        ed: &Entity<EditorState>,
        before: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        if clip.is_empty() {
            return;
        }
        let text = ed.read(cx).value().to_string();
        let cur = ed.read(cx).cursor().min(text.len());
        let linewise = self.keymap_rt.yank_linewise || clip.ends_with('\n');
        if linewise {
            let body = clip.strip_suffix('\n').unwrap_or(&clip);
            let (ls, le) = line_bounds_at(&text, cur);
            if before {
                let insert_str = format!("{body}\n");
                ed.update(cx, |st, cx| {
                    st.set_selected_range(ls..ls, cx);
                    st.replace(insert_str, window, cx);
                    st.set_selected_range(ls..ls, cx);
                });
            } else {
                let insert_str = format!("\n{body}");
                let target = le + 1;
                ed.update(cx, |st, cx| {
                    st.set_selected_range(le..le, cx);
                    st.replace(insert_str, window, cx);
                    st.set_selected_range(target..target, cx);
                });
            }
        } else {
            let pos = if before {
                cur
            } else {
                next_char_on_line(&text, cur)
            };
            ed.update(cx, |st, cx| {
                st.set_selected_range(pos..pos, cx);
                st.replace(clip, window, cx);
            });
        }
    }

    fn join_current_line(
        &self,
        ed: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = ed.read(cx).value().to_string();
        let cur = ed.read(cx).cursor().min(text.len());
        let (_, le) = line_bounds_at(&text, cur);
        if le >= text.len() {
            return;
        }
        let next_start = le + 1;
        let next_first = first_non_blank_on_line(&text, next_start);
        ed.update(cx, |st, cx| {
            st.set_selected_range(le..next_first, cx);
            st.replace(" ", window, cx);
        });
    }

    fn emacs_move(
        &self,
        ed: &Entity<EditorState>,
        compute_target: impl FnOnce(&str, usize) -> usize,
        cx: &mut Context<Self>,
    ) {
        let text = ed.read(cx).value().to_string();
        let cur = ed.read(cx).cursor().min(text.len());
        let target = compute_target(&text, cur).min(text.len());
        if let Some(mark) = self.keymap_rt.emacs_mark {
            let lo = mark.min(target);
            let hi = mark.max(target);
            ed.update(cx, |st, cx| st.set_selected_range(lo..hi, cx));
        } else {
            ed.update(cx, |st, cx| st.set_selected_range(target..target, cx));
        }
    }
}

#[allow(dead_code)]
fn _keep_input_action_imports_used() {
    let _ = (
        Copy,
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveToStart,
        MoveToEnd,
        MoveToPreviousWord,
        MoveToNextWord,
        DeleteToEndOfLine,
    );
}

impl Render for FilePreviewPaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let filename = self.filename();
        let (file_icon, file_icon_color) = language_icon_and_color(&filename, &tokens);
        let is_dark = tokens.is_dark;
        let status_bg = if is_dark {
            Hsla::black().opacity(0.18)
        } else {
            Hsla::black().opacity(0.035)
        };

        let (cursor_ln, cursor_col, line_count, body_el) = if let Some(ed) = &self.editor {
            self.keymap_rt.sync_keymap(settings.editor_keymap);
            let cur_show = settings.viewer_line_numbers;
            let cur_wrap = settings.editor_word_wrap;
            let cur_tab = settings.editor_tab_size;
            let cur_spaces = settings.editor_insert_spaces;
            if cur_show != self.last_line_numbers
                || cur_wrap != self.last_word_wrap
                || cur_tab != self.last_tab_size
                || cur_spaces != self.last_insert_spaces
            {
                self.last_line_numbers = cur_show;
                self.last_word_wrap = cur_wrap;
                self.last_tab_size = cur_tab;
                self.last_insert_spaces = cur_spaces;
                ed.update(cx, |st, cx| {
                    st.set_line_number(cur_show, window, cx);
                    st.set_soft_wrap(cur_wrap, window, cx);
                    st.set_tab_size(
                        TabSize {
                            tab_size: cur_tab as usize,
                            hard_tabs: !cur_spaces,
                        },
                        cx,
                    );
                });
            }
            let pos = ed.read(cx).cursor_position();
            let lines = ed.read(cx).text().lines_len().max(1);
            let editor_el = Editor::new(ed)
                .appearance(false)
                .bordered(false)
                .readonly(self.is_truncated)
                .font_family(tokens.font_family.clone())
                .text_size(px(settings.viewer_font_size))
                .size_full();
            (
                pos.line as usize + 1,
                pos.character as usize + 1,
                lines,
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .capture_key_down(cx.listener(|this, _: &KeyDownEvent, window, cx| {
                        if this.consumed_keystroke {
                            this.consumed_keystroke = false;
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }))
                    .child(editor_el)
                    .into_any_element(),
            )
        } else {
            let el = match &self.fallback {
                Some(Ok(FileViewerContent::Directory {
                    entries,
                    total_dirs,
                    total_files,
                })) => {
                    let entries_owned = entries.clone();
                    let dirs_n = *total_dirs;
                    let files_n = *total_files;
                    let parent_dir = self.path.parent().map(Path::to_path_buf);
                    let show_hidden = self.dir_show_hidden;
                    let hover_bg = tokens.hover_bg;
                    let path_display = self.path.display().to_string();
                    let pane_id = self.pane_id;
                    let mut crumbs: Vec<(String, PathBuf)> = Vec::new();
                    let mut acc = PathBuf::new();
                    for comp in self.path.components() {
                        acc.push(comp.as_os_str());
                        let seg = comp.as_os_str().to_string_lossy().into_owned();
                        crumbs.push((if seg == "/" { "/".to_string() } else { seg }, acc.clone()));
                    }
                    let crumb_start = crumbs.len().saturating_sub(3);
                    let visible_crumbs = crumbs[crumb_start..].to_vec();

                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        // Quiet Folder Breadcrumb & Controls Bar
                        .child(
                            div()
                                .flex_none()
                                .px(px(12.0))
                                .py(px(7.0))
                                .border_b_1()
                                .border_color(tokens.border_subtle.opacity(0.7))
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
                                        .gap(px(4.0))
                                        .when_some(parent_dir, |d, parent| {
                                            d.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "dir-up-{}",
                                                        pane_id.0
                                                    )))
                                                    .cursor_pointer()
                                                    .w(px(22.0))
                                                    .h(px(22.0))
                                                    .rounded(px(5.0))
                                                    .hover(move |s| s.bg(hover_bg))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.navigate_directory(parent.clone(), cx);
                                                    }))
                                                    .child(
                                                        Icon::new(IconName::ArrowUp)
                                                            .size(px(12.0))
                                                            .text_color(tokens.text_muted),
                                                    ),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .flex()
                                                .items_center()
                                                .gap(px(2.0))
                                                .children(visible_crumbs.into_iter().enumerate().map(
                                                    |(ci, (seg, seg_path))| {
                                                        let is_last = seg_path == self.path;
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "dir-crumb-{}-{ci}",
                                                                pane_id.0
                                                            )))
                                                            .cursor_pointer()
                                                            .px(px(5.0))
                                                            .py(px(2.0))
                                                            .rounded(px(4.5))
                                                            .hover(move |s| s.bg(hover_bg))
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(3.0))
                                                            .text_size(px(11.5))
                                                            .font_weight(if is_last {
                                                                FontWeight::MEDIUM
                                                            } else {
                                                                FontWeight::NORMAL
                                                            })
                                                            .text_color(if is_last {
                                                                tokens.text
                                                            } else {
                                                                tokens.text_muted
                                                            })
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.navigate_directory(
                                                                        seg_path.clone(),
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .when(ci > 0, |d| {
                                                                d.child(
                                                                    Icon::new(
                                                                        IconName::ChevronRight,
                                                                    )
                                                                    .size(px(10.0))
                                                                    .text_color(tokens.text_faint),
                                                                )
                                                            })
                                                            .child(seg)
                                                    },
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "dir-hidden-{}",
                                                    pane_id.0
                                                )))
                                                .cursor_pointer()
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded(px(5.0))
                                                .bg(if show_hidden {
                                                    tokens.accent.opacity(0.16)
                                                } else {
                                                    Hsla::transparent_black()
                                                })
                                                .hover(move |s| s.bg(hover_bg))
                                                .text_size(px(10.5))
                                                .text_color(if show_hidden {
                                                    tokens.text
                                                } else {
                                                    tokens.text_faint
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.dir_show_hidden = !this.dir_show_hidden;
                                                    let p = this.path.clone();
                                                    this.navigate_directory(p, cx);
                                                }))
                                                .child(if show_hidden {
                                                    "Hidden: On"
                                                } else {
                                                    "Hidden"
                                                }),
                                        )
                                        .child(
                                            div()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(10.5))
                                                .text_color(tokens.text_faint)
                                                .child(format!(
                                                    "{dirs_n} dir{} · {files_n} file{}",
                                                    if dirs_n == 1 { "" } else { "s" },
                                                    if files_n == 1 { "" } else { "s" }
                                                )),
                                        ),
                                ),
                        )
                        // Scrollable Folder Entries List
                        .child(if entries_owned.is_empty() {
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(6.0))
                                .child(
                                    Icon::new(IconName::FolderOpen)
                                        .size(px(26.0))
                                        .text_color(tokens.text_faint),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(tokens.text_muted)
                                        .child("Empty folder"),
                                )
                                .child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .child(path_display),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .id(SharedString::from(format!("dir-scroll-{}", pane_id.0)))
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scrollbar()
                                .p(px(8.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children(entries_owned.into_iter().enumerate().map(|(idx, ent)| {
                                    let is_dir = ent.is_dir;
                                    let entry_path = ent.path.clone();
                                    let (ico, col) = if is_dir {
                                        (IconName::Folder, tokens.ansi_palette[3])
                                    } else {
                                        language_icon_and_color(&ent.name, &tokens)
                                    };
                                    div()
                                        .id(SharedString::from(format!(
                                            "dir-ent-{}-{idx}",
                                            pane_id.0
                                        )))
                                        .cursor_pointer()
                                        .w_full()
                                        .h(px(30.0))
                                        .px(px(10.0))
                                        .rounded(px(7.0))
                                        .hover(move |s| s.bg(hover_bg))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(10.0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if is_dir {
                                                this.navigate_directory(entry_path.clone(), cx);
                                            } else {
                                                cx.emit(FilePreviewEvent::OpenPath(
                                                    entry_path.clone(),
                                                ));
                                            }
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    Icon::new(ico).size(px(14.0)).text_color(col),
                                                )
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(px(12.2))
                                                        .font_weight(if is_dir {
                                                            FontWeight::MEDIUM
                                                        } else {
                                                            FontWeight::NORMAL
                                                        })
                                                        .text_color(tokens.text)
                                                        .child(ent.name),
                                                )
                                                .when(ent.git_modified, |d| {
                                                    d.child(
                                                        div()
                                                            .w(px(5.5))
                                                            .h(px(5.5))
                                                            .rounded_full()
                                                            .flex_shrink_0()
                                                            .bg(kt.warning),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(10.5))
                                                .text_color(tokens.text_faint)
                                                .child(if is_dir {
                                                    "Folder".to_string()
                                                } else {
                                                    format_bytes(ent.size_bytes)
                                                })
                                                .when(is_dir, |d| {
                                                    d.child(
                                                        Icon::new(IconName::ChevronRight)
                                                            .size(px(11.0))
                                                            .text_color(tokens.text_faint),
                                                    )
                                                }),
                                        )
                                }))
                                .into_any_element()
                        })
                        .into_any_element()
                }
                Some(Ok(FileViewerContent::Binary { size_bytes, hint })) => div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(Icon::new(file_icon).size(px(28.0)).text_color(file_icon_color))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child(hint.clone()),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.5))
                            .text_color(tokens.text_muted)
                            .child(format_bytes(*size_bytes)),
                    )
                    .into_any_element(),
                Some(Err(err)) => div()
                    .p(px(16.0))
                    .text_size(px(12.5))
                    .text_color(kt.danger)
                    .child(err.clone())
                    .into_any_element(),
                _ => div().flex_1().into_any_element(),
            };
            (0, 0, 0, el)
        };

        let is_dir_view = matches!(
            self.fallback,
            Some(Ok(FileViewerContent::Directory { .. }))
        );
        let dir_summary = match &self.fallback {
            Some(Ok(FileViewerContent::Directory {
                total_dirs,
                total_files,
                ..
            })) => Some(format!(
                "{total_dirs} folder{}, {total_files} file{}",
                if *total_dirs == 1 { "" } else { "s" },
                if *total_files == 1 { "" } else { "s" }
            )),
            _ => None,
        };
        let is_dirty = self.is_dirty;
        let is_truncated = self.is_truncated;
        let size_bytes = self.size_bytes;
        let lang_label = self.language_label.clone();
        let active_keymap = settings.editor_keymap;
        let in_cmd_bar = self.keymap_rt.modal_mode == ModalSubMode::Command;
        let cmd_text = self.keymap_rt.command_buf.clone();
        let pending_chord = self.keymap_rt.pending_display();
        let status_hint = self.keymap_rt.status_hint.clone();
        let (mode_badge_label, mode_badge_color) = match active_keymap {
            EditorKeymap::Direct => ("DIRECT".to_string(), tokens.text_muted),
            EditorKeymap::Nano => ("NANO".to_string(), tokens.ansi_palette[6]),
            EditorKeymap::Emacs => {
                if self.keymap_rt.emacs_mark.is_some() {
                    ("EMACS · MARK".to_string(), tokens.accent)
                } else {
                    ("EMACS".to_string(), tokens.ansi_palette[5])
                }
            }
            EditorKeymap::Vim => match self.keymap_rt.modal_mode {
                ModalSubMode::Normal => ("VIM · NORMAL".to_string(), tokens.accent),
                ModalSubMode::Insert => ("VIM · INSERT".to_string(), kt.success),
                ModalSubMode::Visual => ("VIM · VISUAL".to_string(), kt.warning),
                ModalSubMode::VisualLine => ("VIM · V-LINE".to_string(), kt.warning),
                ModalSubMode::Command => ("VIM · CMD".to_string(), tokens.ansi_palette[4]),
            },
            EditorKeymap::Helix => match self.keymap_rt.modal_mode {
                ModalSubMode::Normal => ("HELIX · NOR".to_string(), tokens.accent),
                ModalSubMode::Insert => ("HELIX · INS".to_string(), kt.success),
                ModalSubMode::Visual | ModalSubMode::VisualLine => {
                    ("HELIX · SEL".to_string(), kt.warning)
                }
                ModalSubMode::Command => ("HELIX · CMD".to_string(), tokens.ansi_palette[4]),
            },
        };
        let hover_bg = tokens.hover_bg;

        div()
            .id(SharedString::from(format!("fprev-pane-{}", self.pane_id.0)))
            .size_full()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.editor.is_none() {
                        window.focus(&this.focus_handle, cx);
                    }
                    cx.emit(FilePreviewEvent::Focused(this.pane_id));
                }),
            )
            // Seamless Code Editor body (zero double header — metadata & actions live in the unified 28px pane header)
            .child(body_el)
            // Quiet VS Code-style bottom status strip with interactive keymap badge & colon command bar
            .child(
                div()
                    .h(px(23.0))
                    .px(px(10.0))
                    .flex_none()
                    .bg(status_bg)
                    .border_t_1()
                    .border_color(tokens.border_subtle.opacity(0.75))
                    .flex()
                    .items_center()
                    .justify_between()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.0))
                    .text_color(tokens.text_faint)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .when(self.editor.is_some(), |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "editor-keymap-pill-{}",
                                            self.pane_id.0
                                        )))
                                        .px(px(6.0))
                                        .h(px(16.0))
                                        .rounded(px(4.0))
                                        .bg(mode_badge_color.opacity(0.14))
                                        .hover(move |s| s.bg(hover_bg))
                                        .flex()
                                        .items_center()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(9.5))
                                        .text_color(mode_badge_color)
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            cx.emit(FilePreviewEvent::CycleKeymap);
                                        }))
                                        .child(mode_badge_label),
                                )
                            })
                            .when(in_cmd_bar, |d| {
                                d.child(
                                    div()
                                        .px(px(6.0))
                                        .h(px(16.0))
                                        .rounded(px(4.0))
                                        .bg(tokens.accent.opacity(0.16))
                                        .flex()
                                        .items_center()
                                        .text_color(tokens.text)
                                        .child(format!(":{cmd_text}▍")),
                                )
                            })
                            .when_some(pending_chord.filter(|_| !in_cmd_bar), |d, chord| {
                                d.child(div().text_color(tokens.accent).child(chord))
                            })
                            .when_some(status_hint.filter(|_| !in_cmd_bar), |d, hint| {
                                d.child(div().text_color(tokens.text_muted).child(hint))
                            })
                            .when_some(dir_summary, |d, summary| d.child(summary))
                            .when(!in_cmd_bar && line_count > 0, |d| {
                                d.child(format!("Ln {cursor_ln}, Col {cursor_col}"))
                            })
                            .when(!in_cmd_bar && size_bytes > 0, |d| {
                                d.child(format_bytes(size_bytes))
                            })
                            .when(is_dirty, |d| {
                                d.child(div().text_color(kt.warning).child("Modified · ⌘S"))
                            })
                            .when(is_truncated, |d| {
                                d.child(
                                    div()
                                        .text_color(tokens.text_muted)
                                        .child("Truncated · Read-only"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .when(!is_dir_view, |d| d.child("UTF-8"))
                            .child(
                                div()
                                    .text_color(if is_dir_view {
                                        tokens.ansi_palette[3]
                                    } else {
                                        file_icon_color.opacity(0.90)
                                    })
                                    .child(lang_label),
                            ),
                    ),
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExCommand {
    Write,
    Quit,
    WriteQuit,
    JumpLine(usize),
    NoOp,
    Unknown(String),
}

fn parse_ex_command(raw: &str) -> ExCommand {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ExCommand::NoOp;
    }
    if let Ok(line) = trimmed.parse::<usize>() {
        return ExCommand::JumpLine(line);
    }
    match trimmed {
        "w" | "write" => ExCommand::Write,
        "q" | "q!" | "quit" => ExCommand::Quit,
        "wq" | "wq!" | "x" | "x!" => ExCommand::WriteQuit,
        other => ExCommand::Unknown(other.to_string()),
    }
}

fn is_bare_modifier_key(key: &str) -> bool {
    matches!(
        key,
        "shift" | "control" | "alt" | "platform" | "cmd" | "meta" | "super" | "capslock"
    )
}

fn effective_char(ks: &Keystroke) -> Option<char> {
    if let Some(s) = ks.key_char.as_deref() {
        let mut chars = s.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return Some(c);
        }
    }
    let mut chars = ks.key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if ks.modifiers.shift && c.is_ascii_alphabetic() {
            return Some(c.to_ascii_uppercase());
        }
        return Some(c);
    }
    None
}

fn clamp_char_boundary(text: &str, idx: usize) -> usize {
    let mut i = idx.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(text: &str, idx: usize) -> usize {
    let i = clamp_char_boundary(text, idx);
    if i >= text.len() {
        return text.len();
    }
    i + text[i..].chars().next().map_or(0, char::len_utf8)
}

fn prev_char_boundary(text: &str, idx: usize) -> usize {
    let i = clamp_char_boundary(text, idx);
    if i == 0 {
        return 0;
    }
    text[..i]
        .char_indices()
        .next_back()
        .map_or(0, |(pos, _)| pos)
}

fn line_bounds_at(text: &str, idx: usize) -> (usize, usize) {
    let i = clamp_char_boundary(text, idx);
    let start = text[..i].rfind('\n').map_or(0, |p| p + 1);
    let end = text[i..].find('\n').map_or(text.len(), |p| i + p);
    (start, end)
}

fn next_char_on_line(text: &str, idx: usize) -> usize {
    let (_, le) = line_bounds_at(text, idx);
    if idx >= le {
        le
    } else {
        next_char_boundary(text, idx).min(le)
    }
}

fn prev_char_on_line(text: &str, idx: usize) -> usize {
    let (ls, _) = line_bounds_at(text, idx);
    if idx <= ls {
        ls
    } else {
        prev_char_boundary(text, idx).max(ls)
    }
}

fn first_non_blank_on_line(text: &str, idx: usize) -> usize {
    let (ls, le) = line_bounds_at(text, idx);
    for (rel, ch) in text[ls..le].char_indices() {
        if !matches!(ch, ' ' | '\t') {
            return ls + rel;
        }
    }
    ls
}

fn leading_whitespace(line: &str) -> &str {
    let end = line
        .char_indices()
        .find(|(_, ch)| !matches!(ch, ' ' | '\t'))
        .map_or(line.len(), |(idx, _)| idx);
    &line[..end]
}

fn offset_of_line(text: &str, target_line_0based: usize) -> usize {
    if target_line_0based == 0 {
        return 0;
    }
    let mut line = 0usize;
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            line += 1;
            if line == target_line_0based {
                return (idx + 1).min(text.len());
            }
        }
    }
    line_bounds_at(text, text.len()).0
}

fn move_vertical_offset(text: &str, idx: usize, delta_lines: isize) -> usize {
    let i = clamp_char_boundary(text, idx);
    let (cur_ls, _) = line_bounds_at(text, i);
    let col_chars = text[cur_ls..i].chars().count();
    let cur_line = text[..cur_ls].bytes().filter(|&b| b == b'\n').count();
    let total_lines = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let next_line = if delta_lines >= 0 {
        (cur_line + delta_lines as usize).min(total_lines.saturating_sub(1))
    } else {
        cur_line.saturating_sub(delta_lines.unsigned_abs())
    };
    let next_ls = offset_of_line(text, next_line);
    let (_, next_le) = line_bounds_at(text, next_ls);
    let mut pos = next_ls;
    for (n, (rel, _)) in text[next_ls..next_le].char_indices().enumerate() {
        if n == col_chars {
            return next_ls + rel;
        }
        pos = next_ls + rel;
    }
    if text[next_ls..next_le].chars().count() <= col_chars {
        next_le
    } else {
        pos
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn next_word_start(text: &str, idx: usize) -> usize {
    let i = clamp_char_boundary(text, idx);
    let mut iter = text[i..].char_indices().peekable();
    let Some((_, first)) = iter.peek().copied() else {
        return text.len();
    };
    if is_word_char(first) {
        while let Some(&(_, c)) = iter.peek() {
            if is_word_char(c) {
                iter.next();
            } else {
                break;
            }
        }
    } else if !first.is_whitespace() {
        while let Some(&(_, c)) = iter.peek() {
            if !is_word_char(c) && !c.is_whitespace() {
                iter.next();
            } else {
                break;
            }
        }
    }
    while let Some(&(_, c)) = iter.peek() {
        if c.is_whitespace() {
            iter.next();
        } else {
            break;
        }
    }
    iter.peek().map_or(text.len(), |&(rel, _)| i + rel)
}

fn prev_word_start(text: &str, idx: usize) -> usize {
    let i = clamp_char_boundary(text, idx);
    if i == 0 {
        return 0;
    }
    let chars: Vec<(usize, char)> = text[..i].char_indices().collect();
    let mut k = chars.len();
    while k > 0 && chars[k - 1].1.is_whitespace() {
        k -= 1;
    }
    if k == 0 {
        return 0;
    }
    let target_word = is_word_char(chars[k - 1].1);
    while k > 0 {
        let c = chars[k - 1].1;
        if c.is_whitespace() || is_word_char(c) != target_word {
            break;
        }
        k -= 1;
    }
    chars[k].0
}

fn next_word_end_inclusive(text: &str, idx: usize) -> usize {
    let mut pos = next_char_boundary(text, idx);
    while pos < text.len() {
        let ch = text[pos..].chars().next().unwrap();
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    if pos >= text.len() {
        return text.len();
    }
    let target_word = is_word_char(text[pos..].chars().next().unwrap());
    let mut end = pos;
    for (rel, ch) in text[pos..].char_indices() {
        if ch.is_whitespace() || is_word_char(ch) != target_word {
            break;
        }
        end = pos + rel + ch.len_utf8();
    }
    end
}

#[cfg(test)]
mod keymap_tests {
    use super::*;

    #[test]
    fn line_and_word_motions_handle_multiline_code() {
        let sample = "fn main() {\n    let count = 42;\n}\n";
        assert_eq!(line_bounds_at(sample, 16), (12, 31));
        assert_eq!(first_non_blank_on_line(sample, 13), 16);
        assert_eq!(next_word_start(sample, 0), 3);
        assert_eq!(next_word_start(sample, 3), 7);
        assert_eq!(prev_word_start(sample, 16), 10);
        assert_eq!(move_vertical_offset(sample, 4, 1), 16);
        assert_eq!(move_vertical_offset(sample, 16, -1), 4);
    }

    #[test]
    fn ex_command_parser_recognizes_write_quit_and_line_jumps() {
        assert_eq!(parse_ex_command("w"), ExCommand::Write);
        assert_eq!(parse_ex_command("q"), ExCommand::Quit);
        assert_eq!(parse_ex_command("wq"), ExCommand::WriteQuit);
        assert_eq!(parse_ex_command("42"), ExCommand::JumpLine(42));
        assert_eq!(parse_ex_command("  "), ExCommand::NoOp);
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Pure-Rust line tokenizer emitting semantic Zed/GPUI highlight capture names
/// (`comment`, `string`, `keyword`, `type`, `function`, `number`, `attribute`,
/// `property`, `title`, `boolean`) mapped to absolute byte ranges in the `Rope`.
fn tokenize_code_line(
    line: &str,
    base_offset: usize,
    ext: &str,
    in_block_comment: &mut bool,
    out: &mut Vec<(Range<usize>, &'static str)>,
) {
    if line.is_empty() {
        return;
    }

    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    let hash_comments = matches!(ext, "py" | "toml" | "sh" | "zsh" | "bash" | "yaml" | "yml" | "rb");
    let slash_comments = !matches!(ext, "py" | "toml" | "sh" | "zsh" | "bash" | "yaml" | "yml" | "md");

    while i < len {
        if *in_block_comment {
            if let Some(rel) = line[i..].find("*/") {
                let end = i + rel + 2;
                out.push(((base_offset + i)..(base_offset + end), "comment"));
                *in_block_comment = false;
                i = end;
                continue;
            } else {
                out.push(((base_offset + i)..(base_offset + len), "comment"));
                break;
            }
        }

        let b = bytes[i];

        if ext == "md" && i == 0 && line.trim_start().starts_with('#') {
            out.push((base_offset..(base_offset + len), "title"));
            break;
        }

        if slash_comments && b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            out.push(((base_offset + i)..(base_offset + len), "comment"));
            break;
        }
        if hash_comments && b == b'#' {
            out.push(((base_offset + i)..(base_offset + len), "comment"));
            break;
        }
        if ext == "rs" && b == b'#' && i + 1 < len && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!') {
            out.push(((base_offset + i)..(base_offset + len), "attribute"));
            break;
        }
        if slash_comments && b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            if let Some(rel) = line[i + 2..].find("*/") {
                let end = i + 2 + rel + 2;
                out.push(((base_offset + i)..(base_offset + end), "comment"));
                i = end;
                continue;
            } else {
                out.push(((base_offset + i)..(base_offset + len), "comment"));
                *in_block_comment = true;
                break;
            }
        }

        if b == b'@' && i + 1 < len && bytes[i + 1].is_ascii_alphabetic() {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.') {
                i += 1;
            }
            out.push(((base_offset + start)..(base_offset + i), "attribute"));
            continue;
        }

        if b == b'"' || b == b'\'' || b == b'`' {
            if b == b'\'' && ext == "rs" {
                let next_is_char = i + 2 < len && bytes[i + 2] == b'\'';
                let next_is_esc_char = i + 3 < len && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'';
                if !next_is_char && !next_is_esc_char {
                    let start = i;
                    i += 1;
                    while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                    if i > start + 1 {
                        out.push(((base_offset + start)..(base_offset + i), "type"));
                    }
                    continue;
                }
            }
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let rest = line[i..].trim_start();
            let capture = if matches!(ext, "json" | "toml" | "yaml" | "yml") && rest.starts_with(':')
            {
                "property"
            } else {
                "string"
            };
            out.push(((base_offset + start)..(base_offset + i), capture));
            continue;
        }

        if b.is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_hexdigit()
                    || bytes[i] == b'.'
                    || bytes[i] == b'_'
                    || bytes[i] == b'x'
                    || bytes[i] == b'X')
            {
                i += 1;
            }
            out.push(((base_offset + start)..(base_offset + i), "number"));
            continue;
        }

        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let next_byte = bytes.get(i).copied();
            let capture = if !matches!(ext, "toml" | "yaml" | "yml" | "json") && is_keyword(word) {
                Some("keyword")
            } else if next_byte == Some(b'!') && ext == "rs" {
                i += 1;
                Some("attribute")
            } else if next_byte == Some(b'(') {
                Some("function")
            } else if matches!(ext, "toml" | "yaml" | "yml")
                && line[i..].trim_start().starts_with(['=', ':'])
            {
                Some("property")
            } else if word.starts_with(|c: char| c.is_ascii_uppercase())
                && word.chars().any(|c| c.is_ascii_lowercase())
            {
                Some("type")
            } else if matches!(word, "true" | "false" | "null" | "None" | "Some" | "Ok" | "Err") {
                Some("boolean")
            } else {
                None
            };
            if let Some(name) = capture {
                out.push(((base_offset + start)..(base_offset + i), name));
            }
            continue;
        }

        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "pub"
            | "fn"
            | "let"
            | "mut"
            | "const"
            | "static"
            | "struct"
            | "enum"
            | "impl"
            | "trait"
            | "type"
            | "where"
            | "mod"
            | "use"
            | "as"
            | "if"
            | "else"
            | "match"
            | "for"
            | "in"
            | "while"
            | "loop"
            | "break"
            | "continue"
            | "return"
            | "async"
            | "await"
            | "move"
            | "ref"
            | "self"
            | "Self"
            | "super"
            | "crate"
            | "unsafe"
            | "extern"
            | "dyn"
            | "import"
            | "export"
            | "from"
            | "default"
            | "function"
            | "class"
            | "interface"
            | "extends"
            | "implements"
            | "new"
            | "var"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "def"
            | "elif"
            | "pass"
            | "with"
            | "lambda"
            | "and"
            | "or"
            | "not"
            | "is"
            | "package"
            | "func"
            | "defer"
            | "go"
            | "select"
            | "switch"
            | "case"
    )
}
