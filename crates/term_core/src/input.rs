use alacritty_terminal::term::TermMode;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
}

impl KeyModifiers {
    /// Returns the xterm CSI modifier parameter (`1 + bitmask`), or `None` if no modifiers are held.
    pub fn xterm_param(self) -> Option<u8> {
        let mut mask = 0u8;
        if self.shift {
            mask |= 1;
        }
        if self.alt {
            mask |= 2;
        }
        if self.ctrl {
            mask |= 4;
        }
        if mask == 0 { None } else { Some(1 + mask) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyInput {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    F(u8),
}

/// Encodes a key event into the VT/ANSI byte sequence expected by the PTY.
pub fn encode_key(
    key: KeyInput,
    mods: KeyModifiers,
    mode: TermMode,
    option_as_meta: bool,
) -> Option<Vec<u8>> {
    // Super/Command chords are handled by the application keymap, never forwarded raw.
    if mods.super_key {
        return None;
    }

    let app_cursor = mode.contains(TermMode::APP_CURSOR);

    match key {
        KeyInput::Enter => {
            if mods.shift {
                // Multi-line prompt support for modern CLIs (Claude Code, Codex, Antigravity CLI, etc.)
                if mode.contains(TermMode::DISAMBIGUATE_ESC_CODES) {
                    Some(b"\x1b[13;2u".to_vec())
                } else {
                    Some(b"\x1b\r".to_vec())
                }
            } else if mods.alt && option_as_meta {
                Some(b"\x1b\r".to_vec())
            } else if mode.contains(TermMode::LINE_FEED_NEW_LINE) {
                Some(b"\r\n".to_vec())
            } else {
                Some(b"\r".to_vec())
            }
        }
        KeyInput::Tab => {
            if mods.shift {
                Some(b"\x1b[Z".to_vec())
            } else {
                Some(b"\t".to_vec())
            }
        }
        KeyInput::Backspace => {
            if mods.ctrl {
                Some(vec![0x08])
            } else if mods.alt && option_as_meta {
                Some(vec![0x1b, 0x7f])
            } else {
                Some(vec![0x7f])
            }
        }
        KeyInput::Escape => Some(vec![0x1b]),
        KeyInput::Space => {
            if mods.ctrl {
                Some(vec![0x00])
            } else if mods.alt && option_as_meta {
                Some(b"\x1b ".to_vec())
            } else {
                Some(b" ".to_vec())
            }
        }
        KeyInput::Up => Some(encode_cursor_key(b'A', mods, app_cursor)),
        KeyInput::Down => Some(encode_cursor_key(b'B', mods, app_cursor)),
        KeyInput::Right => Some(encode_cursor_key(b'C', mods, app_cursor)),
        KeyInput::Left => Some(encode_cursor_key(b'D', mods, app_cursor)),
        KeyInput::Home => Some(encode_cursor_key(b'H', mods, app_cursor)),
        KeyInput::End => Some(encode_cursor_key(b'F', mods, app_cursor)),
        KeyInput::Insert => Some(encode_tilde_key(2, mods)),
        KeyInput::Delete => Some(encode_tilde_key(3, mods)),
        KeyInput::PageUp => Some(encode_tilde_key(5, mods)),
        KeyInput::PageDown => Some(encode_tilde_key(6, mods)),
        KeyInput::F(n) => encode_function_key(n, mods),
        KeyInput::Char(ch) => {
            if mods.ctrl {
                let ctrl_byte = ctrl_char_to_byte(ch)?;
                if mods.alt && option_as_meta {
                    Some(vec![0x1b, ctrl_byte])
                } else {
                    Some(vec![ctrl_byte])
                }
            } else if mods.alt && option_as_meta {
                let effective = if mods.shift {
                    apply_shift_ascii(ch)
                } else {
                    ch
                };
                let mut out = vec![0x1b];
                let mut buf = [0u8; 4];
                out.extend_from_slice(effective.encode_utf8(&mut buf).as_bytes());
                Some(out)
            } else {
                let mut buf = [0u8; 4];
                Some(ch.encode_utf8(&mut buf).as_bytes().to_vec())
            }
        }
    }
}

fn apply_shift_ascii(ch: char) -> char {
    match ch {
        'a'..='z' => ch.to_ascii_uppercase(),
        ',' => '<',
        '.' => '>',
        '/' => '?',
        ';' => ':',
        '\'' => '"',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        '-' => '_',
        '=' => '+',
        '`' => '~',
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        other => other,
    }
}

fn ctrl_char_to_byte(ch: char) -> Option<u8> {
    let lower = ch.to_ascii_lowercase();
    match lower {
        '@' | ' ' | '2' => Some(0x00),
        'a'..='z' => Some((lower as u8) - b'a' + 1),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '/' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

fn encode_cursor_key(code: u8, mods: KeyModifiers, app_cursor: bool) -> Vec<u8> {
    if let Some(m) = mods.xterm_param() {
        format!("\x1b[1;{}{}", m, code as char).into_bytes()
    } else if app_cursor {
        vec![0x1b, b'O', code]
    } else {
        vec![0x1b, b'[', code]
    }
}

fn encode_tilde_key(num: u8, mods: KeyModifiers) -> Vec<u8> {
    if let Some(m) = mods.xterm_param() {
        format!("\x1b[{};{}~", num, m).into_bytes()
    } else {
        format!("\x1b[{}~", num).into_bytes()
    }
}

fn encode_function_key(n: u8, mods: KeyModifiers) -> Option<Vec<u8>> {
    match n {
        1..=4 => {
            let suffix = match n {
                1 => 'P',
                2 => 'Q',
                3 => 'R',
                4 => 'S',
                _ => unreachable!(),
            };
            if let Some(m) = mods.xterm_param() {
                Some(format!("\x1b[1;{}{}", m, suffix).into_bytes())
            } else {
                Some(format!("\x1bO{}", suffix).into_bytes())
            }
        }
        5 => Some(encode_tilde_key(15, mods)),
        6 => Some(encode_tilde_key(17, mods)),
        7 => Some(encode_tilde_key(18, mods)),
        8 => Some(encode_tilde_key(19, mods)),
        9 => Some(encode_tilde_key(20, mods)),
        10 => Some(encode_tilde_key(21, mods)),
        11 => Some(encode_tilde_key(23, mods)),
        12 => Some(encode_tilde_key(24, mods)),
        _ => None,
    }
}

/// Encodes clipboard text for pasting into the PTY, respecting `TermMode::BRACKETED_PASTE`
/// and stripping unsafe escape-sequence close markers from untrusted paste payloads.
pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let sanitized = normalized.replace("\x1b[201~", "");
        let mut out = Vec::with_capacity(sanitized.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(sanitized.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        normalized.into_bytes()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Drag,
    Move,
}

/// Returns true if mouse events should be reported to the PTY rather than handled locally for selection.
/// Holding `Shift` always bypasses mouse reporting so local text selection works inside TUI apps.
pub fn should_report_mouse(mode: TermMode, mods: KeyModifiers) -> bool {
    !mods.shift && mode.intersects(TermMode::MOUSE_MODE)
}

/// Encodes a mouse event into SGR 1006 or X10 escape sequences, or alternate-scroll arrow keys
/// when in `ALT_SCREEN` with `ALTERNATE_SCROLL`.
pub fn encode_mouse(
    action: MouseAction,
    button: MouseButton,
    col_zero_based: usize,
    row_zero_based: usize,
    mods: KeyModifiers,
    mode: TermMode,
) -> Option<Vec<u8>> {
    if mods.shift {
        return None;
    }

    // Handle mouse wheel in alternate screen when mouse reporting isn't enabled (e.g. `less`, `man`, `git log`).
    if matches!(button, MouseButton::WheelUp | MouseButton::WheelDown)
        && !mode.intersects(TermMode::MOUSE_MODE)
    {
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            let code = if button == MouseButton::WheelUp {
                b'A'
            } else {
                b'B'
            };
            return Some(encode_cursor_key(
                code,
                KeyModifiers::default(),
                mode.contains(TermMode::APP_CURSOR),
            ));
        }
        return None;
    }

    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }

    match action {
        MouseAction::Move if !mode.contains(TermMode::MOUSE_MOTION) => return None,
        MouseAction::Drag
            if !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) =>
        {
            return None;
        }
        _ => {}
    }

    let mut cb: u8 = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };

    if matches!(action, MouseAction::Drag | MouseAction::Move) {
        cb += 32;
        if action == MouseAction::Move {
            cb = 35; // No button held motion
        }
    }

    if mods.alt {
        cb |= 8;
    }
    if mods.ctrl {
        cb |= 16;
    }

    let col = col_zero_based + 1;
    let row = row_zero_based + 1;

    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if action == MouseAction::Release {
            'm'
        } else {
            'M'
        };
        Some(format!("\x1b[<{};{};{}{}", cb, col, row, suffix).into_bytes())
    } else {
        // Legacy X10 / normal mouse reporting (clamped to byte limit 223)
        let x10_cb = if action == MouseAction::Release {
            3 + 32
        } else {
            cb + 32
        };
        let x = (col.min(223) as u8) + 32;
        let y = (row.min(223) as u8) + 32;
        Some(vec![0x1b, b'[', b'M', x10_cb, x, y])
    }
}
