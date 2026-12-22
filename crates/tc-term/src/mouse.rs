//! SGR mouse reporting.

use alacritty_terminal::term::TermMode;
use tc_types::{Button, Mods};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseKind {
    Press,
    Drag,
    Release,
}

pub fn wants_mouse(mode: TermMode) -> bool {
    mode.intersects(TermMode::MOUSE_MODE) && mode.contains(TermMode::SGR_MOUSE)
}

/// Button-event (1002) or any-event (1003) tracking: click-only apps (1000) get no drags.
pub fn wants_drag(mode: TermMode) -> bool {
    mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) && wants_mouse(mode)
}

/// `col`, `row` are 0-based.
pub fn sgr_button(kind: MouseKind, b: Button, col: u16, row: u16, mods: Mods) -> Vec<u8> {
    let code = match b {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
    } + 32 * (kind == MouseKind::Drag) as u8
        + 4 * mods.shift as u8
        + 8 * mods.alt as u8
        + 16 * mods.ctrl as u8;
    let fin = if kind == MouseKind::Release { 'm' } else { 'M' };
    format!("\x1b[<{code};{};{}{fin}", col + 1, row + 1).into_bytes()
}

/// Positive `lines` = wheel up (64), negative = down (65).
pub fn sgr_wheel(lines: i32, col: u16, row: u16) -> Vec<u8> {
    let code = if lines > 0 { 64 } else { 65 };
    format!("\x1b[<{code};{};{}M", col + 1, row + 1)
        .repeat(lines.unsigned_abs() as usize)
        .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sgr_encoding() {
        assert_eq!(
            sgr_button(MouseKind::Press, Button::Left, 0, 0, Mods::default()),
            b"\x1b[<0;1;1M"
        );
        assert_eq!(
            sgr_button(MouseKind::Release, Button::Left, 9, 4, Mods::default()),
            b"\x1b[<0;10;5m"
        );
        assert_eq!(
            sgr_button(MouseKind::Drag, Button::Left, 2, 3, Mods::default()),
            b"\x1b[<32;3;4M"
        );
        assert_eq!(sgr_wheel(2, 0, 0), b"\x1b[<64;1;1M\x1b[<64;1;1M");
        assert_eq!(sgr_wheel(-1, 4, 4), b"\x1b[<65;5;5M");
        assert!(wants_mouse(
            TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE
        ));
        assert!(!wants_mouse(TermMode::SGR_MOUSE));
    }

    #[test]
    fn click_only_mode_does_not_want_drags() {
        let click = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert!(wants_mouse(click));
        assert!(!wants_drag(click));
        let drag = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        assert!(wants_mouse(drag));
        assert!(wants_drag(drag));
        assert!(wants_drag(TermMode::MOUSE_MOTION | TermMode::SGR_MOUSE));
        assert!(!wants_drag(TermMode::MOUSE_DRAG));
    }
}
