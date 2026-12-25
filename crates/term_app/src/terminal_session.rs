use anyhow::Result;
use gpui::{ClipboardItem, Context, EventEmitter, SharedString, Task};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use term_core::{
    PaneId, SessionKind, TerminalEngine, TerminalNotification, TerminalSpawnConfig,
    classify_session,
};

#[derive(Debug, Clone)]
pub enum TerminalSessionEvent {
    TitleChanged,
    CwdChanged {
        pane_id: PaneId,
        cwd: PathBuf,
    },
    OutputActivity {
        pane_id: PaneId,
    },
    CommandFinished {
        pane_id: PaneId,
    },
    Bell {
        pane_id: PaneId,
    },
    Notification {
        pane_id: PaneId,
        title: Option<String>,
        body: String,
    },
    Exited {
        pane_id: PaneId,
        exit_code: Option<i32>,
    },
}

pub struct TerminalSession {
    pub engine: Arc<TerminalEngine>,
    pub title: Option<String>,
    pub cwd: PathBuf,
    pub kind: SessionKind,
    pub exited: Option<Option<i32>>,
    display_title_cache: SharedString,
    _reader_task: Option<Task<()>>,
}

impl EventEmitter<TerminalSessionEvent> for TerminalSession {}

impl TerminalSession {
    pub fn spawn(
        pane_id: PaneId,
        config: TerminalSpawnConfig,
        cx: &mut Context<Self>,
    ) -> Result<Self> {
        let initial_cwd = config.cwd.clone();
        let command_hint = config
            .command
            .as_ref()
            .and_then(|c| c.first())
            .cloned()
            .or_else(|| config.shell.clone());

        let (tx, rx) = smol::channel::bounded::<()>(1);
        let wakeup_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx.try_send(());
        });

        let engine = Arc::new(TerminalEngine::spawn(config, wakeup_cb)?);
        let engine_for_task = Arc::clone(&engine);

        let reader_task = cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                let events = engine_for_task.drain_events();
                let mut saw_output = false;

                let updated = this.update(cx, |session, cx| {
                    for event in events {
                        match event {
                            TerminalNotification::Title(title) => {
                                let kind = classify_session(&title, command_hint.as_deref());
                                session.title = Some(title);
                                session.kind = kind;
                                session.refresh_display_title();
                                cx.emit(TerminalSessionEvent::TitleChanged);
                            }
                            TerminalNotification::ResetTitle => {
                                session.title = None;
                                session.kind = classify_session("", command_hint.as_deref());
                                session.refresh_display_title();
                                cx.emit(TerminalSessionEvent::TitleChanged);
                            }
                            TerminalNotification::CwdChanged(cwd) => {
                                session.cwd = cwd.clone();
                                session.refresh_display_title();
                                cx.emit(TerminalSessionEvent::CwdChanged { pane_id, cwd });
                            }
                            TerminalNotification::Bell => {
                                cx.emit(TerminalSessionEvent::Bell { pane_id });
                            }
                            TerminalNotification::Notification { title, body } => {
                                cx.emit(TerminalSessionEvent::Notification {
                                    pane_id,
                                    title,
                                    body,
                                });
                            }
                            TerminalNotification::ClipboardStore(text) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }
                            TerminalNotification::Exited(code) => {
                                session.exited = Some(code);
                                cx.emit(TerminalSessionEvent::Exited {
                                    pane_id,
                                    exit_code: code,
                                });
                            }
                            TerminalNotification::OutputActivity => {
                                saw_output = true;
                            }
                            TerminalNotification::CommandFinished => {
                                saw_output = false;
                                cx.emit(TerminalSessionEvent::CommandFinished { pane_id });
                            }
                        }
                    }

                    if saw_output {
                        cx.emit(TerminalSessionEvent::OutputActivity { pane_id });
                    }
                    cx.notify();
                });

                if updated.is_err() {
                    break;
                }

                // Pace high-throughput output floods cleanly (~120Hz ceiling) so UI input stays snappy.
                if saw_output {
                    cx.background_executor()
                        .timer(Duration::from_millis(8))
                        .await;
                }
            }
        });

        let initial_kind = classify_session("", None);
        let display_title_cache = compute_display_title(None, &initial_cwd);

        Ok(Self {
            engine,
            title: None,
            cwd: initial_cwd,
            kind: initial_kind,
            exited: None,
            display_title_cache,
            _reader_task: Some(reader_task),
        })
    }

    /// Non-panicking fallback session used when PTY allocation fails or inside headless GPUI tests.
    pub fn new_headless(cwd: PathBuf, error: Option<String>) -> Self {
        let engine = Arc::new(TerminalEngine::new_headless(80, 24, 2000));
        if let Some(msg) = &error {
            engine.advance_bytes(format!("Failed to launch terminal PTY: {msg}\r\n").as_bytes());
        }
        let display_title_cache = compute_display_title(None, &cwd);
        Self {
            engine,
            title: None,
            cwd,
            kind: SessionKind::Shell,
            exited: error.as_ref().map(|_| None),
            display_title_cache,
            _reader_task: None,
        }
    }

    fn refresh_display_title(&mut self) {
        self.display_title_cache = compute_display_title(self.title.as_deref(), &self.cwd);
    }

    pub fn display_title(&self) -> SharedString {
        self.display_title_cache.clone()
    }
}

fn compute_display_title(title: Option<&str>, cwd: &Path) -> SharedString {
    if let Some(title) = title {
        let trimmed = title.trim();
        if !trimmed.is_empty() {
            return SharedString::from(trimmed.to_string());
        }
    }
    cwd.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(|name| SharedString::from(name.to_string()))
        .unwrap_or_else(|| SharedString::from("shell"))
}
