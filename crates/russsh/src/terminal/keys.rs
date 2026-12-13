//! Translates key presses into the bytes an xterm-compatible terminal sends.
//!
//! Plain text (letters, digits, punctuation, with or without Shift) is not handled here: it
//! arrives through the IME text path so input methods and dead keys work. This module covers
//! named keys and Ctrl/Alt combinations.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    /// The xterm modifier parameter: 1 + Shift + 2·Alt + 4·Ctrl.
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }

    fn any(self) -> bool {
        self.ctrl || self.alt || self.shift
    }
}

fn csi_or_ss3(letter: char, mods: Mods, app_cursor: bool) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[1;{}{letter}", mods.param()).into_bytes()
    } else if app_cursor {
        format!("\x1bO{letter}").into_bytes()
    } else {
        format!("\x1b[{letter}").into_bytes()
    }
}

fn tilde(code: u8, mods: Mods) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[{code};{}~", mods.param()).into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

fn function_key(n: u8, mods: Mods) -> Option<Vec<u8>> {
    Some(match n {
        1..=4 => {
            let letter = ['P', 'Q', 'R', 'S'][(n - 1) as usize];
            if mods.any() {
                format!("\x1b[1;{}{letter}", mods.param()).into_bytes()
            } else {
                format!("\x1bO{letter}").into_bytes()
            }
        }
        5 => tilde(15, mods),
        6 => tilde(17, mods),
        7 => tilde(18, mods),
        8 => tilde(19, mods),
        9 => tilde(20, mods),
        10 => tilde(21, mods),
        11 => tilde(23, mods),
        12 => tilde(24, mods),
        _ => return None,
    })
}

fn with_alt(alt: bool, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 1);
    if alt {
        out.push(0x1b);
    }
    out.extend_from_slice(bytes);
    out
}

/// The C0 control code for Ctrl+`c`, following xterm's mapping of digits and punctuation.
fn control_code(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 - b'a' + 1,
        '@' | '2' | ' ' | '`' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' | '~' => 0x1e,
        '_' | '7' | '-' | '/' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

/// Bytes for a key press, or `None` when the key should be handled as text input (or not at all).
///
/// `key` uses GPUI's names (`enter`, `pageup`, `f5`, `a`, …); `key_char` is the character the key
/// produces with the current modifiers, if any.
pub fn encode(key: &str, key_char: Option<&str>, mods: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let bytes = match key {
        "enter" => with_alt(mods.alt, b"\r"),
        "backspace" if mods.ctrl => with_alt(mods.alt, b"\x08"),
        "backspace" => with_alt(mods.alt, b"\x7f"),
        "tab" if mods.shift => b"\x1b[Z".to_vec(),
        "tab" => with_alt(mods.alt, b"\t"),
        "escape" => with_alt(mods.alt, b"\x1b"),
        "space" if mods.ctrl => with_alt(mods.alt, b"\0"),
        "space" if mods.alt => b"\x1b ".to_vec(),
        "up" => csi_or_ss3('A', mods, app_cursor),
        "down" => csi_or_ss3('B', mods, app_cursor),
        "right" => csi_or_ss3('C', mods, app_cursor),
        "left" => csi_or_ss3('D', mods, app_cursor),
        "home" => csi_or_ss3('H', mods, app_cursor),
        "end" => csi_or_ss3('F', mods, app_cursor),
        "insert" => tilde(2, mods),
        "delete" => tilde(3, mods),
        "pageup" => tilde(5, mods),
        "pagedown" => tilde(6, mods),
        _ if key.len() > 1 && key.starts_with('f') => function_key(key[1..].parse().ok()?, mods)?,
        _ => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            if mods.ctrl {
                let code = control_code(c)?;
                with_alt(mods.alt, &[code])
            } else if mods.alt {
                let text = key_char
                    .filter(|t| !t.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        if mods.shift {
                            c.to_uppercase().to_string()
                        } else {
                            c.to_string()
                        }
                    });
                with_alt(true, text.as_bytes())
            } else {
                return None;
            }
        }
    };
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
    };
    const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
    };
    const ALT: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: false,
    };
    const SHIFT: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: true,
    };

    fn enc(key: &str, mods: Mods) -> Option<Vec<u8>> {
        encode(key, None, mods, false)
    }

    #[test]
    fn named_keys() {
        assert_eq!(enc("enter", NONE).unwrap(), b"\r");
        assert_eq!(enc("backspace", NONE).unwrap(), b"\x7f");
        assert_eq!(enc("backspace", CTRL).unwrap(), b"\x08");
        assert_eq!(enc("tab", NONE).unwrap(), b"\t");
        assert_eq!(enc("tab", SHIFT).unwrap(), b"\x1b[Z");
        assert_eq!(enc("escape", NONE).unwrap(), b"\x1b");
        assert_eq!(enc("delete", NONE).unwrap(), b"\x1b[3~");
        assert_eq!(enc("pageup", NONE).unwrap(), b"\x1b[5~");
        assert_eq!(enc("pagedown", SHIFT).unwrap(), b"\x1b[6;2~");
    }

    #[test]
    fn cursor_keys_follow_application_mode() {
        assert_eq!(encode("up", None, NONE, false).unwrap(), b"\x1b[A");
        assert_eq!(encode("up", None, NONE, true).unwrap(), b"\x1bOA");
        assert_eq!(encode("left", None, CTRL, true).unwrap(), b"\x1b[1;5D");
        let ctrl_shift = Mods {
            ctrl: true,
            shift: true,
            alt: false,
        };
        assert_eq!(
            encode("right", None, ctrl_shift, false).unwrap(),
            b"\x1b[1;6C"
        );
        assert_eq!(encode("home", None, NONE, false).unwrap(), b"\x1b[H");
        assert_eq!(encode("end", None, NONE, true).unwrap(), b"\x1bOF");
    }

    #[test]
    fn function_keys() {
        assert_eq!(enc("f1", NONE).unwrap(), b"\x1bOP");
        assert_eq!(enc("f4", SHIFT).unwrap(), b"\x1b[1;2S");
        assert_eq!(enc("f5", NONE).unwrap(), b"\x1b[15~");
        assert_eq!(enc("f12", CTRL).unwrap(), b"\x1b[24;5~");
        assert_eq!(enc("f13", NONE), None);
    }

    #[test]
    fn control_and_alt_combinations() {
        assert_eq!(enc("c", CTRL).unwrap(), [0x03]);
        assert_eq!(enc("a", CTRL).unwrap(), [0x01]);
        assert_eq!(enc("z", CTRL).unwrap(), [0x1a]);
        assert_eq!(enc("[", CTRL).unwrap(), [0x1b]);
        assert_eq!(enc("space", CTRL).unwrap(), [0x00]);
        assert_eq!(enc("2", CTRL).unwrap(), [0x00]);
        assert_eq!(enc("/", CTRL).unwrap(), [0x1f]);
        let ctrl_alt = Mods {
            ctrl: true,
            alt: true,
            shift: false,
        };
        assert_eq!(enc("x", ctrl_alt).unwrap(), b"\x1b\x18");
        assert_eq!(enc("b", ALT).unwrap(), b"\x1bb");
        let alt_shift = Mods {
            alt: true,
            shift: true,
            ctrl: false,
        };
        assert_eq!(enc("b", alt_shift).unwrap(), b"\x1bB");
        assert_eq!(
            encode("b", Some("∫"), ALT, false).unwrap(),
            "\x1b∫".as_bytes()
        );
        assert_eq!(enc("enter", ALT).unwrap(), b"\x1b\r");
    }

    #[test]
    fn plain_text_goes_through_the_input_method() {
        assert_eq!(enc("a", NONE), None);
        assert_eq!(enc("a", SHIFT), None);
        assert_eq!(enc("space", NONE), None);
        assert_eq!(enc("é", NONE), None);
    }
}
