use super::canvas_view::{chip_button, section_heading};
use super::{
    AutomationsPaneEvent, AutomationsPaneView, AutomationsTab, event_source_color,
    event_source_icon,
};
use crate::theme::{AppThemeState, mix_hsla, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use std::collections::HashMap;
use term_core::{
    CivilDateTime, EventSource, local_tz_offset_secs, parse_incoming_event,
    sample_event_for_source, truncate_one_line,
};

impl AutomationsPaneView {
    pub(super) fn render_triggers_workspace(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let (wh_listening, wh_port, wh_err) = self.runtime.webhook_status();
        let cfg = self.snapshot.webhook.clone();
        let effective_port = wh_port.unwrap_or(cfg.port);
        let tz = local_tz_offset_secs();
        let hover_bg = tokens.hover_bg;

        let mut provider_cards: Vec<AnyElement> = EventSource::ALL
            .iter()
            .copied()
            .map(|src| {
                let src_c = event_source_color(src, &tokens, &kt);
                let (en_cnt, tot_cnt) = self.runtime.count_workflows_for_source(src);
                let endpoint = format!("http://127.0.0.1:{effective_port}{}", src.webhook_path());
                let endpoint_copy = endpoint.clone();
                let cli_cmd = format!(
                    "term-emu trigger --source {} --port {effective_port} --simulate",
                    src.id()
                );
                let cli_copy = cli_cmd.clone();
                let copy_url_key: &'static str = match src {
                    EventSource::GitHub => "wh-url-gh",
                    EventSource::Slack => "wh-url-sl",
                    EventSource::Linear => "wh-url-ln",
                    EventSource::Sentry => "wh-url-sn",
                };
                let copy_cli_key: &'static str = match src {
                    EventSource::GitHub => "wh-cli-gh",
                    EventSource::Slack => "wh-cli-sl",
                    EventSource::Linear => "wh-cli-ln",
                    EventSource::Sentry => "wh-cli-sn",
                };
                let secret_input = match src {
                    EventSource::GitHub => &self.secret_github_input,
                    EventSource::Slack => &self.secret_slack_input,
                    EventSource::Linear => &self.secret_linear_input,
                    EventSource::Sentry => &self.secret_sentry_input,
                };

                div()
                    .id(SharedString::from(format!("prov-card-{}", src.id())))
                    .flex_1()
                    .min_w_0()
                    .p(px(13.0))
                    .rounded(px(10.0))
                    .bg(if tokens.is_dark {
                        mix_hsla(tokens.surface_dialog, tokens.pane_bg, 0.40)
                    } else {
                        Hsla::white().opacity(0.86)
                    })
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        Icon::new(event_source_icon(src))
                                            .size(px(15.0))
                                            .text_color(src_c),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text)
                                            .child(src.label()),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(6.5))
                                    .py(px(2.0))
                                    .rounded(px(4.5))
                                    .bg(src_c.opacity(0.14))
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(src_c)
                                    .child(format!("{en_cnt}/{tot_cnt} active")),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(tokens.term_bg.opacity(0.5))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(tokens.text_muted)
                                    .truncate()
                                    .child(endpoint),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "copy-url-{}",
                                            src.id()
                                        )))
                                        .icon(if self.is_recently_copied(copy_url_key) {
                                            IconName::Check
                                        } else {
                                            IconName::Copy
                                        })
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                endpoint_copy.clone(),
                                            ));
                                            this.mark_copied(copy_url_key, cx);
                                        })),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "copy-cli-{}",
                                            src.id()
                                        )))
                                        .icon(if self.is_recently_copied(copy_cli_key) {
                                            IconName::Check
                                        } else {
                                            IconName::Terminal
                                        })
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                cli_copy.clone(),
                                            ));
                                            this.mark_copied(copy_cli_key, cx);
                                        })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().flex_1().child(Input::new(secret_input).xsmall()))
                            .child(
                                Button::new(SharedString::from(format!("save-sec-{}", src.id())))
                                    .label("Save secret")
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let sec = match src {
                                            EventSource::GitHub => {
                                                this.secret_github_input.read(cx).value().to_string()
                                            }
                                            EventSource::Slack => {
                                                this.secret_slack_input.read(cx).value().to_string()
                                            }
                                            EventSource::Linear => {
                                                this.secret_linear_input.read(cx).value().to_string()
                                            }
                                            EventSource::Sentry => {
                                                this.secret_sentry_input.read(cx).value().to_string()
                                            }
                                        };
                                        this.runtime.mutate_store(|st| {
                                            *st.webhook.secrets.for_source_mut(src) = sec;
                                        });
                                        this.runtime.sync_webhook_server();
                                        this.snapshot = this.runtime.snapshot();
                                        cx.emit(AutomationsPaneEvent::Toast(format!(
                                            "Updated {} webhook secret",
                                            src.label()
                                        )));
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                Button::new(SharedString::from(format!("sim-ev-{}", src.id())))
                                    .label("Simulate event")
                                    .icon(IconName::FlaskConical)
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let ev = sample_event_for_source(src);
                                        let spawned = this.runtime.dispatch_incoming_event(ev, true);
                                        this.snapshot = this.runtime.snapshot();
                                        if let Some(&rid) = spawned.first() {
                                            if let Some(run) =
                                                this.snapshot.runs.iter().find(|r| r.id == rid)
                                            {
                                                let wid = run.workflow_id;
                                                this.open_workflow_on_canvas(
                                                    wid,
                                                    Some(rid),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        } else {
                                            cx.emit(AutomationsPaneEvent::Toast(format!(
                                                "No workflow matched the sample {} event",
                                                src.label()
                                            )));
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("live-ev-{}", src.id())))
                                    .label("Fire live")
                                    .icon(IconName::Send)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let ev = sample_event_for_source(src);
                                        let spawned =
                                            this.runtime.dispatch_incoming_event(ev, false);
                                        this.snapshot = this.runtime.snapshot();
                                        if let Some(&rid) = spawned.first() {
                                            if let Some(run) =
                                                this.snapshot.runs.iter().find(|r| r.id == rid)
                                            {
                                                let wid = run.workflow_id;
                                                this.open_workflow_on_canvas(
                                                    wid,
                                                    Some(rid),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        } else {
                                            cx.emit(AutomationsPaneEvent::Toast(format!(
                                                "No enabled workflow matched {} event",
                                                src.label()
                                            )));
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let sim_src = self.sim_event_source;
        let event_rows: Vec<AnyElement> = self
            .snapshot
            .event_logs
            .iter()
            .take(40)
            .map(|ev| {
                let eid = ev.id;
                let expanded = self.expanded_event_id == Some(eid);
                let src_c = event_source_color(ev.source, &tokens, &kt);
                let dt = CivilDateTime::from_unix_ms(ev.received_at_ms, tz);
                let matched_cnt = ev.matched_workflows.len();

                div()
                    .id(SharedString::from(format!("ev-log-{eid}")))
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(7.5))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.expanded_event_id = if this.expanded_event_id == Some(eid) {
                            None
                        } else {
                            Some(eid)
                        };
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .min_w_0()
                                    .child(
                                        Icon::new(event_source_icon(ev.source))
                                            .size(px(13.0))
                                            .text_color(src_c),
                                    )
                                    .child(
                                        div()
                                            .px(px(5.5))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .bg(src_c.opacity(0.14))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(src_c)
                                            .child(ev.event_type.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text)
                                            .truncate()
                                            .child(truncate_one_line(&ev.title, 78)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_none()
                                    .when(ev.simulated, |d| {
                                        d.child(
                                            div()
                                                .px(px(5.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(kt.info.opacity(0.15))
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(9.5))
                                                .text_color(kt.info)
                                                .child("SIM"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(if matched_cnt > 0 {
                                                kt.success
                                            } else {
                                                tokens.text_faint
                                            })
                                            .child(format!(
                                                "{matched_cnt} matched · {}",
                                                dt.format_short()
                                            )),
                                    ),
                            ),
                    )
                    .when(expanded, |d| {
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(px(6.0))
                                .bg(tokens.term_bg.opacity(0.55))
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.5))
                                .text_color(tokens.text_muted)
                                .child(ev.raw_json.clone()),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        div()
            .id("triggers-workspace-scroll")
            .size_full()
            .overflow_y_scrollbar()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            // 1. Local Loopback Webhook Server Status & Controls
            .child(
                div()
                    .p(px(13.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .bg(if tokens.is_dark {
                        Hsla::white().opacity(0.03)
                    } else {
                        Hsla::black().opacity(0.02)
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(9.0))
                                    .h(px(9.0))
                                    .rounded_full()
                                    .bg(if wh_listening {
                                        kt.success
                                    } else if wh_err.is_some() {
                                        kt.danger
                                    } else {
                                        tokens.text_faint
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text)
                                            .child(if let Some(p) = wh_port {
                                                format!("Local webhook server listening on http://127.0.0.1:{p}")
                                            } else if let Some(err) = &wh_err {
                                                format!("Webhook server error: {err}")
                                            } else {
                                                "Local webhook server stopped".to_string()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(tokens.text_faint)
                                            .child("Forward GitHub, Slack, Linear, or Sentry webhooks via tunnel or `term-emu trigger`."),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(84.0))
                                    .child(Input::new(&self.webhook_port_input).xsmall()),
                            )
                            .child(
                                Button::new("wh-apply-port")
                                    .label("Apply port")
                                    .xsmall()
                                    .outline()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let raw = this.webhook_port_input.read(cx).value().to_string();
                                        if let Ok(port) = raw.trim().parse::<u16>()
                                            && port >= 1024
                                        {
                                            this.runtime.mutate_store(|st| st.webhook.port = port);
                                            this.runtime.sync_webhook_server();
                                            this.snapshot = this.runtime.snapshot();
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Switch::new("wh-enable-sw")
                                    .checked(cfg.enabled)
                                    .small()
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        let v = *checked;
                                        this.runtime.mutate_store(|st| st.webhook.enabled = v);
                                        this.runtime.sync_webhook_server();
                                        this.snapshot = this.runtime.snapshot();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // 2. Symmetric 2×2 Provider Integration Grid (GitHub + Slack, Linear + Sentry)
            .child(section_heading("EVENT INTEGRATIONS (GITHUB · SLACK · LINEAR · SENTRY)", &tokens))
            .child({
                let mut rows = Vec::new();
                while !provider_cards.is_empty() {
                    let first = provider_cards.remove(0);
                    let second = if !provider_cards.is_empty() {
                        Some(provider_cards.remove(0))
                    } else {
                        None
                    };
                    rows.push(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_stretch()
                            .gap(px(10.0))
                            .child(first)
                            .when_some(second, |d, el| d.child(el)),
                    );
                }
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(rows)
            })
            // 3. Custom Event Payload Simulator
            .child(section_heading("CUSTOM EVENT SIMULATOR", &tokens))
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .children(EventSource::ALL.iter().copied().map(|s| {
                                        chip_button(
                                            SharedString::from(format!("csim-src-{}", s.id())),
                                            s.label(),
                                            sim_src == s,
                                            event_source_color(s, &tokens, &kt),
                                            &tokens,
                                            cx.listener(move |this, _, window, cx| {
                                                this.sync_custom_event_sample(s, window, cx);
                                            }),
                                        )
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Button::new("csim-run-sim")
                                            .label("Simulate payload")
                                            .icon(IconName::FlaskConical)
                                            .xsmall()
                                            .outline()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.dispatch_custom_simulator_payload(
                                                    true, window, cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("csim-run-live")
                                            .label("Dispatch live")
                                            .icon(IconName::Play)
                                            .xsmall()
                                            .primary()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.dispatch_custom_simulator_payload(
                                                    false, window, cx,
                                                );
                                            })),
                                    ),
                            ),
                    )
                    .child(Textarea::new(&self.custom_event_json_input)),
            )
            // 4. Incoming Event Log
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_heading(
                        &format!("RECENT DELIVERED EVENTS ({})", self.snapshot.event_logs.len()),
                        &tokens,
                    ))
                    .when(!self.snapshot.event_logs.is_empty(), |d| {
                        d.child(
                            Button::new("ev-log-clear")
                                .label("Clear log")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.runtime.mutate_store(|st| st.event_logs.clear());
                                    this.snapshot = this.runtime.snapshot();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(if event_rows.is_empty() {
                div()
                    .p(px(14.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .text_size(px(12.0))
                    .text_color(tokens.text_faint)
                    .child("No webhook events received yet. Click Simulate event on any provider card above to test matching and canvas execution.")
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .children(event_rows)
                    .into_any_element()
            })
            .into_any_element()
    }

    fn dispatch_custom_simulator_payload(
        &mut self,
        simulate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = self.custom_event_json_input.read(cx).value().to_string();
        let headers = HashMap::new();
        let ev = parse_incoming_event(self.sim_event_source, &headers, &body, simulate);
        let spawned = self.runtime.dispatch_incoming_event(ev, simulate);
        self.snapshot = self.runtime.snapshot();
        if let Some(&rid) = spawned.first()
            && let Some(run) = self.snapshot.runs.iter().find(|r| r.id == rid)
        {
            let wid = run.workflow_id;
            self.active_tab = AutomationsTab::Canvas;
            self.open_workflow_on_canvas(wid, Some(rid), window, cx);
        } else {
            cx.emit(AutomationsPaneEvent::Toast(format!(
                "Delivered {} event — 0 workflows matched its filters",
                self.sim_event_source.label()
            )));
        }
        cx.notify();
    }
}
