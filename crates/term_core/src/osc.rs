use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OscUrgency {
    Low,
    #[default]
    Normal,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscEvent {
    CwdChanged(PathBuf),
    Notification {
        title: Option<String>,
        body: String,
        urgency: OscUrgency,
    },
    Progress {
        state: u8,
        percent: Option<u8>,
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

/// Identifies a known coding agent from a terminal title or command hint, returning
/// a crisp display label when matched.
pub fn detect_agent_name(title: &str, command_hint: Option<&str>) -> Option<&'static str> {
    let combined = match command_hint {
        Some(cmd) => format!("{title} {cmd}").to_lowercase(),
        None => title.to_lowercase(),
    };

    const AGENT_MAP: &[(&str, &str)] = &[
        ("emu", "Emu"),
        ("antigravity", "Antigravity"),
        ("agy", "Antigravity"),
        ("claude", "Claude Code"),
        ("codex", "Codex"),
        ("gemini", "Gemini CLI"),
        ("oh-my-pi", "OMP"),
        ("omp", "OMP"),
        ("opencode", "OpenCode"),
        ("cursor-agent", "Cursor Agent"),
        ("aider", "Aider"),
        ("goose", "Goose"),
        ("copilot", "Copilot"),
        ("cline", "Cline"),
        ("amp", "Amp"),
        ("pi", "Pi"),
    ];

    for &(needle, display) in AGENT_MAP {
        if contains_token(&combined, needle) {
            return Some(display);
        }
    }
    None
}

/// Classifies a terminal session based on live OSC title or foreground command hints
/// so the sidebar renders smart icons.
pub fn classify_session(title: &str, command_hint: Option<&str>) -> SessionKind {
    if detect_agent_name(title, command_hint).is_some() {
        return SessionKind::Agent;
    }

    let combined = match command_hint {
        Some(cmd) => format!("{title} {cmd}").to_lowercase(),
        None => title.to_lowercase(),
    };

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

#[derive(Debug, Default)]
struct PendingOsc99 {
    title: String,
    body: String,
    urgency: OscUrgency,
}

const MAX_OSC_PAYLOAD: usize = 8192;
const MAX_PENDING_OSC99: usize = 16;

/// Streaming OSC byte scanner that extracts OSC 7 (CWD), OSC 9 / 9;4 / 777 / 99
/// (notifications & progress), and standalone BEL signals cleanly across arbitrary
/// PTY read chunk boundaries.
#[derive(Debug)]
pub struct OscScanner {
    state: ScanState,
    buf: Vec<u8>,
    pending_osc99: HashMap<String, PendingOsc99>,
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
            pending_osc99: HashMap::new(),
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

    fn parse_osc_buf(&mut self) -> Option<OscEvent> {
        let text = std::str::from_utf8(&self.buf).ok()?.to_string();
        let (code, rest) = text.split_once(';')?;
        match code {
            "7" => parse_osc7_cwd(rest).map(OscEvent::CwdChanged),
            "9" => parse_osc9(rest),
            "777" => parse_osc777_notification(rest),
            "99" => self.parse_osc99_notification(rest),
            _ => None,
        }
    }

    /// Parses Kitty Desktop Notification Protocol (`OSC 99;meta;payload ST`).
    /// Supports `i=<id>`, `d=0|1` (done), `p=title|body`, `u=0|1|2` (urgency), `e=1` (base64).
    fn parse_osc99_notification(&mut self, rest: &str) -> Option<OscEvent> {
        let (meta_str, raw_payload) = rest.split_once(';')?;
        let mut id = String::new();
        let mut done = true;
        let mut part = "title";
        let mut urgency: Option<OscUrgency> = None;
        let mut base64_encoded = false;

        for pair in meta_str.split(':').filter(|s| !s.is_empty()) {
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            match k {
                "i" => id = v.to_string(),
                "d" => done = v != "0",
                "p" => part = v,
                "u" => {
                    urgency = Some(match v {
                        "0" => OscUrgency::Low,
                        "2" => OscUrgency::Critical,
                        _ => OscUrgency::Normal,
                    });
                }
                "e" => base64_encoded = v == "1",
                _ => {}
            }
        }

        // Ignore query / alive / close control frames (`p=alive`, `p=?`, `p=close`).
        if !matches!(part, "title" | "body") {
            return None;
        }

        let decoded_payload = if base64_encoded {
            decode_base64_utf8(raw_payload)
        } else {
            raw_payload.to_string()
        };

        if self.pending_osc99.len() >= MAX_PENDING_OSC99 && !self.pending_osc99.contains_key(&id) {
            self.pending_osc99.clear();
        }

        let entry = self.pending_osc99.entry(id.clone()).or_default();
        if let Some(u) = urgency {
            entry.urgency = u;
        }
        match part {
            "body" => entry.body.push_str(&decoded_payload),
            _ => entry.title.push_str(&decoded_payload),
        }

        if !done {
            return None;
        }

        let completed = self.pending_osc99.remove(&id)?;
        let title = completed.title.trim().to_string();
        let body = completed.body.trim().to_string();
        if title.is_empty() && body.is_empty() {
            return None;
        }
        let (final_title, final_body) = if body.is_empty() {
            (None, title)
        } else {
            (Some(title).filter(|s| !s.is_empty()), body)
        };
        Some(OscEvent::Notification {
            title: final_title,
            body: final_body,
            urgency: completed.urgency,
        })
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

fn parse_osc9(payload: &str) -> Option<OscEvent> {
    // ConEmu / Windows Terminal / Ghostty progress sequence: OSC 9;4;state[;progress]
    if let Some(rest) = payload.strip_prefix("4;") {
        let mut parts = rest.split(';');
        let state = parts.next()?.trim().parse::<u8>().ok()?;
        let percent = parts
            .next()
            .and_then(|p| p.trim().parse::<u8>().ok())
            .map(|p| p.min(100));
        return Some(OscEvent::Progress { state, percent });
    }
    let body = payload.trim();
    if body.is_empty() {
        return None;
    }
    Some(OscEvent::Notification {
        title: None,
        body: body.to_string(),
        urgency: OscUrgency::Normal,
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
        urgency: OscUrgency::Normal,
    })
}

fn decode_base64_utf8(input: &str) -> String {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for &b in input.as_bytes() {
        if b == b'=' {
            break;
        }
        let Some(v) = val(b) else {
            continue;
        };
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osc9_osc777_and_osc9_progress() {
        let mut scanner = OscScanner::new();
        let events = scanner.advance(
            b"\x1b]9;Claude needs permission\x07\x1b]777;notify;Codex;Turn complete\x07\x1b]9;4;2;65\x07",
        );
        assert_eq!(
            events,
            vec![
                OscEvent::Notification {
                    title: None,
                    body: "Claude needs permission".into(),
                    urgency: OscUrgency::Normal,
                },
                OscEvent::Notification {
                    title: Some("Codex".into()),
                    body: "Turn complete".into(),
                    urgency: OscUrgency::Normal,
                },
                OscEvent::Progress {
                    state: 2,
                    percent: Some(65),
                },
            ]
        );
    }

    #[test]
    fn parses_kitty_osc99_chunked_and_base64() {
        let mut scanner = OscScanner::new();
        let first = scanner.advance(b"\x1b]99;i=job1:d=0:p=title:u=2;Claude Code\x1b\\");
        assert!(first.is_empty());
        // "Approve rm -rf?" in base64 -> QXBwb3Zl is wrong; "Approve?" = QXBwb3Zl? Let's use "Waiting" = V2FpdGluZw==
        let second = scanner.advance(b"\x1b]99;i=job1:d=1:p=body:e=1;V2FpdGluZw==\x1b\\");
        assert_eq!(
            second,
            vec![OscEvent::Notification {
                title: Some("Claude Code".into()),
                body: "Waiting".into(),
                urgency: OscUrgency::Critical,
            }]
        );
    }

    #[test]
    fn detects_known_coding_agents() {
        assert_eq!(detect_agent_name("emu — term-emu", None), Some("Emu"));
        assert_eq!(detect_agent_name("claude — term-emu", None), Some("Claude Code"));
        assert_eq!(detect_agent_name("omp", None), Some("OMP"));
        assert_eq!(detect_agent_name("agy session", None), Some("Antigravity"));
        assert_eq!(detect_agent_name("zsh", None), None);
        assert_eq!(classify_session("pi — refactor", None), SessionKind::Agent);
    }
}
