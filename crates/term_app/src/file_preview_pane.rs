use crate::theme::{AppThemeState, ThemeTokens, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{
    Editor, EditorState, HighlightStyleResolver, InputEdit, InputEvent, InputHighlighter,
};
use gpui_kit::component::{ActiveTheme as _, Icon, Rope};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, HighlightStyle, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, SharedString, Styled, Subscription, Task, Window, div,
};
use term_core::{FileViewerContent, PaneId, load_file_for_viewer};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum FilePreviewEvent {
    Focused(PaneId),
    Saved { filename: String },
    SaveError { message: String },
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
    pub focus_handle: FocusHandle,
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
        let loaded = load_file_for_viewer(&path).map_err(|e| e.to_string());
        let show_nums = cx.global::<AppThemeState>().settings.viewer_line_numbers;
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
                        .soft_wrap(true)
                        .searchable(true)
                        .default_value(text);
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

                (Some(state), None, lang_name, size_bytes, initial, truncated)
            }
            other => {
                let (label, bytes) = match &other {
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
            focus_handle,
            _copy_task: None,
            _subs: subs,
        }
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
        let content = ed.read(cx).value().to_string();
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
}

impl Render for FilePreviewPaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let filename = self.filename();
        let (file_icon, file_icon_color) = language_icon_and_color(&filename, &tokens);
        let is_dark = matches!(settings.appearance_mode, term_core::AppearanceMode::Dark);
        let status_bg = if is_dark {
            Hsla::black().opacity(0.18)
        } else {
            Hsla::black().opacity(0.035)
        };

        let (cursor_ln, cursor_col, line_count, body_el) = if let Some(ed) = &self.editor {
            let cur_show = settings.viewer_line_numbers;
            ed.update(cx, |st, cx| {
                st.set_line_number(cur_show, window, cx);
            });
            let pos = ed.read(cx).cursor_position();
            let text_val = ed.read(cx).value();
            let lines = text_val.as_ref().lines().count().max(1);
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
                div().flex_1().min_h_0().w_full().child(editor_el).into_any_element(),
            )
        } else {
            let el = match &self.fallback {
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

        let is_dirty = self.is_dirty;
        let is_truncated = self.is_truncated;
        let size_bytes = self.size_bytes;
        let lang_label = self.language_label.clone();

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
            // Quiet VS Code-style bottom status strip
            .child(
                div()
                    .h(px(22.0))
                    .px(px(12.0))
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
                            .gap(px(12.0))
                            .when(line_count > 0, |d| {
                                d.child(format!("Ln {cursor_ln}, Col {cursor_col}"))
                            })
                            .when(size_bytes > 0, |d| d.child(format_bytes(size_bytes)))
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
                            .child("UTF-8")
                            .child(div().text_color(file_icon_color.opacity(0.90)).child(lang_label)),
                    ),
            )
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
