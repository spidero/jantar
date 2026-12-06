//! Keys to the bytes a terminal program expects (xterm conventions).
//!
//! The sequences follow xterm's ctlseqs and alacritty's `input/keyboard.rs`
//! (Apache-2.0): cursor keys as CSI or SS3 (application cursor mode), function and
//! editing keys as CSI n ~, modifiers as the parameter 1 + shift + 2·alt + 4·ctrl.

use alacritty_terminal::term::TermMode;
use smithay_client_toolkit::seat::keyboard::{Keysym, Modifiers};

/// xterm's modifier parameter; None without modifiers.
fn modifier_param(m: Modifiers) -> Option<u8> {
    let n = u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
    (n != 0).then_some(1 + n)
}

/// `ESC [ 1 ; m x`, or without modifiers `ESC [ x` (`ESC O x` in application mode).
fn cursor_key(x: u8, m: Modifiers, app: bool) -> Vec<u8> {
    match modifier_param(m) {
        Some(p) => format!("\x1b[1;{p}{}", x as char).into_bytes(),
        None if app => vec![0x1b, b'O', x],
        None => vec![0x1b, b'[', x],
    }
}

/// `ESC [ n ~` or `ESC [ n ; m ~`.
fn tilde_key(n: u8, m: Modifiers) -> Vec<u8> {
    match modifier_param(m) {
        Some(p) => format!("\x1b[{n};{p}~").into_bytes(),
        None => format!("\x1b[{n}~").into_bytes(),
    }
}

/// The bytes for a key press; None when the key sends nothing (a lone modifier).
pub fn encode(keysym: Keysym, text: Option<&str>, m: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    let app = mode.contains(TermMode::APP_CURSOR);
    let alt_prefix = |mut bytes: Vec<u8>| {
        if m.alt {
            bytes.insert(0, 0x1b);
        }
        bytes
    };
    let seq = match keysym {
        Keysym::Up | Keysym::KP_Up => cursor_key(b'A', m, app),
        Keysym::Down | Keysym::KP_Down => cursor_key(b'B', m, app),
        Keysym::Right | Keysym::KP_Right => cursor_key(b'C', m, app),
        Keysym::Left | Keysym::KP_Left => cursor_key(b'D', m, app),
        Keysym::Home | Keysym::KP_Home => cursor_key(b'H', m, app),
        Keysym::End | Keysym::KP_End => cursor_key(b'F', m, app),
        Keysym::Insert | Keysym::KP_Insert => tilde_key(2, m),
        Keysym::Delete | Keysym::KP_Delete => tilde_key(3, m),
        Keysym::Page_Up | Keysym::KP_Page_Up => tilde_key(5, m),
        Keysym::Page_Down | Keysym::KP_Page_Down => tilde_key(6, m),
        Keysym::F1 => cursor_key_ss3(b'P', m),
        Keysym::F2 => cursor_key_ss3(b'Q', m),
        Keysym::F3 => cursor_key_ss3(b'R', m),
        Keysym::F4 => cursor_key_ss3(b'S', m),
        Keysym::F5 => tilde_key(15, m),
        Keysym::F6 => tilde_key(17, m),
        Keysym::F7 => tilde_key(18, m),
        Keysym::F8 => tilde_key(19, m),
        Keysym::F9 => tilde_key(20, m),
        Keysym::F10 => tilde_key(21, m),
        Keysym::F11 => tilde_key(23, m),
        Keysym::F12 => tilde_key(24, m),
        Keysym::Return | Keysym::KP_Enter => alt_prefix(vec![b'\r']),
        Keysym::BackSpace => alt_prefix(vec![if m.ctrl { 0x08 } else { 0x7f }]),
        Keysym::Tab if !m.shift => alt_prefix(vec![b'\t']),
        Keysym::ISO_Left_Tab | Keysym::Tab => b"\x1b[Z".to_vec(),
        Keysym::Escape => alt_prefix(vec![0x1b]),
        Keysym::space if m.ctrl => alt_prefix(vec![0]),
        _ => {
            let text = text.filter(|t| !t.is_empty())?;
            alt_prefix(text.as_bytes().to_vec())
        }
    };
    Some(seq)
}

/// F1–F4: `ESC O x`, with modifiers `ESC [ 1 ; m x`.
fn cursor_key_ss3(x: u8, m: Modifiers) -> Vec<u8> {
    cursor_key(x, m, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(shift: bool, alt: bool, ctrl: bool) -> Modifiers {
        Modifiers {
            shift,
            alt,
            ctrl,
            ..Modifiers::default()
        }
    }

    #[test]
    fn keys_follow_xterm() {
        let none = Modifiers::default();
        let normal = TermMode::empty();
        let enc = |k, t, m, mode| encode(k, t, m, mode).unwrap_or_default();
        assert_eq!(enc(Keysym::Up, None, none, normal), b"\x1b[A");
        assert_eq!(enc(Keysym::Up, None, none, TermMode::APP_CURSOR), b"\x1bOA");
        assert_eq!(
            enc(Keysym::Right, None, mods(false, false, true), normal),
            b"\x1b[1;5C"
        );
        assert_eq!(enc(Keysym::F1, None, none, normal), b"\x1bOP");
        assert_eq!(
            enc(Keysym::F5, None, mods(true, false, false), normal),
            b"\x1b[15;2~"
        );
        assert_eq!(enc(Keysym::Delete, None, none, normal), b"\x1b[3~");
        assert_eq!(enc(Keysym::BackSpace, None, none, normal), b"\x7f");
        assert_eq!(
            enc(Keysym::Tab, None, mods(true, false, false), normal),
            b"\x1b[Z"
        );
        assert_eq!(
            enc(Keysym::a, Some("a"), mods(false, true, false), normal),
            b"\x1ba"
        );
        assert_eq!(
            enc(Keysym::c, Some("\x03"), mods(false, false, true), normal),
            b"\x03"
        );
        assert_eq!(encode(Keysym::Shift_L, None, none, normal), None);
    }
}
