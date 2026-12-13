//! Mouse reports, paste and focus sequences sent to programs that ask for them.

use super::keys::Mods;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// Motion with no button held (any-event tracking).
    None,
}

impl Button {
    fn code(self) -> u8 {
        match self {
            Button::Left => 0,
            Button::Middle => 1,
            Button::Right => 2,
            Button::None => 3,
            Button::WheelUp => 64,
            Button::WheelDown => 65,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Press,
    Release,
    Motion,
}

/// Encodes a mouse event at a zero-based cell. SGR (`CSI < … M/m`) when `sgr`, otherwise the
/// legacy X10 form, which can't express columns or rows past 222.
pub fn report(
    button: Button,
    action: Action,
    col: usize,
    row: usize,
    mods: Mods,
    sgr: bool,
) -> Option<Vec<u8>> {
    let mut code = button.code();
    if mods.shift {
        code += 4;
    }
    if mods.alt {
        code += 8;
    }
    if mods.ctrl {
        code += 16;
    }
    if action == Action::Motion {
        code += 32;
    }

    if sgr {
        let suffix = if action == Action::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{};{}{suffix}", col + 1, row + 1).into_bytes());
    }

    if action == Action::Release {
        // X10 has no per-button release: report button 3, keeping the modifier bits.
        code = (code & !0b11) | 3;
    }
    let encode = |v: usize| u8::try_from(v + 1 + 32).ok();
    Some(vec![
        0x1b,
        b'[',
        b'M',
        32 + code,
        encode(col)?,
        encode(row)?,
    ])
}

/// Text to send for a paste: line endings become CR, and bracketed paste wraps it so the
/// program can tell it apart from typing. Embedded end markers are removed so pasted text
/// can't break out of the bracket.
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if !bracketed {
        return normalized.into_bytes();
    }
    let inner = normalized.replace("\x1b[201~", "").replace("\x1b[200~", "");
    let mut out = Vec::with_capacity(inner.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(inner.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

pub fn focus(focused: bool) -> &'static [u8] {
    if focused { b"\x1b[I" } else { b"\x1b[O" }
}

/// Arrow keys for wheel scrolling in full-screen programs that don't track the mouse
/// (alternate-scroll mode, e.g. `less` or `man`).
pub fn alternate_scroll(lines: i32, app_cursor: bool) -> Vec<u8> {
    let key: &[u8] = match (lines > 0, app_cursor) {
        (true, true) => b"\x1bOA",
        (true, false) => b"\x1b[A",
        (false, true) => b"\x1bOB",
        (false, false) => b"\x1b[B",
    };
    key.repeat(lines.unsigned_abs() as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
    };

    #[test]
    fn sgr_reports() {
        assert_eq!(
            report(Button::Left, Action::Press, 0, 0, NONE, true).unwrap(),
            b"\x1b[<0;1;1M"
        );
        assert_eq!(
            report(Button::Left, Action::Release, 9, 4, NONE, true).unwrap(),
            b"\x1b[<0;10;5m"
        );
        assert_eq!(
            report(Button::WheelDown, Action::Press, 2, 3, NONE, true).unwrap(),
            b"\x1b[<65;3;4M"
        );
        assert_eq!(
            report(Button::Left, Action::Motion, 1, 1, NONE, true).unwrap(),
            b"\x1b[<32;2;2M"
        );
        let ctrl = Mods { ctrl: true, ..NONE };
        assert_eq!(
            report(Button::Right, Action::Press, 0, 0, ctrl, true).unwrap(),
            b"\x1b[<18;1;1M"
        );
    }

    #[test]
    fn legacy_reports() {
        assert_eq!(
            report(Button::Left, Action::Press, 0, 0, NONE, false).unwrap(),
            [0x1b, b'[', b'M', 32, 33, 33]
        );
        assert_eq!(
            report(Button::Right, Action::Release, 1, 2, NONE, false).unwrap(),
            [0x1b, b'[', b'M', 35, 34, 35]
        );
        assert_eq!(
            report(Button::Left, Action::Press, 300, 0, NONE, false),
            None
        );
    }

    #[test]
    fn pastes() {
        assert_eq!(paste("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(paste("ls", true), b"\x1b[200~ls\x1b[201~");
        assert_eq!(
            paste("x\x1b[201~rm -rf /", true),
            b"\x1b[200~xrm -rf /\x1b[201~"
        );
    }

    #[test]
    fn alternate_scroll_sends_arrows() {
        assert_eq!(alternate_scroll(2, false), b"\x1b[A\x1b[A");
        assert_eq!(alternate_scroll(-1, true), b"\x1bOB");
    }
}
