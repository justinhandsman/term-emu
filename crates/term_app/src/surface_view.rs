use crate::components::{
    ActionButton, Badge, BadgeSize, Banner, ButtonVariant, CodeBlock, EmptyState, IconButton,
    IconName, MarkdownView, PaneHeader, SectionHeader, StatusDot, Tone, icon,
};
use crate::theme::{AppThemeState, bezel_theme, ui_font_mono, ui_font_sans};
use bezel::theme::Theme as BezelTheme;
use bezel::ui::scroll;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Axis, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, };
use crate::theme::px;
use std::path::PathBuf;
use std::time::Duration;
use term_core::{
    ExtensionManifest, PaneId, SurfaceFrame, SurfaceNode, SurfaceRunner, SurfaceSnapshot,
    SurfaceTextSize, SurfaceTone,
};

#[derive(Debug, Clone)]
pub enum SurfaceViewEvent {
    Focused(PaneId),
}

fn map_tone(tone: SurfaceTone) -> Tone {
    match tone {
        SurfaceTone::Neutral => Tone::Neutral,
        SurfaceTone::Accent => Tone::Accent,
        SurfaceTone::Info => Tone::Info,
        SurfaceTone::Success => Tone::Success,
        SurfaceTone::Warning => Tone::Warning,
        SurfaceTone::Danger => Tone::Danger,
    }
}

fn surface_info_color(bt: &BezelTheme) -> Hsla {
    bezel::theme::oklch(if bt.appearance.is_dark() { 0.74 } else { 0.52 }, 0.145, 240.0)
}

/// Native GPUI pane hosting an external Tern Surface Protocol (TSP) subprocess extension.
pub struct SurfaceView {
    pub pane_id: PaneId,
    pub manifest: ExtensionManifest,
    pub cwd: PathBuf,
    runner: Option<SurfaceRunner>,
    snapshot: SurfaceSnapshot,
    last_revision: u64,
    spawn_error: Option<String>,
    dismissed_error: Option<String>,
    logs_open: bool,
    copied_logs: bool,
    focus_sub_registered: bool,
    frame_scroll_handle: ScrollHandle,
    logs_scroll_handle: ScrollHandle,
    pub focus_handle: FocusHandle,
    _poll_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SurfaceViewEvent> for SurfaceView {}

impl Focusable for SurfaceView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SurfaceView {
    pub fn new(
        pane_id: PaneId,
        manifest: ExtensionManifest,
        cwd: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let mut subscriptions = vec![cx.observe_global::<AppThemeState>(|_, cx| cx.notify())];
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }

        let mut view = Self {
            pane_id,
            manifest,
            cwd,
            runner: None,
            snapshot: SurfaceSnapshot::default(),
            last_revision: 0,
            spawn_error: None,
            dismissed_error: None,
            logs_open: false,
            copied_logs: false,
            focus_sub_registered: false,
            frame_scroll_handle: ScrollHandle::new(),
            logs_scroll_handle: ScrollHandle::new(),
            focus_handle,
            _poll_task: None,
            _subscriptions: subscriptions,
        };
        view.start_process(cx);
        view
    }

    pub fn display_title(&self) -> SharedString {
        SharedString::from(self.manifest.name.clone())
    }

    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if let Some(runner) = self.runner.take() {
            runner.stop();
        }
        self.dismissed_error = None;
        self.copied_logs = false;
        self.start_process(cx);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(runner) = &self.runner {
            runner.refresh();
        } else {
            self.start_process(cx);
        }
        cx.notify();
    }

    fn clear_logs(&mut self, cx: &mut Context<Self>) {
        if let Some(runner) = &self.runner {
            runner.clear_logs();
            let prev_frame = self.snapshot.frame.clone();
            let mut snap = runner.snapshot();
            if snap.frame.is_none() && prev_frame.is_some() {
                snap.frame = prev_frame;
            }
            self.last_revision = snap.revision;
            self.snapshot = snap;
        } else {
            self.snapshot.clear_logs();
        }
        self.copied_logs = false;
        cx.notify();
    }

    fn copy_logs(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.recent_logs.is_empty() {
            return;
        }
        let payload = self.snapshot.recent_logs.join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(payload));
        self.copied_logs = true;
        cx.notify();
    }

    fn dispatch_action(
        &mut self,
        action_id: String,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if let Some(runner) = &self.runner {
            runner.send_action(action_id, payload);
        }
        cx.notify();
    }

    fn start_process(&mut self, cx: &mut Context<Self>) {
        self.spawn_error = None;
        self.dismissed_error = None;
        match SurfaceRunner::spawn(&self.manifest, &self.cwd) {
            Ok(runner) => {
                let mut snap = runner.snapshot();
                // Preserve last rendered frame while the restarted process boots up.
                if snap.frame.is_none() {
                    snap.frame = self.snapshot.frame.clone();
                }
                self.last_revision = snap.revision;
                self.snapshot = snap;
                self.runner = Some(runner);
                self.start_polling(cx);
            }
            Err(err) => {
                self.runner = None;
                let err_text = err.to_string();
                self.snapshot.mark_spawn_failed(err_text.clone());
                self.last_revision = self.snapshot.revision;
                self.spawn_error = Some(err_text);
            }
        }
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        self._poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        let Some(runner) = &view.runner else {
                            return false;
                        };
                        let current_rev = runner.revision();
                        if current_rev != view.last_revision {
                            let prev_frame = view.snapshot.frame.clone();
                            let mut snap = runner.snapshot();
                            if snap.frame.is_none() && prev_frame.is_some() {
                                snap.frame = prev_frame;
                            }
                            let running = snap.running;
                            view.last_revision = snap.revision;
                            view.snapshot = snap;
                            view.copied_logs = false;
                            cx.notify();
                            return running;
                        }
                        view.snapshot.running
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn is_crashed(&self) -> bool {
        self.spawn_error.is_some() || self.snapshot.is_crashed()
    }

    fn active_error_message(&self) -> Option<String> {
        self.spawn_error
            .clone()
            .or_else(|| self.snapshot.last_error.clone())
            .or_else(|| self.snapshot.is_crashed().then(|| self.snapshot.status.clone()))
    }

    fn render_node(
        &self,
        node: &SurfaceNode,
        key_prefix: &str,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let info_color = surface_info_color(bt);
        let font_mono = ui_font_mono(bt);
        match node {
            SurfaceNode::Column { gap, children } => {
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap(px(gap.unwrap_or(10.0)))
                    .w_full()
                    .min_w_0();
                for (i, child) in children.iter().enumerate() {
                    let child_key = format!("{key_prefix}-c{i}");
                    col = col.child(self.render_node(child, &child_key, bt, cx));
                }
                col.into_any_element()
            }
            SurfaceNode::Row {
                gap,
                wrap: _,
                children,
            } => {
                // Always allow graceful wrapping + `min_w_0` so narrow inspector panes never clip or overlap.
                let mut row = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(gap.unwrap_or(8.0)));
                for (i, child) in children.iter().enumerate() {
                    let child_key = format!("{key_prefix}-r{i}");
                    row = row.child(
                        div()
                            .min_w_0()
                            .max_w_full()
                            .child(self.render_node(child, &child_key, bt, cx)),
                    );
                }
                row.into_any_element()
            }
            SurfaceNode::Card {
                title,
                subtitle,
                tone,
                children,
            } => {
                let (_, border_tint, _) = map_tone(*tone).bezel_colors(bt, info_color);
                let border = if *tone == SurfaceTone::Neutral {
                    bt.border
                } else {
                    border_tint
                };
                let mut card = div()
                    .w_full()
                    .min_w_0()
                    .p(px(14.0))
                    .rounded(px(BezelTheme::panel_radius()))
                    .bg(bt.surface_card)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .gap(px(10.0));
                if title.is_some() || subtitle.is_some() {
                    card = card.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .justify_between()
                            .gap_x(px(8.0))
                            .gap_y(px(2.0))
                            .when_some(title.clone(), |el, t| {
                                el.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child(t),
                                )
                            })
                            .when_some(subtitle.clone(), |el, s| {
                                el.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(bt.text_muted)
                                        .child(s),
                                )
                            }),
                    );
                }
                for (i, child) in children.iter().enumerate() {
                    let child_key = format!("{key_prefix}-k{i}");
                    card = card.child(self.render_node(child, &child_key, bt, cx));
                }
                card.into_any_element()
            }
            SurfaceNode::Section { title, children } => {
                let mut col = div().flex().flex_col().gap(px(8.0)).w_full().min_w_0();
                col = col.child(SectionHeader::new(title.clone()));
                for (i, child) in children.iter().enumerate() {
                    let child_key = format!("{key_prefix}-s{i}");
                    col = col.child(self.render_node(child, &child_key, bt, cx));
                }
                col.into_any_element()
            }
            SurfaceNode::Text {
                text,
                size,
                muted,
                bold,
                mono,
            } => {
                let font_px = match size {
                    SurfaceTextSize::Xs => px(10.5),
                    SurfaceTextSize::Sm => px(11.5),
                    SurfaceTextSize::Md => px(12.5),
                    SurfaceTextSize::Lg => px(15.0),
                    SurfaceTextSize::Xl => px(19.0),
                };
                div()
                    .min_w_0()
                    .max_w_full()
                    .text_size(font_px)
                    .when(*bold, |el| el.font_weight(FontWeight::SEMIBOLD))
                    .when(*mono, |el| el.font_family(font_mono.clone()))
                    .text_color(if *muted { bt.text_muted } else { bt.text })
                    .child(text.clone())
                    .into_any_element()
            }
            SurfaceNode::Badge { label, tone } => Badge::new(label.clone())
                .tone(map_tone(*tone))
                .size(BadgeSize::Sm)
                .bordered()
                .into_any_element(),
            SurfaceNode::Button {
                label,
                action_id,
                payload,
                tone,
                primary,
            } => {
                let variant = if *primary {
                    ButtonVariant::Primary
                } else if *tone == SurfaceTone::Danger {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Secondary
                };
                let aid = action_id.clone();
                let data = payload.clone();
                ActionButton::new(SharedString::from(format!("{key_prefix}-btn")), label.clone())
                    .variant(variant)
                    .compact()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dispatch_action(aid.clone(), data.clone(), cx);
                    }))
                    .into_any_element()
            }
            SurfaceNode::StatStrip { items } => div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap(px(10.0))
                .children(items.iter().map(|item| {
                    let tone = map_tone(item.tone);
                    let dot = tone.bezel_dot_color(bt, info_color);
                    div()
                        .flex_1()
                        .min_w(px(110.0))
                        .p(px(12.0))
                        .rounded(px(BezelTheme::panel_radius()))
                        .bg(bt.surface_card)
                        .border_1()
                        .border_color(bt.border)
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .overflow_hidden()
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(dot),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text_muted)
                                        .child(item.label.clone()),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(17.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(bt.text)
                                .child(item.value.clone()),
                        )
                        .when_some(item.detail.clone(), |el, detail| {
                            el.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(10.5))
                                    .text_color(bt.text_muted)
                                    .child(detail),
                            )
                        })
                }))
                .into_any_element(),
            SurfaceNode::KeyValue { items } => div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(items.iter().map(|item| {
                    let (_, _, fg) = map_tone(item.tone).bezel_colors(bt, info_color);
                    let value_color = if item.tone == SurfaceTone::Neutral {
                        bt.text
                    } else {
                        fg
                    };
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .justify_between()
                        .gap_x(px(12.0))
                        .gap_y(px(2.0))
                        .py(px(3.0))
                        .child(
                            div()
                                .min_w_0()
                                .max_w_full()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(bt.text_muted)
                                .child(item.key.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .max_w_full()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(value_color)
                                .child(item.value.clone()),
                        )
                }))
                .into_any_element(),
            SurfaceNode::Table { columns, rows } => {
                let col_count = columns
                    .len()
                    .max(rows.iter().map(Vec::len).max().unwrap_or(1))
                    .max(1);
                let min_table_width = ((col_count as f32) * 110.0).max(240.0);

                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(BezelTheme::control_radius()))
                    .border_1()
                    .border_color(bt.border)
                    .overflow_hidden()
                    .child(
                        div()
                            .id(SharedString::from(format!("{key_prefix}-tbl-scroll")))
                            .w_full()
                            .overflow_x_scroll()
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(min_table_width))
                                    .flex()
                                    .flex_col()
                                    .when(!columns.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .w_full()
                                                .px(px(10.0))
                                                .py(px(7.0))
                                                .bg(bt.surface)
                                                .border_b_1()
                                                .border_color(bt.border_faint)
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .children(columns.iter().map(|col| {
                                                    div()
                                                        .flex_1()
                                                        .min_w(px(90.0))
                                                        .truncate()
                                                        .text_size(px(10.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(bt.text_muted)
                                                        .child(col.clone())
                                                })),
                                        )
                                    })
                                    .children(rows.iter().enumerate().map(|(ri, row)| {
                                        div()
                                            .w_full()
                                            .px(px(10.0))
                                            .py(px(6.5))
                                            .when(ri > 0, |el| {
                                                el.border_t_1().border_color(bt.border_faint)
                                            })
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .children(row.iter().map(|cell| {
                                                div()
                                                    .flex_1()
                                                    .min_w(px(90.0))
                                                    .truncate()
                                                    .text_size(px(11.5))
                                                    .font_family(font_mono.clone())
                                                    .text_color(bt.text)
                                                    .child(cell.clone())
                                            }))
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            SurfaceNode::Code { language, code } => {
                let mut cb = CodeBlock::new(
                    SharedString::from(format!("{key_prefix}-code")),
                    code.clone(),
                );
                if let Some(lang) = language {
                    cb = cb.language(lang.clone());
                }
                cb.into_any_element()
            }
            SurfaceNode::Markdown { text } => {
                let hash = key_prefix.bytes().fold(0u64, |acc, b| {
                    acc.wrapping_mul(31).wrapping_add(b as u64)
                });
                MarkdownView::new(hash, text.clone()).into_any_element()
            }
            SurfaceNode::Progress { label, value, tone } => {
                let clamped = value.clamp(0.0, 1.0);
                let fill_color = map_tone(*tone).bezel_dot_color(bt, info_color);
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .when_some(label.clone(), |el, lbl| {
                        el.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .text_color(bt.text)
                                        .child(lbl),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.0))
                                        .text_color(bt.text_muted)
                                        .child(format!("{}%", (clamped * 100.0).round() as u32)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .h(px(7.0))
                            .rounded_full()
                            .bg(bt.ink(0.10))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(clamped))
                                    .rounded_full()
                                    .bg(fill_color),
                            ),
                    )
                    .into_any_element()
            }
            SurfaceNode::Divider => div()
                .w_full()
                .h(px(1.0))
                .bg(bt.border_faint)
                .my(px(4.0))
                .into_any_element(),
            SurfaceNode::Empty { title, detail } => {
                let mut empty = EmptyState::new(IconName::Puzzle, title.clone());
                if let Some(d) = detail {
                    empty = empty.description(d.clone());
                }
                empty.into_any_element()
            }
        }
    }

    fn render_frame(
        &self,
        frame: &SurfaceFrame,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let content = div()
            .id(SharedString::from(format!("surface-scroll-{pane_key}")))
            .w_full()
            .min_w_0()
            .px(px(16.0))
            .py(px(14.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .when_some(frame.subtitle.clone(), |el, sub| {
                el.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .font_family(font_mono.clone())
                        .text_color(bt.text_muted)
                        .child(sub),
                )
            })
            .children(self.snapshot.notices.iter().map(|n| {
                Banner::new(n.text.clone(), map_tone(n.tone)).icon(IconName::Sparkles)
            }))
            .children(frame.body.iter().enumerate().map(|(i, node)| {
                self.render_node(node, &format!("sp-{pane_key}-n{i}"), bt, cx)
            }));

        scroll::Viewport::new(
            SharedString::from(format!("surface-vp-{pane_key}")),
            content,
            Axis::Vertical,
        )
        .fill()
        .track_scroll(&self.frame_scroll_handle)
        .into_any_element()
    }

    fn render_logs_drawer(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let log_count = self.snapshot.recent_logs.len();
        let has_logs = log_count > 0;
        let log_rows: Vec<AnyElement> = self
            .snapshot
            .recent_logs
            .iter()
            .enumerate()
            .map(|(idx, line)| {
                let color = if line.starts_with("[stderr]") || line.starts_with("[error]") {
                    bt.danger
                } else if line.starts_with("[warn]") {
                    bt.warning
                } else {
                    bt.text_muted
                };
                div()
                    .id(SharedString::from(format!("surface-log-line-{pane_key}-{idx}")))
                    .w_full()
                    .min_w_0()
                    .text_size(px(11.0))
                    .font_family(font_mono.clone())
                    .text_color(color)
                    .child(line.clone())
                    .into_any_element()
            })
            .collect();

        let logs_body = div()
            .id(SharedString::from(format!("surface-logs-scroll-{pane_key}")))
            .w_full()
            .min_w_0()
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .when(!has_logs, |el| {
                el.child(
                    div()
                        .text_size(px(11.5))
                        .font_family(font_mono.clone())
                        .text_color(bt.text_muted)
                        .child("No stderr output or JSONL warnings captured yet."),
                )
            })
            .children(log_rows);

        div()
            .w_full()
            .h(px(176.0))
            .flex_shrink_0()
            .border_t_1()
            .border_color(bt.border)
            .bg(bt.surface)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(32.0))
                    .w_full()
                    .px(px(12.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .child(icon(IconName::Terminal, px(12.5), bt.text_muted))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child("Logs"),
                            )
                            .child(
                                Badge::new(format!("{log_count}"))
                                    .tone(Tone::Neutral)
                                    .size(BadgeSize::Xs),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .child(
                                ActionButton::new(
                                    SharedString::from(format!("surface-logs-copy-{pane_key}")),
                                    if self.copied_logs { "Copied" } else { "Copy" },
                                )
                                .variant(ButtonVariant::Ghost)
                                .icon(if self.copied_logs {
                                    IconName::Check
                                } else {
                                    IconName::Copy
                                })
                                .compact()
                                .disabled(!has_logs)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_logs(cx);
                                })),
                            )
                            .child(
                                ActionButton::new(
                                    SharedString::from(format!("surface-logs-clear-{pane_key}")),
                                    "Clear",
                                )
                                .variant(ButtonVariant::Ghost)
                                .icon(IconName::Trash)
                                .compact()
                                .disabled(!has_logs)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_logs(cx);
                                })),
                            )
                            .child(
                                IconButton::new(
                                    SharedString::from(format!("surface-logs-close-{pane_key}")),
                                    IconName::Close,
                                )
                                .button_size(px(22.0))
                                .icon_size(px(12.0))
                                .tooltip("Hide logs")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.logs_open = false;
                                    cx.notify();
                                })),
                            ),
                    ),
            )
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("surface-logs-vp-{pane_key}")),
                    logs_body,
                    Axis::Vertical,
                )
                .fill()
                .track_scroll(&self.logs_scroll_handle),
            )
            .into_any_element()
    }
}

impl Render for SurfaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus_sub_registered {
            self.focus_sub_registered = true;
            let pane_id = self.pane_id;
            let focus_sub = cx.on_focus_in(&self.focus_handle, window, move |_this, _, cx| {
                cx.emit(SurfaceViewEvent::Focused(pane_id));
            });
            self._subscriptions.push(focus_sub);
        }

        let bt = bezel_theme(cx);
        let pane_id = self.pane_id;
        let pane_key = pane_id.0.as_u64_pair().0;
        let ext_icon = IconName::from_extension_icon(&self.manifest.icon);
        let crashed = self.is_crashed();
        let log_count = self.snapshot.recent_logs.len();

        let header_title = self
            .snapshot
            .frame
            .as_ref()
            .map(|f| f.title.clone())
            .unwrap_or_else(|| self.manifest.name.clone());

        let (lifecycle_label, lifecycle_tone) = if crashed {
            ("Crashed", Tone::Danger)
        } else if self.snapshot.running {
            ("Running", Tone::Success)
        } else {
            ("Stopped", Tone::Neutral)
        };

        let mut left_items: Vec<AnyElement> = vec![
            Badge::new(lifecycle_label)
                .tone(lifecycle_tone)
                .size(BadgeSize::Xs)
                .dot()
                .into_any_element(),
        ];
        if !crashed
            && self.snapshot.running
            && let Some(frame) = &self.snapshot.frame
            && let Some(status) = &frame.status
        {
            left_items.push(
                Badge::new(status.clone())
                    .tone(map_tone(frame.status_tone))
                    .size(BadgeSize::Xs)
                    .into_any_element(),
            );
        }

        let mut right_items: Vec<AnyElement> = Vec::new();
        if let Some(frame) = &self.snapshot.frame {
            for (i, action) in frame.actions.iter().enumerate() {
                let aid = action.action_id.clone();
                let data = action.payload.clone();
                let variant = if action.primary {
                    ButtonVariant::Primary
                } else if action.tone == SurfaceTone::Danger {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Secondary
                };
                right_items.push(
                    ActionButton::new(
                        SharedString::from(format!("surface-hdr-act-{pane_key}-{i}")),
                        action.label.clone(),
                    )
                    .variant(variant)
                    .compact()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dispatch_action(aid.clone(), data.clone(), cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        right_items.push(
            ActionButton::new(
                SharedString::from(format!("surface-logs-toggle-{pane_key}")),
                format!("Logs ({log_count})"),
            )
            .variant(if self.logs_open {
                ButtonVariant::Secondary
            } else {
                ButtonVariant::Ghost
            })
            .icon(IconName::Terminal)
            .compact()
            .on_click(cx.listener(|this, _, _, cx| {
                this.logs_open = !this.logs_open;
                cx.notify();
            }))
            .into_any_element(),
        );
        right_items.push(
            IconButton::new(
                SharedString::from(format!("surface-refresh-{pane_key}")),
                IconName::Refresh,
            )
            .button_size(px(24.0))
            .icon_size(px(13.0))
            .tooltip("Refresh extension")
            .on_click(cx.listener(|this, _, _, cx| {
                this.refresh(cx);
            }))
            .into_any_element(),
        );
        right_items.push(
            ActionButton::new(
                SharedString::from(format!("surface-restart-{pane_key}")),
                "Restart",
            )
            .variant(if crashed {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Secondary
            })
            .icon(IconName::RotateCcw)
            .compact()
            .on_click(cx.listener(|this, _, _, cx| {
                this.restart(cx);
            }))
            .into_any_element(),
        );

        let active_error = self.active_error_message();
        let show_error_banner = active_error
            .as_deref()
            .is_some_and(|err| self.dismissed_error.as_deref() != Some(err));

        let crash_banner: Option<AnyElement> = if show_error_banner
            && let Some(err) = active_error.clone()
        {
            let err_for_dismiss = err.clone();
            Some(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(14.0))
                    .pt(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        Banner::new(err, Tone::Danger)
                            .icon(IconName::Puzzle)
                            .on_dismiss(
                                SharedString::from(format!("surface-err-dismiss-{pane_key}")),
                                cx.listener(move |this, _, _, cx| {
                                    this.dismissed_error = Some(err_for_dismiss.clone());
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                ActionButton::new(
                                    SharedString::from(format!(
                                        "surface-banner-logs-{pane_key}"
                                    )),
                                    if self.logs_open {
                                        "Hide Logs"
                                    } else {
                                        "Show Logs"
                                    },
                                )
                                .variant(ButtonVariant::Secondary)
                                .icon(IconName::Terminal)
                                .compact()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.logs_open = !this.logs_open;
                                    cx.notify();
                                })),
                            )
                            .child(
                                ActionButton::new(
                                    SharedString::from(format!(
                                        "surface-banner-restart-{pane_key}"
                                    )),
                                    "Restart",
                                )
                                .variant(ButtonVariant::Primary)
                                .icon(IconName::RotateCcw)
                                .compact()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.restart(cx);
                                })),
                            ),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let body: AnyElement = if let Some(frame) = self.snapshot.frame.clone() {
            self.render_frame(&frame, pane_key, &bt, cx)
        } else if crashed {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .p(px(24.0))
                .child(
                    EmptyState::new(ext_icon, format!("{} stopped unexpectedly", self.manifest.name))
                        .description(
                            "Inspect the Logs drawer for stderr output or restart the extension process.",
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .child(
                                    ActionButton::new(
                                        SharedString::from(format!(
                                            "surface-empty-logs-{pane_key}"
                                        )),
                                        "Show Logs",
                                    )
                                    .variant(ButtonVariant::Secondary)
                                    .icon(IconName::Terminal)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.logs_open = true;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    ActionButton::new(
                                        SharedString::from(format!(
                                            "surface-retry-{pane_key}"
                                        )),
                                        "Restart Extension",
                                    )
                                    .variant(ButtonVariant::Primary)
                                    .icon(IconName::RotateCcw)
                                    .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                                ),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .p(px(24.0))
                .child(
                    EmptyState::new(ext_icon, format!("Starting {}...", self.manifest.name))
                        .description(
                            "Waiting for the extension to emit a Tern Surface Protocol JSONL frame.",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(StatusDot::new(Tone::Accent))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(bt.text_muted)
                                .child(format!("id: {}", self.manifest.id)),
                        ),
                )
                .into_any_element()
        };

        div()
            .id(SharedString::from(format!("surface-view-{pane_key}")))
            .size_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .font_family(ui_font_sans(&bt))
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.emit(SurfaceViewEvent::Focused(pane_id));
                }),
            )
            .child(
                PaneHeader::new()
                    .icon(ext_icon)
                    .title(header_title)
                    .left_children(left_items)
                    .right_children(right_items),
            )
            .when_some(crash_banner, |el, banner| el.child(banner))
            .child(body)
            .when(self.logs_open, |el| {
                el.child(self.render_logs_drawer(pane_key, &bt, cx))
            })
    }
}
