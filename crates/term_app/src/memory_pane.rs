use crate::provider_assets::render_provider_svg;
use crate::theme::{AppThemeState, ThemeTokens, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use std::path::PathBuf;
use term_core::{
    AgentKind, MemoryDocument, MemoryDocumentKind, PaneId, WorkspaceMemorySet,
    append_shared_memory_note, delete_memory_document, load_workspace_memories,
    write_memory_document, write_memory_file_at,
};

#[derive(Debug, Clone)]
pub enum MemoryPaneEvent {
    Focused(PaneId),
    Toast(String),
}

pub struct MemoryPaneView {
    pub pane_id: PaneId,
    cwd: PathBuf,
    memory_set: WorkspaceMemorySet,
    selected_key: Option<String>,
    dirty: bool,
    search_input: Entity<InputState>,
    quick_note_input: Entity<InputState>,
    new_doc_input: Entity<InputState>,
    creating_doc: bool,
    editor: Entity<TextareaState>,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<MemoryPaneEvent> for MemoryPaneView {}

impl Focusable for MemoryPaneView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MemoryPaneView {
    pub fn new(
        pane_id: PaneId,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let memory_set = load_workspace_memories(&cwd);
        let selected_key = memory_set.documents.first().map(|d| d.key.clone());
        let initial_body = memory_set
            .documents
            .first()
            .map(|d| d.content.clone())
            .unwrap_or_default();

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search shared memory…"));
        let quick_note_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Quick fact to save into OMP MEMORY.md (Enter)…")
        });
        let new_doc_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Document name (e.g. architecture.md or GLOBAL.md)")
        });
        let editor = cx.new(|cx| {
            let mut st = TextareaState::new(window, cx)
                .placeholder("Shared OMP workspace memory markdown…")
                .rows(22);
            st.set_value(initial_body, window, cx);
            st
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &quick_note_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_quick_note(window, cx);
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &new_doc_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.create_named_document(window, cx);
                }
            },
        ));
        subs.push(cx.subscribe(&editor, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.dirty = true;
                cx.notify();
            }
        }));

        Self {
            pane_id,
            cwd,
            memory_set,
            selected_key,
            dirty: false,
            search_input,
            quick_note_input,
            new_doc_input,
            creating_doc: false,
            editor,
            focus_handle: cx.focus_handle(),
            _subs: subs,
        }
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.memory_set = load_workspace_memories(&self.cwd);
        let cur = self
            .selected_key
            .as_deref()
            .and_then(|k| self.memory_set.documents.iter().find(|d| d.key == k))
            .or_else(|| self.memory_set.documents.first())
            .cloned();
        if let Some(doc) = cur {
            self.selected_key = Some(doc.key.clone());
            self.editor
                .update(cx, |st, cx| st.set_value(doc.content, window, cx));
            self.dirty = false;
        }
        cx.notify();
    }

    fn select_doc(&mut self, doc: &MemoryDocument, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_key = Some(doc.key.clone());
        let content = doc.content.clone();
        self.editor
            .update(cx, |st, cx| st.set_value(content, window, cx));
        self.dirty = false;
        cx.notify();
    }

    fn save_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.editor.read(cx).value().to_string();
        let res = if let Some(doc) = self
            .selected_key
            .as_deref()
            .and_then(|k| self.memory_set.documents.iter().find(|d| d.key == k))
        {
            write_memory_file_at(&doc.path, &content).map(|()| doc.key.clone())
        } else {
            write_memory_document(&self.cwd, "MEMORY.md", &content)
                .map(|_| "MEMORY.md".to_string())
        };
        match res {
            Ok(key) => {
                self.selected_key = Some(key.clone());
                self.dirty = false;
                self.reload(window, cx);
                cx.emit(MemoryPaneEvent::Toast(format!(
                    "Saved {key} (synced across all agents)"
                )));
            }
            Err(err) => {
                cx.emit(MemoryPaneEvent::Toast(format!("Save failed: {err}")));
            }
        }
    }

    fn submit_quick_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.quick_note_input.read(cx).value().trim().to_string();
        if note.is_empty() {
            return;
        }
        let bullet = if note.starts_with('-') || note.starts_with('*') {
            note
        } else {
            format!("- {note}")
        };
        match append_shared_memory_note(&self.cwd, "", &bullet) {
            Ok(_) => {
                self.quick_note_input
                    .update(cx, |st, cx| st.set_value("", window, cx));
                self.selected_key = Some("MEMORY.md".to_string());
                self.reload(window, cx);
                cx.emit(MemoryPaneEvent::Toast(
                    "Added to shared OMP MEMORY.md".into(),
                ));
            }
            Err(err) => cx.emit(MemoryPaneEvent::Toast(format!("Failed: {err}"))),
        }
    }

    fn create_named_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_doc_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let key = if name.ends_with(".md") {
            name
        } else {
            format!("{name}.md")
        };
        let template = format!("# {}\n\n- ", key.trim_end_matches(".md"));
        match write_memory_document(&self.cwd, &key, &template) {
            Ok(_) => {
                self.new_doc_input
                    .update(cx, |st, cx| st.set_value("", window, cx));
                self.creating_doc = false;
                self.selected_key = Some(key.clone());
                self.reload(window, cx);
                cx.emit(MemoryPaneEvent::Toast(format!("Created {key}")));
            }
            Err(err) => cx.emit(MemoryPaneEvent::Toast(format!("Failed: {err}"))),
        }
    }

    fn delete_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self
            .selected_key
            .as_deref()
            .and_then(|k| self.memory_set.documents.iter().find(|d| d.key == k))
            .cloned()
        else {
            return;
        };
        match delete_memory_document(&doc.path) {
            Ok(()) => {
                self.selected_key = None;
                self.reload(window, cx);
                cx.emit(MemoryPaneEvent::Toast(format!("Deleted {}", doc.key)));
            }
            Err(err) => cx.emit(MemoryPaneEvent::Toast(format!("Delete failed: {err}"))),
        }
    }

    fn kind_badge_color(kind: MemoryDocumentKind) -> u32 {
        match kind {
            MemoryDocumentKind::Summary => 0x38BDF8,
            MemoryDocumentKind::LongTerm => 0x4ADE80,
            MemoryDocumentKind::Global => 0xC084FC,
            MemoryDocumentKind::Skill => 0xF59E0B,
            MemoryDocumentKind::Raw => 0x94A3B8,
            MemoryDocumentKind::Rollout => 0x94A3B8,
        }
    }
}

impl Render for MemoryPaneView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens: ThemeTokens = cx.global::<AppThemeState>().tokens.clone();
        let is_dark = tokens.is_dark;
        let rail_bg = if is_dark {
            Hsla::white().opacity(0.024)
        } else {
            Hsla::black().opacity(0.022)
        };
        let card_bg = if is_dark {
            Hsla::white().opacity(0.035)
        } else {
            Hsla::black().opacity(0.03)
        };
        let row_hover = tokens.hover_bg;
        let row_selected = tokens.active_bg;
        let border_subtle = tokens.border_subtle;

        let query = self.search_input.read(cx).value().trim().to_ascii_lowercase();
        let docs: Vec<MemoryDocument> = self
            .memory_set
            .documents
            .iter()
            .filter(|d| {
                query.is_empty()
                    || d.key.to_ascii_lowercase().contains(&query)
                    || d.title.to_ascii_lowercase().contains(&query)
                    || d.content.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let active_doc = self
            .selected_key
            .as_deref()
            .and_then(|k| self.memory_set.documents.iter().find(|d| d.key == k).cloned());

        let shared_agents = [
            AgentKind::Emu,
            AgentKind::Omp,
            AgentKind::ClaudeCode,
            AgentKind::Antigravity,
            AgentKind::Codex,
            AgentKind::Pi,
        ];

        div()
            .id(SharedString::from(format!("memory-pane-{}", self.pane_id.0)))
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().background)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.emit(MemoryPaneEvent::Focused(this.pane_id));
                }),
            )
            // Top Shared-Memory Banner
            .child(
                div()
                    .px(px(14.0))
                    .py(px(9.0))
                    .bg(rail_bg)
                    .border_b_1()
                    .border_color(border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Icon::new(IconName::Brain)
                                    .size(px(14.5))
                                    .text_color(tokens.accent),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Shared OMP Memory"),
                            )
                            .child(
                                div()
                                    .px(px(6.5))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(card_bg)
                                    .border_1()
                                    .border_color(border_subtle)
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .child(self.memory_set.workspace_slug.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(10.4))
                                    .text_color(tokens.text_faint)
                                    .child("Synced across:"),
                            )
                            .children(shared_agents.into_iter().map(|agent| {
                                let col = rgb_hex(agent.accent_hex());
                                div()
                                    .h(px(21.0))
                                    .px(px(6.0))
                                    .rounded(px(5.0))
                                    .bg(card_bg)
                                    .border_1()
                                    .border_color(border_subtle)
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(10.2))
                                    .text_color(tokens.text_muted)
                                    .child(render_provider_svg(agent.brand_icon_key(), 10.5, col))
                                    .child(agent.display_name())
                            }))
                            .child(
                                Button::new("mem-reload-btn")
                                    .icon(IconName::RefreshCw)
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.reload(window, cx);
                                    })),
                            ),
                    ),
            )
            // Body: Left Memory Documents Rail + Right Live Markdown Editor
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    // Left rail
                    .child(
                        div()
                            .w(px(236.0))
                            .flex_none()
                            .h_full()
                            .bg(rail_bg)
                            .border_r_1()
                            .border_color(border_subtle)
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(7.0))
                                    .border_b_1()
                                    .border_color(border_subtle)
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&self.search_input)
                                                .xsmall()
                                                .appearance(false)
                                                .prefix(
                                                    Icon::new(IconName::Search)
                                                        .size(px(12.0))
                                                        .text_color(tokens.text_faint),
                                                ),
                                        ),
                                    )
                                    .child(
                                        Button::new("mem-new-doc-btn")
                                            .icon(IconName::Plus)
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.creating_doc = !this.creating_doc;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when(self.creating_doc, |el| {
                                el.child(
                                    div()
                                        .p(px(8.0))
                                        .border_b_1()
                                        .border_color(border_subtle)
                                        .flex()
                                        .flex_col()
                                        .gap(px(5.0))
                                        .child(Input::new(&self.new_doc_input).xsmall())
                                        .child(
                                            div()
                                                .flex()
                                                .justify_end()
                                                .gap(px(4.0))
                                                .child(
                                                    Button::new("mem-new-cancel")
                                                        .label("Cancel")
                                                        .ghost()
                                                        .xsmall()
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.creating_doc = false;
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("mem-new-create")
                                                        .label("Create")
                                                        .primary()
                                                        .xsmall()
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.create_named_document(
                                                                    window, cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .id("mem-docs-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scrollbar()
                                    .p(px(6.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .when(docs.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .py(px(24.0))
                                                .px(px(10.0))
                                                .text_size(px(11.2))
                                                .text_color(tokens.text_muted)
                                                .child("No memory docs yet. Add a quick fact below or click +."),
                                        )
                                    })
                                    .children(docs.into_iter().map(|doc| {
                                        let active =
                                            self.selected_key.as_deref() == Some(doc.key.as_str());
                                        let badge_col = rgb_hex(Self::kind_badge_color(doc.kind));
                                        let doc_click = doc.clone();
                                        div()
                                            .id(SharedString::from(format!("mem-doc-{}", doc.key)))
                                            .px(px(8.0))
                                            .py(px(7.0))
                                            .rounded(px(7.0))
                                            .when(active, |d| d.bg(row_selected))
                                            .hover(move |s| {
                                                s.bg(if active {
                                                    row_selected
                                                } else {
                                                    row_hover
                                                })
                                            })
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.select_doc(&doc_click, window, cx);
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(11.8))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(tokens.text)
                                                            .child(doc.title),
                                                    )
                                                    .child(
                                                        div()
                                                            .px(px(5.0))
                                                            .py(px(1.0))
                                                            .rounded(px(4.0))
                                                            .bg(badge_col.opacity(0.14))
                                                            .text_size(px(9.2))
                                                            .text_color(badge_col)
                                                            .child(doc.kind.label()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(9.8))
                                                    .text_color(tokens.text_faint)
                                                    .child(doc.key)
                                                    .child(format!("{}B", doc.bytes)),
                                            )
                                    })),
                            ),
                    )
                    // Right Markdown Editor + Quick Append Bar
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .px(px(14.0))
                                    .py(px(8.0))
                                    .border_b_1()
                                    .border_color(border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(11.6))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.text)
                                                    .child(
                                                        active_doc
                                                            .as_ref()
                                                            .map(|d| d.key.clone())
                                                            .unwrap_or_else(|| {
                                                                "MEMORY.md (new)".to_string()
                                                            }),
                                                    ),
                                            )
                                            .when(self.dirty, |el| {
                                                el.child(
                                                    div()
                                                        .w(px(6.0))
                                                        .h(px(6.0))
                                                        .rounded_full()
                                                        .bg(rgb_hex(0xF59E0B)),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                Button::new("mem-copy-btn")
                                                    .icon(IconName::Copy)
                                                    .ghost()
                                                    .xsmall()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let v = this.editor.read(cx).value().to_string();
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(v),
                                                        );
                                                        cx.emit(MemoryPaneEvent::Toast(
                                                            "Copied memory markdown".into(),
                                                        ));
                                                    })),
                                            )
                                            .when(active_doc.is_some(), |el| {
                                                el.child(
                                                    Button::new("mem-del-btn")
                                                        .icon(IconName::Trash)
                                                        .ghost()
                                                        .xsmall()
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.delete_current(window, cx);
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("mem-save-btn")
                                                    .label("Save")
                                                    .icon(IconName::Save)
                                                    .primary()
                                                    .xsmall()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.save_current(window, cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .p(px(12.0))
                                    .child(Textarea::new(&self.editor).h_full()),
                            )
                            // Quick-append bar straight into shared OMP MEMORY.md
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .border_t_1()
                                    .border_color(border_subtle)
                                    .bg(rail_bg)
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&self.quick_note_input).xsmall(),
                                        ),
                                    )
                                    .child(
                                        Button::new("mem-quick-add")
                                            .label("Remember")
                                            .icon(IconName::Plus)
                                            .outline()
                                            .xsmall()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.submit_quick_note(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
    }
}
