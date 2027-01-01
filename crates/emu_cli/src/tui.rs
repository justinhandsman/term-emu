//! Optional `--tui` full-screen differential terminal renderer built directly on `crossterm`
//! (`pi-tui`-inspired line-diff screen buffer — zero flicker, Agent Hub `Alt+A`, status HUD).

use crate::bootstrap::{SessionOverrides, bootstrap_session};
use anyhow::Result;
use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode, size,
};
use emu_core::{AgentEvent, AutoDenyInteractionHandler};
use emu_protocol::emu_ext::SubagentProgressNotification;
use emu_protocol::usage::DetailedUsageBreakdown;
use parking_lot::Mutex;
use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;

#[derive(Default)]
struct TuiState {
    lines: Vec<String>,
    input: String,
    scroll: usize,
    busy: bool,
    show_agent_hub: bool,
    workers: Vec<SubagentProgressNotification>,
    usage: DetailedUsageBreakdown,
}

/// Differential line-buffered screen renderer: only rewrites rows whose content changed.
struct DiffScreen {
    prev_rows: Vec<String>,
}

impl DiffScreen {
    fn new() -> Self {
        Self {
            prev_rows: Vec::new(),
        }
    }

    fn flush(&mut self, rows: Vec<String>) -> io::Result<()> {
        let mut out = io::stdout();
        if self.prev_rows.len() != rows.len() {
            execute!(out, Clear(ClearType::All))?;
            self.prev_rows.clear();
        }
        for (y, row) in rows.iter().enumerate() {
            if self.prev_rows.get(y) != Some(row) {
                execute!(out, MoveTo(0, y as u16), Clear(ClearType::CurrentLine))?;
                write!(out, "{row}")?;
            }
        }
        out.flush()?;
        self.prev_rows = rows;
        Ok(())
    }
}

pub async fn run_fullscreen_tui(ov: SessionOverrides, initial_prompt: Option<String>) -> Result<()> {
    let boot = bootstrap_session(ov, Arc::new(AutoDenyInteractionHandler { allow_all: true })).await?;
    let state = Arc::new(Mutex::new(TuiState::default()));
    {
        let cfg = boot.runtime.config_snapshot();
        state.lock().lines.push(format!(
            "emu TUI · {}/{} · mode={} · Alt+A Agent Hub · Esc/Ctrl+C Quit",
            cfg.default_provider,
            cfg.default_model,
            cfg.permission_mode.as_str()
        ));
    }

    let mut rx = boot.runtime.subscribe();
    let st_ev = state.clone();
    let ev_task = tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            let mut st = st_ev.lock();
            match ev {
                AgentEvent::TextDelta { delta, .. } => {
                    if st.lines.is_empty() {
                        st.lines.push(String::new());
                    }
                    for (i, seg) in delta.split('\n').enumerate() {
                        if i > 0 {
                            st.lines.push(String::new());
                        }
                        if let Some(last) = st.lines.last_mut() {
                            last.push_str(seg);
                        }
                    }
                }
                AgentEvent::ToolCallStarted {
                    tool_name, title, ..
                } => {
                    st.lines.push(format!("▸ {tool_name}: {title}"));
                }
                AgentEvent::ToolCallCompleted {
                    tool_name,
                    is_error,
                    duration_ms,
                    ..
                } => {
                    let mark = if is_error { "✗" } else { "✓" };
                    st.lines.push(format!("  {mark} {tool_name} ({duration_ms}ms)"));
                }
                AgentEvent::SubagentProgress(p) => {
                    if let Some(existing) =
                        st.workers.iter_mut().find(|w| w.subagent_id == p.subagent_id)
                    {
                        *existing = p;
                    } else {
                        st.workers.push(p);
                    }
                }
                AgentEvent::UsageUpdated { cumulative, .. } => {
                    st.usage = cumulative;
                }
                AgentEvent::TurnFinished { .. } => {
                    st.busy = false;
                }
                _ => {}
            }
        }
    });

    if let Some(p) = initial_prompt
        && !p.trim().is_empty()
    {
        state.lock().busy = true;
        let rt = boot.runtime.clone();
        tokio::spawn(async move {
            let _ = rt.run_turn_text(&p, Vec::new(), None).await;
        });
    }

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, Hide)?;

    let mut screen = DiffScreen::new();
    let res = loop {
        let (cols, rows_h) = size().unwrap_or((100, 30));
        let frame = render_frame(&state.lock(), cols as usize, rows_h as usize);
        if let Err(e) = screen.flush(frame) {
            break Err(e.into());
        }

        if event::poll(Duration::from_millis(33))?
            && let Event::Key(k) = event::read()?
        {
            match (k.code, k.modifiers) {
                (KeyCode::Char('c'), KeyModifiers::CONTROL) | (KeyCode::Esc, _) => {
                    boot.runtime.cancel_active_turn();
                    break Ok(());
                }
                (KeyCode::Char('a'), KeyModifiers::ALT) => {
                    let mut st = state.lock();
                    st.show_agent_hub = !st.show_agent_hub;
                }
                (KeyCode::PageUp, _) => {
                    let mut st = state.lock();
                    st.scroll = st.scroll.saturating_add(5);
                }
                (KeyCode::PageDown, _) => {
                    let mut st = state.lock();
                    st.scroll = st.scroll.saturating_sub(5);
                }
                (KeyCode::Backspace, _) => {
                    state.lock().input.pop();
                }
                (KeyCode::Enter, _) => {
                    let prompt = {
                        let mut st = state.lock();
                        if st.input.trim().is_empty() {
                            None
                        } else {
                            let text = std::mem::take(&mut st.input);
                            st.lines.push(format!("> {text}"));
                            st.lines.push(String::new());
                            st.busy = true;
                            Some(text)
                        }
                    };
                    if let Some(p) = prompt {
                        let rt = boot.runtime.clone();
                        tokio::spawn(async move {
                            let _ = rt.run_turn_text(&p, Vec::new(), None).await;
                        });
                    }
                }
                (KeyCode::Char(c), _) => {
                    state.lock().input.push(c);
                }
                _ => {}
            }
        }
    };

    ev_task.abort();
    let _ = execute!(io::stdout(), Show, LeaveAlternateScreen);
    let _ = disable_raw_mode();
    res
}

fn render_frame(st: &TuiState, cols: usize, rows: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(rows);
    let header = format!(
        "\x1b[7m emu --tui | in:{} out:{} cost:${:.4} | {} \x1b[0m",
        st.usage.input_tokens,
        st.usage.output_tokens,
        st.usage.cost_usd,
        if st.busy { "WORKING" } else { "READY" }
    );
    out.push(truncate_visible(&header, cols));

    let hub_rows = if st.show_agent_hub { 5 } else { 0 };
    let body_rows = rows.saturating_sub(3 + hub_rows);
    let total = st.lines.len();
    let end = total.saturating_sub(st.scroll);
    let start = end.saturating_sub(body_rows);
    for i in 0..body_rows {
        let line = st.lines.get(start + i).map(String::as_str).unwrap_or("");
        out.push(truncate_visible(line, cols));
    }

    if st.show_agent_hub {
        out.push(format!("\x1b[35m── Agent Hub ({} workers) ──\x1b[0m", st.workers.len()));
        for i in 0..(hub_rows - 1) {
            let line = st
                .workers
                .get(i)
                .map(|w| format!("  {} [{:?}] {}", w.subagent_id, w.status, w.title))
                .unwrap_or_default();
            out.push(truncate_visible(&line, cols));
        }
    }

    out.push("─".repeat(cols.min(200)));
    out.push(truncate_visible(&format!("❯ {}", st.input), cols));
    out
}

fn truncate_visible(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max.saturating_sub(1)).collect()
    }
}
