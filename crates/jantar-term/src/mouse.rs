//! Mouse reports for programs that ask for the mouse (vim, mc, htop, tmux…), and how
//! pasted text is wrapped.

use alacritty_terminal::term::TermMode;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Press,
    Release,
    /// Motion with `Button` held (or no button: `None` in `report`).
    Motion,
}

/// Modifier bits of the report: shift 4, alt 8, ctrl 16.
pub fn modifier_bits(shift: bool, alt: bool, ctrl: bool) -> u8 {
    4 * u8::from(shift) + 8 * u8::from(alt) + 16 * u8::from(ctrl)
}

/// The report for a mouse event at cell (`col`, `row`) (0-based), or None when the
/// program did not ask for this kind of event.
pub fn report(
    mode: TermMode,
    button: Option<Button>,
    action: Action,
    col: usize,
    row: usize,
    mods: u8,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let motion = action == Action::Motion;
    if motion {
        let wanted = mode.contains(TermMode::MOUSE_MOTION)
            || (mode.contains(TermMode::MOUSE_DRAG) && button.is_some());
        if !wanted {
            return None;
        }
    }
    let wheel = matches!(button, Some(Button::WheelUp | Button::WheelDown));
    if wheel && action == Action::Release {
        return None;
    }
    let mut code: u8 = match button {
        Some(Button::Left) => 0,
        Some(Button::Middle) => 1,
        Some(Button::Right) => 2,
        Some(Button::WheelUp) => 64,
        Some(Button::WheelDown) => 65,
        None => 3,
    };
    code += mods;
    if motion {
        code += 32;
    }
    let (x, y) = (col + 1, row + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if action == Action::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    // The old encoding: release is button 3, coordinates as one byte (or UTF-8).
    if action == Action::Release {
        code = 3 + mods;
    }
    let mut out = vec![0x1b, b'[', b'M', 32 + code];
    for v in [x, y] {
        if mode.contains(TermMode::UTF8_MOUSE) {
            let c = char::from_u32(32 + v as u32).filter(|_| v < 2015)?;
            let mut buf = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        } else {
            // Positions past 223 cannot be sent.
            out.push(u8::try_from(32 + v).ok()?);
        }
    }
    Some(out)
}

/// Text to send for a paste: wrapped in bracketed-paste marks when the program asked
/// for them (with the marks' own escape removed from the text, so a paste cannot end the
/// bracket early), otherwise with newlines as Enter.
pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let clean: String = text.chars().filter(|&c| c != '\x1b').collect();
        let mut out = b"\x1b[200~".to_vec();
        out.extend_from_slice(clean.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_follow_the_mode() {
        let click = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(
            report(TermMode::empty(), Some(Button::Left), Action::Press, 0, 0, 0),
            None
        );
        assert_eq!(
            report(click, Some(Button::Left), Action::Press, 0, 0, 0).unwrap_or_default(),
            b"\x1b[M\x20\x21\x21"
        );
        assert_eq!(
            report(click, Some(Button::Left), Action::Release, 2, 3, 0).unwrap_or_default(),
            b"\x1b[M\x23\x23\x24"
        );
        // Motion only when asked for.
        assert_eq!(report(click, Some(Button::Left), Action::Motion, 1, 1, 0), None);
        let sgr = click | TermMode::SGR_MOUSE | TermMode::MOUSE_DRAG;
        assert_eq!(
            report(sgr, Some(Button::Left), Action::Motion, 4, 5, 0).unwrap_or_default(),
            b"\x1b[<32;5;6M"
        );
        assert_eq!(
            report(sgr, Some(Button::Right), Action::Release, 0, 0, 0).unwrap_or_default(),
            b"\x1b[<2;1;1m"
        );
        assert_eq!(
            report(
                sgr,
                Some(Button::WheelDown),
                Action::Press,
                9,
                0,
                modifier_bits(false, false, true)
            )
            .unwrap_or_default(),
            b"\x1b[<81;10;1M"
        );
        // Too far for the one-byte encoding.
        assert_eq!(report(click, Some(Button::Left), Action::Press, 300, 0, 0), None);
    }

    #[test]
    fn pastes_are_bracketed_or_get_enters() {
        assert_eq!(paste("a\nb", TermMode::empty()), b"a\rb");
        assert_eq!(paste("a\r\nb", TermMode::empty()), b"a\rb");
        assert_eq!(
            paste("x\x1b[201~y", TermMode::BRACKETED_PASTE),
            b"\x1b[200~x[201~y\x1b[201~"
        );
    }
}
