use crate::components::icon::{IconName, icon};
use crate::theme::{bezel_theme, ui_font_mono, ui_font_sans};
use bezel::theme::{Theme as BezelTheme, frame_shadows};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, };
use crate::theme::px;

fn chat_accent(bt: &BezelTheme) -> Hsla {
    if bt.accent.s > 0.01 {
        bt.accent
    } else {
        bezel::theme::oklch(if bt.appearance.is_dark() { 0.72 } else { 0.52 }, 0.16, 290.0)
    }
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Minimal right-aligned dark translucent user message bubble matching Tern's editorial canvas.
#[derive(IntoElement)]
pub struct UserMessageBubble {
    text: SharedString,
}

impl UserMessageBubble {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into() }
    }
}

impl RenderOnce for UserMessageBubble {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        div().w_full().flex().justify_end().child(
            div()
                .max_w(px(540.0))
                .px(px(14.0))
                .py(px(8.5))
                .rounded(px(BezelTheme::surface_radius() + 2.0))
                .bg(bt.surface_raised)
                .border_1()
                .border_color(bt.border)
                .font_family(ui_font_sans(&bt))
                .text_size(px(13.5))
                .text_color(bt.text)
                .child(self.text),
        )
    }
}

/// Borderless single-line inline tool activity row (e.g. `📄 Read  skill://ste80-humanizer`).
/// Clicking expands an optional detail drawer underneath without cluttering the stream.
#[derive(IntoElement)]
pub struct InlineToolRow {
    id: ElementId,
    leading_icon: IconName,
    verb: SharedString,
    target: SharedString,
    running: bool,
    failed: bool,
    duration_label: Option<SharedString>,
    collapsed: bool,
    details: Vec<AnyElement>,
    on_toggle: Option<ClickHandler>,
}

impl InlineToolRow {
    pub fn new(
        id: impl Into<ElementId>,
        leading_icon: IconName,
        verb: impl Into<SharedString>,
        target: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            leading_icon,
            verb: verb.into(),
            target: target.into(),
            running: false,
            failed: false,
            duration_label: None,
            collapsed: true,
            details: Vec::new(),
            on_toggle: None,
        }
    }

    pub fn running(mut self, running: bool) -> Self {
        self.running = running;
        self
    }

    pub fn failed(mut self, failed: bool) -> Self {
        self.failed = failed;
        self
    }

    pub fn duration(mut self, label: impl Into<SharedString>) -> Self {
        self.duration_label = Some(label.into());
        self
    }

    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }

    pub fn on_toggle(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }
}

impl ParentElement for InlineToolRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.details.extend(elements);
    }
}

impl RenderOnce for InlineToolRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let hover_bg = bt.element_hover;
        let running_color = chat_accent(&bt);
        let mono_font = ui_font_mono(&bt);
        let icon_color = if self.failed {
            bt.danger
        } else if self.running {
            running_color
        } else {
            bt.text_muted
        };

        let mut row = div()
            .id(self.id)
            .w_full()
            .px(px(4.0))
            .py(px(4.0))
            .rounded(px(BezelTheme::control_radius()))
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .overflow_hidden()
                    .child(icon(self.leading_icon, px(13.0), icon_color))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if self.failed { bt.danger } else { bt.text })
                            .whitespace_nowrap()
                            .child(self.verb),
                    )
                    .child(
                        div()
                            .font_family(mono_font.clone())
                            .text_size(px(12.0))
                            .text_color(bt.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(self.target),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .when(self.running, |el| {
                        el.child(
                            div()
                                .w(px(5.5))
                                .h(px(5.5))
                                .rounded_full()
                                .bg(running_color),
                        )
                    })
                    .when_some(self.duration_label, |el, dur| {
                        el.child(
                            div()
                                .font_family(mono_font.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child(dur),
                        )
                    }),
            );

        if let Some(handler) = self.on_toggle {
            row = row.on_click(move |event, window, cx| {
                handler(event, window, cx);
                cx.stop_propagation();
            });
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(row)
            .when(!self.collapsed && !self.details.is_empty(), |el| {
                el.child(
                    div()
                        .pl(px(22.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .children(self.details),
                )
            })
    }
}

/// Borderless streaming reasoning block matching Tern's `* Thinking... 0.7s` aesthetic:
/// violet asterisk + muted italic duration header + bold italic heading + soft italic body
/// with a subtle violet streaming caret while active.
#[derive(IntoElement)]
pub struct ThinkingStream {
    id: ElementId,
    duration_label: Option<SharedString>,
    text: SharedString,
    collapsed: bool,
    streaming: bool,
    on_toggle: Option<ClickHandler>,
}

impl ThinkingStream {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>, collapsed: bool) -> Self {
        Self {
            id: id.into(),
            duration_label: None,
            text: text.into(),
            collapsed,
            streaming: false,
            on_toggle: None,
        }
    }

    pub fn duration(mut self, label: impl Into<SharedString>) -> Self {
        self.duration_label = Some(label.into());
        self
    }

    pub fn streaming(mut self, streaming: bool) -> Self {
        self.streaming = streaming;
        self
    }

    pub fn on_toggle(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for ThinkingStream {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let hover_bg = bt.element_hover;
        let accent = chat_accent(&bt);

        // Split optional bold summary heading (e.g. `**Considering response structure**` or first short line)
        let trimmed = self.text.trim();
        let (heading, body) = split_thinking_heading(trimmed);

        let mut header = div()
            .id(self.id)
            .px(px(4.0))
            .py(px(3.0))
            .rounded(px(BezelTheme::control_radius()))
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .gap(px(7.0))
            .cursor_pointer()
            .child(icon(IconName::Asterisk, px(12.0), accent))
            .child(
                div()
                    .text_size(px(12.5))
                    .italic()
                    .text_color(bt.text_muted)
                    .child(if self.streaming {
                        "Thinking..."
                    } else {
                        "Thought"
                    }),
            )
            .when_some(self.duration_label, |el, dur| {
                el.child(
                    div()
                        .text_size(px(12.0))
                        .italic()
                        .text_color(bt.text_faint)
                        .child(dur),
                )
            });

        if let Some(handler) = self.on_toggle {
            header = header.on_click(move |event, window, cx| {
                handler(event, window, cx);
                cx.stop_propagation();
            });
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .when(!self.collapsed && !trimmed.is_empty(), |el| {
                el.child(
                    div()
                        .pl(px(4.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .when_some(heading, |inner, h| {
                            inner.child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .italic()
                                    .text_color(bt.text)
                                    .child(h),
                            )
                        })
                        .when(!body.is_empty(), |inner| {
                            inner.child(
                                div()
                                    .flex()
                                    .items_end()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_size(px(13.0))
                                            .italic()
                                            .text_color(bt.text_muted)
                                            .child(body),
                                    )
                                    .when(self.streaming, |c| {
                                        c.child(
                                            div()
                                                .w(px(1.5))
                                                .h(px(14.0))
                                                .mb(px(2.0))
                                                .bg(accent)
                                                .flex_shrink_0(),
                                        )
                                    }),
                            )
                        }),
                )
            })
    }
}

fn split_thinking_heading(text: &str) -> (Option<String>, String) {
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return (None, String::new());
    };
    let rest: String = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    let f = first.trim();
    if let Some(inner) = f.strip_prefix("**").and_then(|s| s.strip_suffix("**")) {
        return (Some(inner.trim().to_string()), rest);
    }
    if !rest.is_empty() && f.len() <= 64 && !f.ends_with('.') {
        return (Some(f.to_string()), rest);
    }
    (None, text.to_string())
}

/// Floating Tern-style dark-glass composer capsule with integrated top activity/elapsed bar,
/// subtle progress shimmer along the top edge, input slot, bottom metadata row, and circular
/// white Send / Stop button.
#[derive(IntoElement)]
pub struct ComposerShell {
    action_id: ElementId,
    running: bool,
    elapsed_label: Option<SharedString>,
    activity_label: Option<SharedString>,
    context_pct: Option<u8>,
    context_limit_label: Option<SharedString>,
    cost_label: Option<SharedString>,
    input: AnyElement,
    left_meta: Vec<AnyElement>,
    on_submit_or_stop: Option<ClickHandler>,
}

impl ComposerShell {
    pub fn new(action_id: impl Into<ElementId>, input: impl IntoElement, running: bool) -> Self {
        Self {
            action_id: action_id.into(),
            running,
            elapsed_label: None,
            activity_label: None,
            context_pct: None,
            context_limit_label: None,
            cost_label: None,
            input: input.into_any_element(),
            left_meta: Vec::new(),
            on_submit_or_stop: None,
        }
    }

    pub fn elapsed(mut self, label: impl Into<SharedString>) -> Self {
        self.elapsed_label = Some(label.into());
        self
    }

    pub fn activity(mut self, label: impl Into<SharedString>) -> Self {
        self.activity_label = Some(label.into());
        self
    }

    pub fn context_pct(mut self, pct: u8) -> Self {
        self.context_pct = Some(pct.min(100));
        self
    }

    pub fn context_limit(mut self, label: impl Into<SharedString>) -> Self {
        self.context_limit_label = Some(label.into());
        self
    }

    pub fn cost(mut self, label: impl Into<SharedString>) -> Self {
        self.cost_label = Some(label.into());
        self
    }

    pub fn left_meta(mut self, element: impl IntoElement) -> Self {
        self.left_meta.push(element.into_any_element());
        self
    }

    pub fn on_action(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_submit_or_stop = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for ComposerShell {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let accent = chat_accent(&bt);
        let mono_font = ui_font_mono(&bt);
        let show_status_bar = self.elapsed_label.is_some()
            || self.activity_label.is_some()
            || self.context_pct.is_some()
            || self.context_limit_label.is_some();

        let mut action_btn = div()
            .id(self.action_id)
            .w(px(30.0))
            .h(px(30.0))
            .rounded_full()
            .bg(bt.solid)
            .hover(|s| s.opacity(0.9))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .cursor_pointer()
            .shadow_sm()
            .child(if self.running {
                div()
                    .w(px(10.0))
                    .h(px(10.0))
                    .rounded(px(2.5))
                    .bg(bt.on_solid)
                    .into_any_element()
            } else {
                icon(IconName::ArrowUp, px(15.0), bt.on_solid).into_any_element()
            });

        if let Some(handler) = self.on_submit_or_stop {
            action_btn = action_btn.on_click(move |event, window, cx| {
                handler(event, window, cx);
                cx.stop_propagation();
            });
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .font_family(ui_font_sans(&bt))
            // Flush top activity + context strip directly above the composer border
            .when(show_status_bar, |el| {
                el.child(
                    div()
                        .w_full()
                        .px(px(8.0))
                        .flex()
                        .items_end()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w_0()
                                .overflow_hidden()
                                .when(self.running, |inner| {
                                    inner.child(icon(IconName::Sparkles, px(11.5), accent))
                                })
                                .when_some(self.elapsed_label, |inner, elapsed| {
                                    inner.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .font_family(mono_font.clone())
                                                    .text_size(px(11.0))
                                                    .text_color(bt.text_muted)
                                                    .child(elapsed),
                                            )
                                            .when_some(self.context_pct, |c, pct| {
                                                c.child(
                                                    div()
                                                        .font_family(mono_font.clone())
                                                        .text_size(px(10.0))
                                                        .text_color(bt.text_faint)
                                                        .child(format!("{pct}%")),
                                                )
                                            }),
                                    )
                                })
                                .when_some(self.activity_label, |inner, activity| {
                                    inner
                                        .child(
                                            div()
                                                .w(px(1.0))
                                                .h(px(12.0))
                                                .bg(bt.border)
                                                .flex_shrink_0(),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(bt.text_muted)
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(activity),
                                        )
                                }),
                        )
                        .when_some(self.context_limit_label, |inner, limit| {
                            inner.child(
                                div()
                                    .font_family(mono_font.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .flex_shrink_0()
                                    .child(limit),
                            )
                        }),
                )
            })
            // Main floating composer capsule
            .child(
                div()
                    .relative()
                    .w_full()
                    .rounded(px(BezelTheme::surface_radius() + 2.0))
                    .bg(bt.surface_card)
                    .border_1()
                    .border_color(if self.running {
                        bt.border_strong
                    } else {
                        bt.border
                    })
                    .shadow(frame_shadows())
                    .overflow_hidden()
                    // Subtle top hairline progress shimmer when running
                    .when(self.running, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(16.0))
                                .right(px(120.0))
                                .h(px(1.0))
                                .bg(accent.opacity(0.45)),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .px(px(16.0))
                            .pt(px(13.0))
                            .pb(px(10.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            // Spacious prompt input
                            .child(div().w_full().h(px(28.0)).child(self.input))
                            // Bottom metadata row: pill selector, cwd, git branch | cost + solid action button
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(10.0))
                                            .min_w_0()
                                            .overflow_hidden()
                                            .children(self.left_meta),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(10.0))
                                            .flex_shrink_0()
                                            .when_some(self.cost_label, |inner, cost| {
                                                inner.child(
                                                    div()
                                                        .font_family(mono_font.clone())
                                                        .text_size(px(11.5))
                                                        .text_color(bt.text_faint)
                                                        .child(cost),
                                                )
                                            })
                                            .child(action_btn),
                                    ),
                            ),
                    ),
            )
    }
}
