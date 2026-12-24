use super::*;
use gpui::{ScrollStrategy, UniformListScrollHandle, uniform_list};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Live(usize),
    Saved(usize),
}

impl Row {
    fn entry(self, view: &AgentView) -> &SessionHistoryEntry {
        match self {
            Row::Live(i) => &view.live_history[i],
            Row::Saved(i) => &view.history_entries[i],
        }
    }
}

// Keep only indices. Refilter on source or query changes, not on each streaming frame.
fn matching_rows(
    live: &[SessionHistoryEntry],
    saved: &[SessionHistoryEntry],
    project: Option<&Path>,
    query: &str,
) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    let matches = |entry: &SessionHistoryEntry| {
        if project.is_some_and(|path| entry.cwd != path) {
            return false;
        }
        query.is_empty()
            || entry.title.to_lowercase().contains(&query)
            || entry.preview.to_lowercase().contains(&query)
            || entry.cwd.to_string_lossy().to_lowercase().contains(&query)
            || entry.model.as_ref().is_some_and(|(provider, id)| {
                provider.to_lowercase().contains(&query) || id.to_lowercase().contains(&query)
            })
    };
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for (i, entry) in live.iter().enumerate() {
        if seen.insert(&entry.id) && matches(entry) {
            rows.push(Row::Live(i));
        }
    }
    // The history store already sorts pinned first, then newest first.
    for (i, entry) in saved.iter().enumerate() {
        if !entry.archived && seen.insert(&entry.id) && matches(entry) {
            rows.push(Row::Saved(i));
        }
    }
    rows
}

pub(super) fn subtitle(entry: &SessionHistoryEntry, live: bool, active: bool) -> String {
    let state = if live {
        "Running"
    } else {
        classify_session_bucket(entry, now_unix_ms()).label()
    };
    let folder = entry
        .cwd
        .file_name()
        .unwrap_or(entry.cwd.as_os_str())
        .to_string_lossy();
    let model = entry
        .model
        .as_ref()
        .map_or(entry.backend.short_label(), |(_, id)| id.as_str());
    let current = if active { "Current · " } else { "" };
    let turns = if entry.turn_count == 1 {
        "turn"
    } else {
        "turns"
    };
    format!(
        "{current}{state} · {folder} · {} {turns} · {model}",
        entry.turn_count
    )
}

pub(super) struct HistoryPicker {
    pub(super) input: Entity<TextInput>,
    pub(super) loaded: bool,
    project_only: bool,
    rows: Vec<Row>,
    selected: usize,
    selected_id: Option<String>,
    scroll: UniformListScrollHandle,
}

impl HistoryPicker {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AgentView>) -> (Self, Subscription) {
        let input = cx.new(|cx| {
            TextInput::new("Search chats, folders or models…", cx).with_font_size(px(13.0))
        });
        let sub = cx.subscribe_in(&input, window, |view, _, event, window, cx| {
            if !view.history_open {
                return;
            }
            match event {
                TextInputEvent::Changed => view.filter_history(true, cx),
                TextInputEvent::MoveDown | TextInputEvent::MoveUp => {
                    let picker = &view.history_picker;
                    let index = step_picker_selection(
                        picker.selected,
                        picker.rows.len(),
                        matches!(event, TextInputEvent::MoveDown),
                    );
                    view.select_history(index, true);
                }
                TextInputEvent::Submit => {
                    let picker = &view.history_picker;
                    if let Some(row) = picker.rows.get(picker.selected) {
                        let entry = row.entry(view);
                        let target = (entry.id.clone(), entry.cwd.clone(), entry.backend);
                        view.close_history(window, cx);
                        if !view.owns_chat(&target.0) {
                            view.open_chat(Some(target), cx);
                        }
                    }
                }
                TextInputEvent::Cancel => view.close_history(window, cx),
                TextInputEvent::Tab | TextInputEvent::ShiftTab => {
                    view.toggle_history_scope(window, cx)
                }
            }
            cx.notify();
        });
        (
            Self {
                input,
                loaded: false,
                project_only: false,
                rows: Vec::new(),
                selected: 0,
                selected_id: None,
                scroll: UniformListScrollHandle::new(),
            },
            sub,
        )
    }
}

impl AgentView {
    pub(super) fn toggle_history(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.history_open {
            self.history_open = false;
            if let Some(window) = window {
                self.focus_active_input_or_composer(window, cx);
            }
        } else {
            self.close_all_popups(cx);
            self.close_all_modals(cx);
            self.history_open = true;
            self.history_picker.input.update(cx, |input, cx| {
                input.set_value("", cx);
                if let Some(window) = window {
                    input.focus(window, cx);
                }
            });
            self.filter_history(true, cx);
            cx.emit(AgentViewEvent::RefreshLiveChats);
            self.refresh_history_entries();
        }
        cx.notify();
    }

    pub(super) fn close_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history_open = false;
        self.focus_active_input_or_composer(window, cx);
        cx.notify();
    }

    fn toggle_history_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history_picker.project_only = !self.history_picker.project_only;
        self.filter_history(true, cx);
        self.history_picker
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn filter_history(&mut self, reset: bool, cx: &App) {
        if !self.history_open {
            return;
        }
        let picker = &self.history_picker;
        let rows = matching_rows(
            &self.live_history,
            &self.history_entries,
            picker.project_only.then_some(self.cwd.as_path()),
            picker.input.read(cx).value(),
        );
        let index = if reset {
            0
        } else {
            picker
                .selected_id
                .as_ref()
                .and_then(|id| rows.iter().position(|row| row.entry(self).id == *id))
                .unwrap_or_else(|| picker.selected.min(rows.len().saturating_sub(1)))
        };
        self.history_picker.rows = rows;
        self.select_history(index, reset);
    }

    fn select_history(&mut self, index: usize, reveal: bool) {
        let id = self
            .history_picker
            .rows
            .get(index)
            .map(|row| row.entry(self).id.clone());
        let picker = &mut self.history_picker;
        picker.selected = index;
        picker.selected_id = id;
        if reveal {
            picker.scroll.scroll_to_item(index, ScrollStrategy::Top);
        }
    }

    pub(super) fn render_history(
        &self,
        key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picker = &self.history_picker;
        let count = picker.rows.len();
        let hover = bt.element_hover;
        let scope = if picker.project_only {
            "This folder"
        } else {
            "All projects"
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .flex_none()
            .child(
                bicons::icon(glyph::Clock)
                    .size(px(14.0))
                    .text_color(bt.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("History · {count}")),
            )
            .child(
                div()
                    .id(("history-scope", key))
                    .rounded(px(6.0))
                    .px(px(9.0))
                    .py(px(4.0))
                    .bg(bt.element_active)
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .child(scope)
                    .tooltip(|window, cx| Tooltip::text("Switch scope (Tab)", window, cx))
                    .on_click(
                        cx.listener(|view, _, window, cx| view.toggle_history_scope(window, cx)),
                    ),
            )
            .child(
                ghost_icon_btn(("agent-hist-close", key), glyph::X, false, bt)
                    .on_click(cx.listener(|view, _, window, cx| view.close_history(window, cx))),
            );
        let results = if count == 0 {
            let message = if !picker.loaded {
                "Loading history…"
            } else if !picker.input.read(cx).value().is_empty() {
                "No matching chats"
            } else if picker.project_only {
                "No chats in this folder"
            } else {
                "No saved chats"
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(bt.text_muted)
                .child(message)
                .into_any_element()
        } else {
            uniform_list(
                ("history-results", key),
                count,
                cx.processor(move |view, range: Range<usize>, _, cx| {
                    let theme = BezelTheme::of(cx).clone();
                    range
                        .filter_map(|i| {
                            let row = *view.history_picker.rows.get(i)?;
                            let entry = row.entry(view);
                            Some(render_history_row(
                                entry,
                                view.owns_chat(&entry.id),
                                i == view.history_picker.selected,
                                matches!(row, Row::Live(_)),
                                key,
                                &theme,
                                cx,
                            ))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .min_h_0()
            .w_full()
            .track_scroll(&picker.scroll)
            .into_any_element()
        };
        let panel = div()
            .id(("chat-history", key))
            .occlude()
            .w_full()
            .max_w(px(680.0))
            .h_full()
            .max_h(px(680.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(12.0))
            .rounded(px(14.0))
            .overflow_hidden()
            .shadow(frame_shadows())
            .bg(bt.surface_overlay)
            .border_1()
            .border_color(bt.border)
            .text_size(px(12.5))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(
                div()
                    .h(px(36.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .bg(bt.surface)
                    .border_1()
                    .border_color(bt.border)
                    .child(
                        bicons::icon(glyph::Search)
                            .size(px(14.0))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(picker.input.clone()),
                    ),
            )
            .child(results)
            .child(
                div()
                    .text_color(bt.text_muted)
                    .text_size(px(11.0))
                    .truncate()
                    .child("↑ ↓  Select     ↵  Open     Tab  Switch scope     Esc  Close"),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p(px(12.0))
            .child(
                div()
                    .id(("history-scrim", key))
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(bt.scrim())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, window, cx| {
                            view.close_history(window, cx);
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(panel)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, cwd: &str) -> SessionHistoryEntry {
        SessionHistoryEntry {
            id: id.into(),
            title: format!("Chat {id}"),
            backend: AgentBackend::Emu,
            cwd: cwd.into(),
            model: Some(("Provider".into(), "Model-42".into())),
            preview: "Résumé of the changes".into(),
            turn_count: 1,
            total_cost_usd: None,
            pinned: false,
            archived: false,
            updated_ms: 0,
            items: vec![],
            plan_steps: vec![],
        }
    }

    #[test]
    fn live_chats_precede_pins_without_duplicates_or_archived_rows() {
        let live = [chat("streaming", "/app")];
        let mut saved = [
            chat("pin", "/app"),
            live[0].clone(),
            chat("old", "/app"),
            chat("hidden", "/app"),
        ];
        saved[0].pinned = true;
        saved[3].archived = true;
        assert_eq!(
            matching_rows(&live, &saved, None, ""),
            [Row::Live(0), Row::Saved(0), Row::Saved(2)]
        );
    }

    #[test]
    fn search_matches_metadata_and_exact_folder_without_transcript_items() {
        let live = [chat("live", "/app-other")];
        let saved = [chat("saved", "/app")];
        for query in [" SAVED ", "résumé", "PROVIDER", "model-42", "/app", ""] {
            assert_eq!(
                matching_rows(&live, &saved, Some(Path::new("/app")), query),
                [Row::Saved(0)]
            );
        }
        assert_eq!(matching_rows(&live, &saved, None, "-OTHER"), [Row::Live(0)]);
        assert!(matching_rows(&live, &saved, None, "not in history").is_empty());
    }
}
