use crate::theme::{AppThemeState, ThemeTokens, floating_shadows, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div,
};
use std::path::PathBuf;
use std::time::Duration;
use term_core::{
    AcpAgentSession, AgentConfigOption, AgentInlineDiff, AgentPendingAlert, AgentPermissionPrompt,
    AgentRunStatus, AgentToolCall, AgentToolCategory, AgentToolStatus, AgentTranscriptItem,
    AgentTranscriptState, CustomMcpServer, McpServerEntry, PaneId, default_notify_socket_path,
    discover_mcp_servers,
};

#[derive(Debug, Clone)]
pub enum AgentPaneEvent {
    Focused(PaneId),
    SwitchToCli {
        pane_id: PaneId,
        session_id: Option<String>,
    },
    SessionIdChanged {
        pane_id: PaneId,
        session_id: Option<String>,
    },
    OpenFile {
        path: PathBuf,
    },
    Alert {
        pane_id: PaneId,
        alert: AgentPendingAlert,
    },
    ToggleMcpServer {
        name: String,
        enabled: bool,
    },
    AddCustomMcpServer(CustomMcpServer),
    RemoveCustomMcpServer {
        name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivePicker {
    None,
    Model,
    Thinking,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum NewMcpTransportKind {
    #[default]
    Stdio,
    Http,
    Sse,
}

impl NewMcpTransportKind {
    fn label(self) -> &'static str {
        match self {
            Self::Stdio => "Stdio",
            Self::Http => "HTTP",
            Self::Sse => "SSE",
        }
    }

    fn wire_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}

/// Native TermEmu Agent Frontend pane powered by `omp --mode acp` + MCP.
/// Inspired by original TermEmu's editorial transcript, collapsible tool/MCP cards,
/// and floating glass composer with an instant `ACP | CLI` interface toggle.
pub struct AgentPaneView {
    pub pane_id: PaneId,
    pub cwd: PathBuf,
    session: Option<AcpAgentSession>,
    start_error: Option<String>,
    snapshot: AgentTranscriptState,
    last_revision: u64,
    last_emitted_sid: Option<String>,
    composer: Entity<TextareaState>,
    transcript_scroll: ScrollHandle,
    mcp_drawer_open: bool,
    mcp_add_open: bool,
    mcp_name_input: Entity<InputState>,
    mcp_target_input: Entity<InputState>,
    mcp_new_transport: NewMcpTransportKind,
    active_picker: ActivePicker,
    _poll_task: Task<()>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<AgentPaneEvent> for AgentPaneView {}

impl Focusable for AgentPaneView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).focus_handle(cx)
    }
}

impl AgentPaneView {
    pub fn new(
        pane_id: PaneId,
        cwd: PathBuf,
        resume_session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| {
            let mut st = TextareaState::new(window, cx)
                .placeholder("Ask OMP anything… (Enter to send, Shift+Enter for newline)")
                .soft_wrap(true);
            st.set_auto_grow(2, 7, cx);
            st
        });
        let mcp_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Server name (e.g. github)"));
        let mcp_target_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("npx -y @modelcontextprotocol/server-filesystem .")
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe(&composer, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Focus) {
                cx.emit(AgentPaneEvent::Focused(this.pane_id));
                cx.notify();
            }
        }));

        let (omp_override, custom_mcp, disabled_mcp) = {
            let s = &cx.global::<AppThemeState>().settings;
            (
                s.agent_omp_binary.clone(),
                s.agent_custom_mcp_servers.clone(),
                s.agent_disabled_mcp_servers.clone(),
            )
        };
        let mcp_servers = discover_mcp_servers(Some(&cwd), &custom_mcp, &disabled_mcp);
        let mut env_extra = vec![("TERMEMU_PANE_ID".to_string(), pane_id.0.to_string())];
        if let Some(sock) = default_notify_socket_path() {
            env_extra.push((
                "TERMEMU_NOTIFY_SOCK".to_string(),
                sock.to_string_lossy().into_owned(),
            ));
        }

        let (session, start_error, snapshot) = match AcpAgentSession::start(
            cwd.clone(),
            resume_session_id,
            omp_override.as_deref(),
            mcp_servers.clone(),
            env_extra,
        ) {
            Ok(sess) => {
                let snap = sess.snapshot();
                (Some(sess), None, snap)
            }
            Err(err) => {
                let mut snap = AgentTranscriptState::new(cwd.clone(), mcp_servers);
                snap.status = AgentRunStatus::Error(err.to_string());
                (None, Some(err.to_string()), snap)
            }
        };

        let last_revision = snapshot.revision;
        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(45))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        view.poll_session(cx);
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        });

        Self {
            pane_id,
            cwd,
            session,
            start_error,
            snapshot,
            last_revision,
            last_emitted_sid: None,
            composer,
            transcript_scroll: ScrollHandle::new(),
            mcp_drawer_open: false,
            mcp_add_open: false,
            mcp_name_input,
            mcp_target_input,
            mcp_new_transport: NewMcpTransportKind::Stdio,
            active_picker: ActivePicker::None,
            _poll_task: poll_task,
            _subs: subs,
        }
    }

    pub fn session_id(&self) -> Option<String> {
        self.session
            .as_ref()
            .and_then(AcpAgentSession::session_id)
            .or_else(|| self.snapshot.session_id.clone())
    }

    pub fn sync_mcp_servers_from_settings(&mut self, reconnect: bool, cx: &mut Context<Self>) {
        let (custom_mcp, disabled_mcp) = {
            let s = &cx.global::<AppThemeState>().settings;
            (
                s.agent_custom_mcp_servers.clone(),
                s.agent_disabled_mcp_servers.clone(),
            )
        };
        let servers = discover_mcp_servers(Some(&self.cwd), &custom_mcp, &disabled_mcp);
        self.snapshot.active_mcp_servers = servers.clone();
        if reconnect && let Some(sess) = &self.session {
            sess.reset_with_mcp_servers(servers);
            self.poll_session(cx);
        }
        cx.notify();
    }

    fn poll_session(&mut self, cx: &mut Context<Self>) {
        let Some(sess) = &self.session else {
            return;
        };
        if let Some(alert) = sess.take_pending_alert() {
            cx.emit(AgentPaneEvent::Alert {
                pane_id: self.pane_id,
                alert,
            });
        }
        let rev = sess.revision();
        if rev != self.last_revision {
            self.last_revision = rev;
            let prev_len = self.snapshot.items.len();
            self.snapshot = sess.snapshot();
            if self.snapshot.session_id != self.last_emitted_sid {
                self.last_emitted_sid = self.snapshot.session_id.clone();
                cx.emit(AgentPaneEvent::SessionIdChanged {
                    pane_id: self.pane_id,
                    session_id: self.last_emitted_sid.clone(),
                });
            }
            if self.snapshot.items.len() >= prev_len {
                self.transcript_scroll.scroll_to_bottom();
            }
            cx.notify();
        }
    }

    fn submit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.composer.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.send_prompt_text(&text, cx);
    }

    fn send_prompt_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(sess) = &self.session {
            self.active_picker = ActivePicker::None;
            sess.send_prompt(text);
            self.poll_session(cx);
            self.transcript_scroll.scroll_to_bottom();
            cx.notify();
        }
    }

    fn restart_session(&mut self, cx: &mut Context<Self>) {
        let (omp_override, custom_mcp, disabled_mcp) = {
            let s = &cx.global::<AppThemeState>().settings;
            (
                s.agent_omp_binary.clone(),
                s.agent_custom_mcp_servers.clone(),
                s.agent_disabled_mcp_servers.clone(),
            )
        };
        let servers = discover_mcp_servers(Some(&self.cwd), &custom_mcp, &disabled_mcp);
        if let Some(sess) = &self.session {
            sess.reset_with_mcp_servers(servers);
            self.poll_session(cx);
            cx.notify();
            return;
        }
        let mut env_extra = vec![("TERMEMU_PANE_ID".to_string(), self.pane_id.0.to_string())];
        if let Some(sock) = default_notify_socket_path() {
            env_extra.push((
                "TERMEMU_NOTIFY_SOCK".to_string(),
                sock.to_string_lossy().into_owned(),
            ));
        }
        match AcpAgentSession::start(
            self.cwd.clone(),
            None,
            omp_override.as_deref(),
            servers.clone(),
            env_extra,
        ) {
            Ok(sess) => {
                self.snapshot = sess.snapshot();
                self.last_revision = self.snapshot.revision;
                self.session = Some(sess);
                self.start_error = None;
            }
            Err(err) => {
                self.start_error = Some(err.to_string());
                self.snapshot.status = AgentRunStatus::Error(err.to_string());
            }
        }
        cx.notify();
    }

    fn submit_new_mcp_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.mcp_name_input.read(cx).value().trim().to_string();
        let target = self.mcp_target_input.read(cx).value().trim().to_string();
        if name.is_empty() || target.is_empty() {
            return;
        }
        let entry = match self.mcp_new_transport {
            NewMcpTransportKind::Stdio => {
                let mut parts = target.split_whitespace();
                let Some(cmd) = parts.next() else {
                    return;
                };
                let args: Vec<String> = parts.map(str::to_string).collect();
                CustomMcpServer {
                    name,
                    transport: "stdio".to_string(),
                    command: cmd.to_string(),
                    args,
                    url: String::new(),
                    enabled: true,
                }
            }
            NewMcpTransportKind::Http | NewMcpTransportKind::Sse => CustomMcpServer {
                name,
                transport: self.mcp_new_transport.wire_str().to_string(),
                command: String::new(),
                args: Vec::new(),
                url: target,
                enabled: true,
            },
        };
        self.mcp_name_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        self.mcp_target_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        self.mcp_add_open = false;
        cx.emit(AgentPaneEvent::AddCustomMcpServer(entry));
        cx.notify();
    }

    fn render_top_bar(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let kt = cx.theme().clone();
        let accent = tokens.accent;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let (status_color, status_label) = match &self.snapshot.status {
            AgentRunStatus::Connecting => (kt.warning, "Connecting"),
            AgentRunStatus::Idle => (kt.success, "Ready"),
            AgentRunStatus::Streaming => (accent, "Thinking…"),
            AgentRunStatus::WaitingApproval => (kt.warning, "Approval needed"),
            AgentRunStatus::Error(_) => (kt.danger, "Disconnected"),
        };

        let enabled_mcp = self.snapshot.enabled_mcp_count();
        let total_mcp = self.snapshot.active_mcp_servers.len();
        let mcp_label = if total_mcp == 0 {
            "MCP".to_string()
        } else {
            format!("MCP · {enabled_mcp}")
        };
        let short_sid = self.snapshot.session_id.as_deref().map(|s| {
            let trimmed: String = s.chars().take(8).collect();
            format!("#{trimmed}")
        });
        let ver_badge = self
            .snapshot
            .agent_version
            .as_deref()
            .map(|v| format!("v{v}"));

        div()
            .h(px(38.0))
            .px(px(14.0))
            .flex_none()
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(6.0))
                            .bg(accent.opacity(0.16))
                            .border_1()
                            .border_color(accent.opacity(0.28))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(IconName::Sparkles).size(px(12.0)).text_color(accent)),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text)
                            .child("OMP"),
                    )
                    .when_some(ver_badge, |d, v| {
                        d.child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child(v),
                        )
                    })
                    .child(
                        div()
                            .h(px(20.0))
                            .px(px(7.0))
                            .rounded_full()
                            .bg(status_color.opacity(0.13))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(status_color))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(status_color)
                                    .child(status_label),
                            ),
                    )
                    .when_some(short_sid, |d, sid| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child(sid),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_none()
                    // MCP Servers drawer toggle
                    .child(
                        div()
                            .id(SharedString::from(format!("agent-mcp-btn-{}", self.pane_id.0)))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(6.5))
                            .border_1()
                            .border_color(if self.mcp_drawer_open {
                                accent.opacity(0.55)
                            } else {
                                tokens.border_subtle
                            })
                            .bg(if self.mcp_drawer_open {
                                accent.opacity(0.14)
                            } else {
                                tokens.hover_bg.opacity(0.35)
                            })
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mcp_drawer_open = !this.mcp_drawer_open;
                                this.active_picker = ActivePicker::None;
                                cx.notify();
                            }))
                            .child(
                                Icon::new(IconName::Plug)
                                    .size(px(11.5))
                                    .text_color(if enabled_mcp > 0 || self.mcp_drawer_open {
                                        accent
                                    } else {
                                        tokens.text_muted
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if self.mcp_drawer_open {
                                        accent
                                    } else {
                                        tokens.text_muted
                                    })
                                    .child(mcp_label),
                            ),
                    )
                    // New session button
                    .child(
                        Button::new(SharedString::from(format!(
                            "agent-new-session-{}",
                            self.pane_id.0
                        )))
                        .ghost()
                        .xsmall()
                        .icon(IconName::RotateCcw)
                        .tooltip("New OMP ACP session")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.restart_session(cx);
                        })),
                    )
                    // Signature ACP | CLI interface toggle
                    .child(
                        div()
                            .h(px(24.0))
                            .p(px(2.0))
                            .rounded(px(7.0))
                            .bg(tokens.hover_bg.opacity(0.55))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .h(px(18.0))
                                    .px(px(7.0))
                                    .rounded(px(5.0))
                                    .bg(active_bg)
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(accent)
                                    .child("ACP"),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "agent-switch-cli-{}",
                                        self.pane_id.0
                                    )))
                                    .h(px(18.0))
                                    .px(px(7.0))
                                    .rounded(px(5.0))
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text_muted)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.emit(AgentPaneEvent::SwitchToCli {
                                            pane_id: this.pane_id,
                                            session_id: this.session_id(),
                                        });
                                    }))
                                    .child(
                                        Icon::new(IconName::Terminal)
                                            .size(px(10.0))
                                            .text_color(tokens.text_faint),
                                    )
                                    .child("CLI"),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_empty_hero(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let accent = tokens.accent;
        let hover_bg = tokens.hover_bg;
        let dir_name = self
            .cwd
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();
        let enabled_servers: Vec<&McpServerEntry> = self
            .snapshot
            .active_mcp_servers
            .iter()
            .filter(|s| s.enabled)
            .collect();

        let starters = [
            ("Explain this workspace", "Give me a concise architectural overview of this repository."),
            ("Review git status & diff", "Check git status and summarize any uncommitted changes."),
            ("Inspect connected MCP tools", "List the tools and MCP servers available in this session."),
        ];

        div()
            .w_full()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .py(px(28.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(540.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        div()
                            .w(px(42.0))
                            .h(px(42.0))
                            .rounded(px(12.0))
                            .bg(accent.opacity(0.14))
                            .border_1()
                            .border_color(accent.opacity(0.30))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(IconName::Sparkles).size(px(20.0)).text_color(accent)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(17.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("OMP Agent"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(tokens.text_muted)
                                    .child(format!(
                                        "Native ACP + MCP frontend in {dir_name} · toggle CLI anytime"
                                    )),
                            ),
                    )
                    .when_some(self.start_error.clone(), |d, err| {
                        let kt = cx.theme().clone();
                        d.child(
                            div()
                                .w_full()
                                .p(px(12.0))
                                .rounded(px(10.0))
                                .bg(kt.danger.opacity(0.10))
                                .border_1()
                                .border_color(kt.danger.opacity(0.35))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(11.5))
                                        .text_color(kt.danger)
                                        .child(err),
                                )
                                .child(
                                    Button::new("agent-retry-start")
                                        .outline()
                                        .xsmall()
                                        .label("Retry")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.restart_session(cx);
                                        })),
                                ),
                        )
                    })
                    .when(!enabled_servers.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_center()
                                .gap(px(6.0))
                                .children(enabled_servers.iter().map(|srv| {
                                    div()
                                        .h(px(22.0))
                                        .px(px(8.0))
                                        .rounded_full()
                                        .bg(accent.opacity(0.11))
                                        .border_1()
                                        .border_color(accent.opacity(0.24))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            Icon::new(IconName::Plug)
                                                .size(px(10.0))
                                                .text_color(accent),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text)
                                                .child(srv.name.clone()),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .pt(px(6.0))
                            .flex()
                            .flex_wrap()
                            .justify_center()
                            .gap(px(8.0))
                            .children(starters.into_iter().enumerate().map(|(idx, (label, prompt))| {
                                div()
                                    .id(SharedString::from(format!(
                                        "agent-starter-{}-{idx}",
                                        self.pane_id.0
                                    )))
                                    .px(px(11.0))
                                    .py(px(7.0))
                                    .rounded(px(9.0))
                                    .bg(tokens.hover_bg.opacity(0.45))
                                    .border_1()
                                    .border_color(tokens.border_subtle)
                                    .hover(move |s| s.bg(hover_bg))
                                    .text_size(px(11.5))
                                    .text_color(tokens.text_muted)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.send_prompt_text(prompt, cx);
                                    }))
                                    .child(label)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_transcript(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let items: Vec<AnyElement> = self
            .snapshot
            .items
            .iter()
            .map(|item| self.render_transcript_item(item, tokens, cx))
            .collect();

        let streaming = matches!(self.snapshot.status, AgentRunStatus::Streaming);

        div()
            .id(SharedString::from(format!(
                "agent-transcript-scroll-{}",
                self.pane_id.0
            )))
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.transcript_scroll)
            .vertical_scrollbar(&self.transcript_scroll)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(20.0))
                    .py(px(18.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(740.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .children(items)
                            .when(streaming, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(7.0))
                                        .py(px(4.0))
                                        .child(
                                            div()
                                                .w(px(7.0))
                                                .h(px(7.0))
                                                .rounded_full()
                                                .bg(tokens.accent),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(tokens.text_muted)
                                                .child("OMP is working…"),
                                        ),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_transcript_item(
        &self,
        item: &AgentTranscriptItem,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kt = cx.theme().clone();
        let hover_bg = tokens.hover_bg;
        match item {
            AgentTranscriptItem::User { text, .. } => div()
                .w_full()
                .flex()
                .justify_end()
                .child(
                    div()
                        .max_w(px(620.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(12.0))
                        .bg(tokens.accent.opacity(0.14))
                        .border_1()
                        .border_color(tokens.accent.opacity(0.28))
                        .text_size(px(13.0))
                        .line_height(px(19.0))
                        .text_color(tokens.text)
                        .child(text.clone()),
                )
                .into_any_element(),

            AgentTranscriptItem::Thinking {
                id,
                text,
                collapsed,
            } => {
                let item_id = id.clone();
                let preview: String = text
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or("Reasoning…")
                    .chars()
                    .take(86)
                    .collect();
                div()
                    .w_full()
                    .rounded(px(9.0))
                    .bg(tokens.hover_bg.opacity(0.28))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .overflow_hidden()
                    .child(
                        div()
                            .id(SharedString::from(format!("think-hdr-{id}")))
                            .h(px(28.0))
                            .px(px(10.0))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(sess) = &this.session {
                                    sess.toggle_item_expanded(&item_id);
                                    this.poll_session(cx);
                                }
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        Icon::new(IconName::Brain)
                                            .size(px(12.0))
                                            .text_color(tokens.text_faint),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text_muted)
                                            .child("Thought"),
                                    )
                                    .when(*collapsed, |d| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(11.0))
                                                .text_color(tokens.text_faint)
                                                .truncate()
                                                .child(preview),
                                        )
                                    }),
                            )
                            .child(
                                Icon::new(if *collapsed {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                })
                                .size(px(12.0))
                                .text_color(tokens.text_faint),
                            ),
                    )
                    .when(!*collapsed, |d| {
                        d.child(
                            div()
                                .px(px(12.0))
                                .py(px(9.0))
                                .border_t_1()
                                .border_color(tokens.border_subtle)
                                .text_size(px(11.5))
                                .line_height(px(17.0))
                                .text_color(tokens.text_muted)
                                .child(text.trim().to_string()),
                        )
                    })
                    .into_any_element()
            }

            AgentTranscriptItem::Assistant { id, text } => div()
                .w_full()
                .px(px(4.0))
                .py(px(2.0))
                .text_size(px(13.0))
                .line_height(px(20.0))
                .text_color(tokens.text)
                .child(
                    TextView::markdown(
                        SharedString::from(format!("agent-md-{id}")),
                        text.clone(),
                    )
                    .selectable(true),
                )
                .into_any_element(),

            AgentTranscriptItem::Tool(tc) => self.render_tool_card(tc, tokens, cx),

            AgentTranscriptItem::Permission(perm) => self.render_permission_card(perm, tokens, cx),

            AgentTranscriptItem::Notice { text, is_error, .. } => {
                let col = if *is_error { kt.danger } else { tokens.text_muted };
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(9.0))
                    .bg(col.opacity(0.10))
                    .border_1()
                    .border_color(col.opacity(0.28))
                    .text_size(px(11.5))
                    .text_color(col)
                    .child(text.clone())
                    .into_any_element()
            }
        }
    }

    fn render_tool_card(
        &self,
        tc: &AgentToolCall,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kt = cx.theme().clone();
        let hover_bg = tokens.hover_bg;
        let call_id = tc.call_id.clone();

        let (icon, icon_color) = match tc.category {
            AgentToolCategory::Mcp => (IconName::Plug, tokens.accent),
            AgentToolCategory::Edit => (IconName::FileCode, tokens.ansi_palette[3]),
            AgentToolCategory::Read => (IconName::FileText, tokens.ansi_palette[4]),
            AgentToolCategory::Shell => (IconName::Terminal, tokens.ansi_palette[2]),
            AgentToolCategory::Search => (IconName::Search, tokens.ansi_palette[6]),
            AgentToolCategory::Subagent => (IconName::Layers, tokens.ansi_palette[5]),
            AgentToolCategory::Other => (IconName::Wrench, tokens.text_muted),
        };

        let status_color = match tc.status {
            AgentToolStatus::Running => tokens.accent,
            AgentToolStatus::Completed => kt.success,
            AgentToolStatus::Failed => kt.danger,
        };
        let status_icon = match tc.status {
            AgentToolStatus::Running => IconName::Circle,
            AgentToolStatus::Completed => IconName::CircleCheck,
            AgentToolStatus::Failed => IconName::CircleX,
        };

        let open_file_path = tc.file_path.as_ref().map(|raw| {
            let p = PathBuf::from(raw);
            if p.is_absolute() {
                p
            } else {
                self.cwd.join(p)
            }
        });

        div()
            .w_full()
            .rounded(px(9.0))
            .bg(if tc.category == AgentToolCategory::Mcp {
                tokens.accent.opacity(0.06)
            } else {
                tokens.hover_bg.opacity(0.30)
            })
            .border_1()
            .border_color(if tc.category == AgentToolCategory::Mcp {
                tokens.accent.opacity(0.24)
            } else {
                tokens.border_subtle
            })
            .overflow_hidden()
            .child(
                div()
                    .id(SharedString::from(format!("tool-row-{}", tc.call_id)))
                    .h(px(30.0))
                    .px(px(10.0))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sess) = &this.session {
                            sess.toggle_item_expanded(&call_id);
                            this.poll_session(cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(Icon::new(icon).size(px(12.5)).text_color(icon_color))
                            .when_some(tc.mcp_server.clone(), |d, srv| {
                                d.child(
                                    div()
                                        .px(px(5.5))
                                        .h(px(16.0))
                                        .rounded(px(4.0))
                                        .bg(tokens.accent.opacity(0.16))
                                        .flex()
                                        .items_center()
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.accent)
                                        .child(format!("MCP · {srv}")),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(tokens.text)
                                    .truncate()
                                    .child(tc.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .when_some(open_file_path, |d, p| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "tool-open-file-{}",
                                            tc.call_id
                                        )))
                                        .px(px(5.5))
                                        .h(px(18.0))
                                        .rounded(px(4.5))
                                        .bg(tokens.hover_bg.opacity(0.65))
                                        .hover(move |s| s.bg(hover_bg))
                                        .flex()
                                        .items_center()
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_muted)
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(AgentPaneEvent::OpenFile { path: p.clone() });
                                        }))
                                        .child("Open"),
                                )
                            })
                            .when_some(tc.duration_ms, |d, ms| {
                                d.child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .child(format!("{ms}ms")),
                                )
                            })
                            .child(Icon::new(status_icon).size(px(12.0)).text_color(status_color))
                            .child(
                                Icon::new(if tc.expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(11.5))
                                .text_color(tokens.text_faint),
                            ),
                    ),
            )
            .when(tc.expanded, |d| {
                d.child(
                    div()
                        .px(px(12.0))
                        .py(px(9.0))
                        .border_t_1()
                        .border_color(tokens.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .when_some(tc.diff.as_ref(), |el, diff| {
                            el.child(render_inline_diff_card(diff, tokens, &kt))
                        })
                        .when(!tc.input_json.trim().is_empty(), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text_faint)
                                            .child("INPUT"),
                                    )
                                    .child(
                                        div()
                                            .p(px(8.0))
                                            .rounded(px(6.0))
                                            .bg(Hsla::black().opacity(0.18))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_muted)
                                            .child(truncate_preview(&tc.input_json, 900)),
                                    ),
                            )
                        })
                        .when(!tc.output_text.trim().is_empty(), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text_faint)
                                            .child("OUTPUT"),
                                    )
                                    .child(
                                        div()
                                            .p(px(8.0))
                                            .rounded(px(6.0))
                                            .bg(Hsla::black().opacity(0.18))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_muted)
                                            .child(truncate_preview(&tc.output_text, 1200)),
                                    ),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn render_permission_card(
        &self,
        perm: &AgentPermissionPrompt,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kt = cx.theme().clone();
        let perm_id = perm.id.clone();

        div()
            .w_full()
            .p(px(12.0))
            .rounded(px(10.0))
            .bg(kt.warning.opacity(0.09))
            .border_1()
            .border_color(kt.warning.opacity(0.32))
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
                            .gap(px(7.0))
                            .child(
                                Icon::new(IconName::ShieldAlert)
                                    .size(px(14.0))
                                    .text_color(kt.warning),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(perm.summary.clone()),
                            ),
                    )
                    .when_some(perm.resolved.clone(), |d, res| {
                        d.child(
                            div()
                                .px(px(7.0))
                                .h(px(18.0))
                                .rounded_full()
                                .bg(tokens.hover_bg)
                                .flex()
                                .items_center()
                                .text_size(px(10.0))
                                .text_color(tokens.text_muted)
                                .child(res),
                        )
                    }),
            )
            .when_some(perm.detail.clone(), |d, detail| {
                d.child(
                    div()
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(Hsla::black().opacity(0.18))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .text_color(tokens.text_muted)
                        .child(truncate_preview(&detail, 600)),
                )
            })
            .when(perm.resolved.is_none(), |d| {
                let mut btns: Vec<AnyElement> = Vec::new();
                if perm.options.is_empty() {
                    let pid_allow = perm_id.clone();
                    let pid_deny = perm_id.clone();
                    btns.push(
                        Button::new(SharedString::from(format!("perm-allow-{}", perm.id)))
                            .primary()
                            .xsmall()
                            .label("Allow")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(sess) = &this.session {
                                    sess.respond_permission(&pid_allow, Some("allow"), "Allowed");
                                    this.poll_session(cx);
                                }
                            }))
                            .into_any_element(),
                    );
                    btns.push(
                        Button::new(SharedString::from(format!("perm-deny-{}", perm.id)))
                            .outline()
                            .xsmall()
                            .label("Deny")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(sess) = &this.session {
                                    sess.respond_permission(&pid_deny, None, "Denied");
                                    this.poll_session(cx);
                                }
                            }))
                            .into_any_element(),
                    );
                } else {
                    for opt in &perm.options {
                        let pid = perm_id.clone();
                        let oid = opt.option_id.clone();
                        let name = opt.name.clone();
                        let is_allow = opt.kind.contains("allow");
                        let btn = Button::new(SharedString::from(format!(
                            "perm-opt-{}-{}",
                            perm.id, opt.option_id
                        )))
                        .xsmall()
                        .label(opt.name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(sess) = &this.session {
                                sess.respond_permission(&pid, Some(&oid), &name);
                                this.poll_session(cx);
                            }
                        }));
                        let btn = if is_allow { btn.primary() } else { btn.outline() };
                        btns.push(btn.into_any_element());
                    }
                }
                d.child(div().flex().items_center().gap(px(6.0)).children(btns))
            })
            .into_any_element()
    }

    fn render_plan_strip(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.snapshot.plan.is_empty() {
            return None;
        }
        let kt = cx.theme().clone();
        let done = self
            .snapshot
            .plan
            .iter()
            .filter(|e| e.status.eq_ignore_ascii_case("completed"))
            .count();
        let total = self.snapshot.plan.len();
        Some(
            div()
                .w_full()
                .flex()
                .justify_center()
                .px(px(16.0))
                .pb(px(6.0))
                .child(
                    div()
                        .w_full()
                        .max_w(px(740.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(10.0))
                        .bg(tokens.hover_bg.opacity(0.35))
                        .border_1()
                        .border_color(tokens.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text_muted)
                                .child(format!("Plan · {done}/{total}")),
                        )
                        .children(self.snapshot.plan.iter().map(|entry| {
                            let is_done = entry.status.eq_ignore_ascii_case("completed");
                            let is_active = entry.status.eq_ignore_ascii_case("in_progress");
                            let dot_col = if is_done {
                                kt.success
                            } else if is_active {
                                tokens.accent
                            } else {
                                tokens.text_faint
                            };
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_col))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(if is_done {
                                            tokens.text_faint
                                        } else {
                                            tokens.text
                                        })
                                        .child(entry.content.clone()),
                                )
                        })),
                )
                .into_any_element(),
        )
    }

    fn render_composer(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let accent = tokens.accent;
        let hover_bg = tokens.hover_bg;
        let is_busy = self.snapshot.status.is_busy();
        let mode_opt = self.snapshot.config_option("mode");
        let model_opt = self.snapshot.config_option("model");
        let thinking_opt = self
            .snapshot
            .config_option("thinking")
            .or_else(|| self.snapshot.config_option("thought_level"));

        let picker_popover: Option<AnyElement> = match self.active_picker {
            ActivePicker::Model => {
                model_opt.map(|opt| self.render_config_picker(opt, tokens, cx))
            }
            ActivePicker::Thinking => {
                thinking_opt.map(|opt| self.render_config_picker(opt, tokens, cx))
            }
            ActivePicker::None => None,
        };

        div()
            .w_full()
            .flex_none()
            .px(px(16.0))
            .pb(px(14.0))
            .pt(px(6.0))
            .flex()
            .flex_col()
            .items_center()
            .when_some(picker_popover, |d, pop| {
                d.child(
                    div()
                        .w_full()
                        .max_w(px(740.0))
                        .pb(px(6.0))
                        .child(pop),
                )
            })
            .child(
                div()
                    .w_full()
                    .max_w(px(740.0))
                    .rounded(px(14.0))
                    .bg(tokens.pane_bg.opacity(0.92))
                    .border_1()
                    .border_color(tokens.border_strong.opacity(0.85))
                    .px(px(12.0))
                    .pt(px(8.0))
                    .pb(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        let ks = &ev.keystroke;
                        if ks.key == "enter"
                            && !ks.modifiers.shift
                            && !ks.modifiers.alt
                            && !ks.modifiers.control
                            && !ks.modifiers.platform
                        {
                            this.submit_composer(window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        } else if ks.key == "escape" && this.snapshot.status.is_busy() {
                            if let Some(sess) = &this.session {
                                sess.cancel_turn();
                                this.poll_session(cx);
                            }
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        Textarea::new(&self.composer)
                            .appearance(false)
                            .bordered(false)
                            .text_size(px(13.0)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .pt(px(2.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(5.0))
                                    // Mode cycle pill (Default / Plan)
                                    .when_some(mode_opt, |d, opt| {
                                        let cur_val = opt.current_value.clone();
                                        let next_val = opt
                                            .options
                                            .iter()
                                            .position(|o| o.value == cur_val)
                                            .map(|idx| {
                                                opt.options[(idx + 1) % opt.options.len().max(1)]
                                                    .value
                                                    .clone()
                                            })
                                            .unwrap_or_else(|| "default".to_string());
                                        let is_plan = cur_val.eq_ignore_ascii_case("plan");
                                        let opt_id = opt.id.clone();
                                        d.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "agent-mode-pill-{}",
                                                    self.pane_id.0
                                                )))
                                                .h(px(22.0))
                                                .px(px(8.0))
                                                .rounded(px(6.0))
                                                .bg(if is_plan {
                                                    accent.opacity(0.16)
                                                } else {
                                                    tokens.hover_bg.opacity(0.55)
                                                })
                                                .hover(move |s| s.bg(hover_bg))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if is_plan {
                                                    accent
                                                } else {
                                                    tokens.text_muted
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(sess) = &this.session {
                                                        sess.set_config_option(&opt_id, &next_val);
                                                        this.poll_session(cx);
                                                    }
                                                }))
                                                .child(opt.current_label().to_string()),
                                        )
                                    })
                                    // Model picker pill
                                    .when_some(model_opt, |d, opt| {
                                        let open = self.active_picker == ActivePicker::Model;
                                        d.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "agent-model-pill-{}",
                                                    self.pane_id.0
                                                )))
                                                .h(px(22.0))
                                                .px(px(8.0))
                                                .rounded(px(6.0))
                                                .bg(if open {
                                                    accent.opacity(0.16)
                                                } else {
                                                    tokens.hover_bg.opacity(0.55)
                                                })
                                                .hover(move |s| s.bg(hover_bg))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if open {
                                                    accent
                                                } else {
                                                    tokens.text_muted
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.active_picker =
                                                        if this.active_picker == ActivePicker::Model
                                                        {
                                                            ActivePicker::None
                                                        } else {
                                                            ActivePicker::Model
                                                        };
                                                    cx.notify();
                                                }))
                                                .child(opt.current_label().to_string())
                                                .child(
                                                    Icon::new(IconName::ChevronDown)
                                                        .size(px(10.0))
                                                        .text_color(tokens.text_faint),
                                                ),
                                        )
                                    })
                                    // Thinking level picker pill
                                    .when_some(thinking_opt, |d, opt| {
                                        let open = self.active_picker == ActivePicker::Thinking;
                                        d.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "agent-think-pill-{}",
                                                    self.pane_id.0
                                                )))
                                                .h(px(22.0))
                                                .px(px(8.0))
                                                .rounded(px(6.0))
                                                .bg(if open {
                                                    accent.opacity(0.16)
                                                } else {
                                                    tokens.hover_bg.opacity(0.55)
                                                })
                                                .hover(move |s| s.bg(hover_bg))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .text_size(px(10.5))
                                                .text_color(if open {
                                                    accent
                                                } else {
                                                    tokens.text_muted
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.active_picker = if this.active_picker
                                                        == ActivePicker::Thinking
                                                    {
                                                        ActivePicker::None
                                                    } else {
                                                        ActivePicker::Thinking
                                                    };
                                                    cx.notify();
                                                }))
                                                .child(
                                                    Icon::new(IconName::Brain)
                                                        .size(px(10.5))
                                                        .text_color(tokens.text_faint),
                                                )
                                                .child(opt.current_label().to_string()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(if is_busy {
                                        Button::new(SharedString::from(format!(
                                            "agent-stop-{}",
                                            self.pane_id.0
                                        )))
                                        .danger()
                                        .xsmall()
                                        .icon(IconName::Square)
                                        .label("Stop")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(sess) = &this.session {
                                                sess.cancel_turn();
                                                this.poll_session(cx);
                                            }
                                        }))
                                        .into_any_element()
                                    } else {
                                        Button::new(SharedString::from(format!(
                                            "agent-send-{}",
                                            self.pane_id.0
                                        )))
                                        .primary()
                                        .xsmall()
                                        .icon(IconName::ArrowUp)
                                        .label("Send")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_composer(window, cx);
                                        }))
                                        .into_any_element()
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_config_picker(
        &self,
        opt: &AgentConfigOption,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = tokens.hover_bg;
        let accent = tokens.accent;
        let popover_bg = cx.theme().popover;
        let opt_id = opt.id.clone();

        div()
            .w_full()
            .p(px(8.0))
            .rounded(px(11.0))
            .bg(popover_bg)
            .border_1()
            .border_color(tokens.border_strong)
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .px(px(6.0))
                    .pb(px(4.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.text_faint)
                    .child(format!("Select {}", opt.name)),
            )
            .children(opt.options.iter().map(|choice| {
                let selected = choice.value == opt.current_value;
                let cfg_id = opt_id.clone();
                let val = choice.value.clone();
                div()
                    .id(SharedString::from(format!(
                        "agent-cfg-{}-{}",
                        opt.id, choice.value
                    )))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(if selected {
                        accent.opacity(0.14)
                    } else {
                        Hsla::transparent_black()
                    })
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sess) = &this.session {
                            sess.set_config_option(&cfg_id, &val);
                            this.poll_session(cx);
                        }
                        this.active_picker = ActivePicker::None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if selected { accent } else { tokens.text })
                                    .child(choice.name.clone()),
                            )
                            .when_some(choice.description.clone(), |d, desc| {
                                d.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .truncate()
                                        .child(desc),
                                )
                            }),
                    )
                    .when(selected, |d| {
                        d.child(Icon::new(IconName::Check).size(px(12.0)).text_color(accent))
                    })
            }))
            .into_any_element()
    }

    fn render_mcp_drawer(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let accent = tokens.accent;
        let hover_bg = tokens.hover_bg;
        let popover_bg = cx.theme().popover;

        div()
            .w(px(286.0))
            .max_w_full()
            .h_full()
            .rounded(px(12.0))
            .border_1()
            .border_color(tokens.border_strong.opacity(0.85))
            .bg(popover_bg)
            .shadow(floating_shadows())
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(Icon::new(IconName::Server).size(px(13.0)).text_color(accent))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("MCP Servers"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Button::new(SharedString::from(format!(
                                    "mcp-add-toggle-{}",
                                    self.pane_id.0
                                )))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Plus)
                                .tooltip("Add custom MCP server")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mcp_add_open = !this.mcp_add_open;
                                    cx.notify();
                                })),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "mcp-reconnect-{}",
                                    self.pane_id.0
                                )))
                                .outline()
                                .xsmall()
                                .label("Apply")
                                .tooltip("Start fresh ACP session with selected MCP servers")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sync_mcp_servers_from_settings(true, cx);
                                })),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(tokens.text_faint)
                    .child("Discovered from .mcp.json, ~/.omp, Claude & Antigravity configs. Attached via ACP session/new."),
            )
            .when(self.mcp_add_open, |d| {
                d.child(
                    div()
                        .p(px(10.0))
                        .rounded(px(9.0))
                        .bg(tokens.hover_bg.opacity(0.40))
                        .border_1()
                        .border_color(tokens.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .child(Input::new(&self.mcp_name_input).small())
                        .child(
                            div().flex().items_center().gap(px(4.0)).children(
                                [
                                    NewMcpTransportKind::Stdio,
                                    NewMcpTransportKind::Http,
                                    NewMcpTransportKind::Sse,
                                ]
                                .into_iter()
                                .map(|kind| {
                                    let active = self.mcp_new_transport == kind;
                                    div()
                                        .id(SharedString::from(format!(
                                            "mcp-tr-{}-{}",
                                            self.pane_id.0,
                                            kind.wire_str()
                                        )))
                                        .px(px(7.0))
                                        .h(px(20.0))
                                        .rounded(px(5.0))
                                        .bg(if active {
                                            accent.opacity(0.18)
                                        } else {
                                            tokens.pane_bg.opacity(0.55)
                                        })
                                        .hover(move |s| s.bg(hover_bg))
                                        .flex()
                                        .items_center()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if active {
                                            accent
                                        } else {
                                            tokens.text_muted
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.mcp_new_transport = kind;
                                            let ph = match kind {
                                                NewMcpTransportKind::Stdio => {
                                                    "npx -y @modelcontextprotocol/server-filesystem ."
                                                }
                                                NewMcpTransportKind::Http => {
                                                    "https://mcp.example.com/mcp"
                                                }
                                                NewMcpTransportKind::Sse => {
                                                    "http://localhost:8787/sse"
                                                }
                                            };
                                            this.mcp_target_input.update(cx, |st, cx| {
                                                st.set_placeholder(ph, window, cx);
                                            });
                                            cx.notify();
                                        }))
                                        .child(kind.label())
                                }),
                            ),
                        )
                        .child(Input::new(&self.mcp_target_input).small())
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(6.0))
                                .child(
                                    Button::new("mcp-add-cancel")
                                        .ghost()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.mcp_add_open = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("mcp-add-save")
                                        .primary()
                                        .xsmall()
                                        .label("Add & Connect")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_new_mcp_server(window, cx);
                                        })),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .when(self.snapshot.active_mcp_servers.is_empty(), |d| {
                        d.child(
                            div()
                                .p(px(12.0))
                                .rounded(px(9.0))
                                .bg(tokens.hover_bg.opacity(0.24))
                                .border_1()
                                .border_color(tokens.border_subtle)
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child("No MCP servers discovered yet. Click + above to attach a Stdio, HTTP, or SSE MCP server."),
                        )
                    })
                    .children(self.snapshot.active_mcp_servers.iter().map(|srv| {
                        let srv_name = srv.name.clone();
                        let srv_name_del = srv.name.clone();
                        let is_custom = srv.scope == term_core::McpConfigScope::Custom;
                        div()
                            .w_full()
                            .p(px(9.0))
                            .rounded(px(9.0))
                            .bg(tokens.hover_bg.opacity(0.32))
                            .border_1()
                            .border_color(if srv.enabled {
                                accent.opacity(0.25)
                            } else {
                                tokens.border_subtle
                            })
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.text)
                                                    .truncate()
                                                    .child(srv.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .px(px(4.5))
                                                    .h(px(15.0))
                                                    .rounded(px(3.5))
                                                    .bg(tokens.pane_bg.opacity(0.75))
                                                    .flex()
                                                    .items_center()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(9.0))
                                                    .text_color(tokens.text_faint)
                                                    .child(srv.transport.kind_label()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .when(is_custom, |el| {
                                                el.child(
                                                    Button::new(SharedString::from(format!(
                                                        "mcp-del-{}-{}",
                                                        self.pane_id.0, srv.name
                                                    )))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::X)
                                                    .on_click(cx.listener(move |_, _, _, cx| {
                                                        cx.emit(
                                                            AgentPaneEvent::RemoveCustomMcpServer {
                                                                name: srv_name_del.clone(),
                                                            },
                                                        );
                                                    })),
                                                )
                                            })
                                            .child(
                                                Switch::new(SharedString::from(format!(
                                                    "mcp-sw-{}-{}",
                                                    self.pane_id.0, srv.name
                                                )))
                                                .checked(srv.enabled)
                                                .on_change(cx.listener(
                                                    move |_, checked: &bool, _, cx| {
                                                        cx.emit(AgentPaneEvent::ToggleMcpServer {
                                                            name: srv_name.clone(),
                                                            enabled: *checked,
                                                        });
                                                    },
                                                )),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .truncate()
                                    .child(srv.transport.summary()),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(tokens.text_faint.opacity(0.75))
                                    .child(format!("{} · {}", srv.scope.label(), srv.source)),
                            )
                    })),
            )
            .into_any_element()
    }
}

impl Render for AgentPaneView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let top_bar = self.render_top_bar(&tokens, cx);
        let main_body = if self.snapshot.items.is_empty() {
            self.render_empty_hero(&tokens, cx)
        } else {
            self.render_transcript(&tokens, cx)
        };
        let plan_strip = self.render_plan_strip(&tokens, cx);
        let composer = self.render_composer(&tokens, cx);
        let mcp_drawer = self
            .mcp_drawer_open
            .then(|| self.render_mcp_drawer(&tokens, cx));

        div()
            .id(SharedString::from(format!("agent-pane-{}", self.pane_id.0)))
            .size_full()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.emit(AgentPaneEvent::Focused(this.pane_id));
                }),
            )
            .child(top_bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(main_body)
                            .when_some(plan_strip, |d, p| d.child(p))
                            .child(composer),
                    )
                    .when_some(mcp_drawer, |d, drawer| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(8.0))
                                .right(px(8.0))
                                .bottom(px(8.0))
                                .child(drawer),
                        )
                    }),
            )
    }
}

fn render_inline_diff_card(
    diff: &AgentInlineDiff,
    tokens: &ThemeTokens,
    kt: &gpui_kit::component::Theme,
) -> AnyElement {
    let mut rows: Vec<AnyElement> = Vec::new();
    for line in diff.old_text.lines().take(24) {
        rows.push(
            div()
                .w_full()
                .px(px(8.0))
                .py(px(1.5))
                .bg(kt.danger.opacity(0.13))
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(kt.danger)
                .child(format!("- {line}"))
                .into_any_element(),
        );
    }
    for line in diff.new_text.lines().take(24) {
        rows.push(
            div()
                .w_full()
                .px(px(8.0))
                .py(px(1.5))
                .bg(kt.success.opacity(0.13))
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(kt.success)
                .child(format!("+ {line}"))
                .into_any_element(),
        );
    }
    div()
        .w_full()
        .rounded(px(7.0))
        .overflow_hidden()
        .border_1()
        .border_color(tokens.border_subtle)
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .bg(tokens.hover_bg.opacity(0.5))
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.0))
                .text_color(tokens.text_muted)
                .child(diff.path.clone()),
        )
        .children(rows)
        .into_any_element()
}

fn truncate_preview(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        raw.to_string()
    } else {
        let mut s: String = raw.chars().take(max_chars).collect();
        s.push_str("\n…");
        s
    }
}
