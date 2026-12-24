use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscEvent {
    CwdChanged(PathBuf),
    Notification {
        title: Option<String>,
        body: String,
    },
    Bell,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    Agent,
    Editor,
    Shell,
    Server,
    Generic,
}

/// Classifies a terminal session based on live OSC title or foreground command hints
/// so the sidebar renders smart icons (matching the ADE design).
pub fn classify_session(title: &str, command_hint: Option<&str>) -> SessionKind {
    let combined = match command_hint {
        Some(cmd) => format!("{} {}", title, cmd).to_lowercase(),
        None => title.to_lowercase(),
    };

    const AGENTS: &[&str] = &[
        "agy",
        "antigravity",
        "claude",
        "codex",
        "opencode",
        "aider",
        "gemini",
        "cursor-agent",
        "goose",
        "copilot",
    ];
    if AGENTS.iter().any(|kw| contains_token(&combined, kw)) {
        return SessionKind::Agent;
    }

    const EDITORS: &[&str] = &["nvim", "vim", "hx", "helix", "emacs", "nano", "micro", "vi"];
    if EDITORS.iter().any(|kw| contains_token(&combined, kw)) {
        return SessionKind::Editor;
    }

    const SERVERS: &[&str] = &[
        "vite", "next", "uvicorn", "gunicorn", "webpack", "cargo watch", "npm run", "pnpm dev",
        "bun run", "docker", "kubectl", "server",
    ];
    if SERVERS.iter().any(|kw| combined.contains(kw)) {
        return SessionKind::Server;
    }

    const SHELLS: &[&str] = &["zsh", "bash", "fish", "sh", "nu", "nushell", "pwsh", "tcsh"];
    if SHELLS.iter().any(|kw| contains_token(&combined, kw)) {
        return SessionKind::Shell;
    }

    SessionKind::Generic
}

fn contains_token(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .any(|tok| tok == needle || tok.starts_with(&format!("{needle}-")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    Ground,
    Escape,
    OscPayload,
    OscEscape,
}

const MAX_OSC_PAYLOAD: usize = 8192;

/// Streaming OSC byte scanner that extracts OSC 7 (CWD), OSC 9 / OSC 777 (notifications),
/// and standalone BEL signals cleanly across arbitrary PTY read chunk boundaries.
#[derive(Debug)]
pub struct OscScanner {
    state: ScanState,
    buf: Vec<u8>,
}

impl Default for OscScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl OscScanner {
    pub fn new() -> Self {
        Self {
            state: ScanState::Ground,
            buf: Vec::with_capacity(256),
        }
    }

    pub fn advance(&mut self, bytes: &[u8]) -> Vec<OscEvent> {
        let mut events = Vec::new();
        for &b in bytes {
            match self.state {
                ScanState::Ground => match b {
                    0x1b => self.state = ScanState::Escape,
                    0x07 => events.push(OscEvent::Bell),
                    _ => {}
                },
                ScanState::Escape => match b {
                    b']' => {
                        self.buf.clear();
                        self.state = ScanState::OscPayload;
                    }
                    0x1b => {
                        // Stay in Escape
                    }
                    _ => self.state = ScanState::Ground,
                },
                ScanState::OscPayload => match b {
                    0x07 => {
                        if let Some(ev) = self.parse_osc_buf() {
                            events.push(ev);
                        }
                        self.buf.clear();
                        self.state = ScanState::Ground;
                    }
                    0x1b => {
                        self.state = ScanState::OscEscape;
                    }
                    _ => {
                        if self.buf.len() < MAX_OSC_PAYLOAD {
                            self.buf.push(b);
                        }
                    }
                },
                ScanState::OscEscape => match b {
                    b'\\' => {
                        if let Some(ev) = self.parse_osc_buf() {
                            events.push(ev);
                        }
                        self.buf.clear();
                        self.state = ScanState::Ground;
                    }
                    b']' => {
                        // Aborted previous OSC and started a new one
                        self.buf.clear();
                        self.state = ScanState::OscPayload;
                    }
                    _ => {
                        self.buf.clear();
                        self.state = ScanState::Ground;
                    }
                },
            }
        }
        events
    }

    fn parse_osc_buf(&self) -> Option<OscEvent> {
        let text = std::str::from_utf8(&self.buf).ok()?;
        let (code, rest) = text.split_once(';')?;
        match code {
            "7" => parse_osc7_cwd(rest).map(OscEvent::CwdChanged),
            "9" => parse_osc9_notification(rest),
            "777" => parse_osc777_notification(rest),
            _ => None,
        }
    }
}

fn parse_osc7_cwd(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // Format: file://<hostname>/<path> or file:///<path>
    let slash_idx = rest.find('/')?;
    let raw_path = &rest[slash_idx..];
    let decoded = percent_decode(raw_path);
    if decoded.is_empty() {
        return None;
    }
    Some(PathBuf::from(decoded))
}

fn parse_osc9_notification(payload: &str) -> Option<OscEvent> {
    // Ignore ConEmu / Windows Terminal progress sequences: OSC 9;4;state;progress
    if payload.starts_with("4;") {
        return None;
    }
    let body = payload.trim();
    if body.is_empty() {
        return None;
    }
    Some(OscEvent::Notification {
        title: None,
        body: body.to_string(),
    })
}

fn parse_osc777_notification(payload: &str) -> Option<OscEvent> {
    // Format: notify;<title>;<body>
    let rest = payload.strip_prefix("notify;")?;
    let (title, body) = match rest.split_once(';') {
        Some((t, b)) => (Some(t.trim().to_string()).filter(|s| !s.is_empty()), b.trim()),
        None => (None, rest.trim()),
    };
    if body.is_empty() && title.is_none() {
        return None;
    }
    Some(OscEvent::Notification {
        title,
        body: body.to_string(),
    })
}

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
