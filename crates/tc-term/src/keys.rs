//! xterm key and paste encoding.

use alacritty_terminal::term::TermMode;
use tc_types::Mods;
use winit::keyboard::{Key, NamedKey};

/// xterm encoding; modifier parameter `m = 1 + shift + 2·alt + 4·ctrl`.
///
/// `base`: the key without modifiers; Ctrl encodes from it when the typed key is non-ASCII.
/// `numpad`: the key came from the keypad (SS3 application keypad codes under `APP_KEYPAD`).
pub fn encode_key(
    key: &Key,
    base: Option<char>,
    text: Option<&str>,
    mods: Mods,
    mode: TermMode,
    numpad: bool,
) -> Option<Vec<u8>> {
    if numpad && mode.contains(TermMode::APP_KEYPAD) {
        let ss3 = match key {
            Key::Named(NamedKey::Enter) => Some('M'),
            Key::Character(c) if c.chars().count() == 1 => match c.chars().next()? {
                d @ '0'..='9' => Some((b'p' + (d as u8 - b'0')) as char),
                '+' => Some('k'),
                '-' => Some('m'),
                '*' => Some('j'),
                '/' => Some('o'),
                '.' => Some('n'),
                _ => None,
            },
            _ => None,
        };
        if let Some(c) = ss3 {
            return Some(format!("\x1bO{c}").into_bytes());
        }
    }
    let m = 1 + mods.shift as u8 + 2 * mods.alt as u8 + 4 * mods.ctrl as u8;
    let app = mode.contains(TermMode::APP_CURSOR);
    // `ESC[1;mX` with modifiers, else `ESC[X` (or `ESCOX` when `ss3`).
    let letter = |c: char, ss3: bool| match (m > 1, ss3) {
        (true, _) => format!("\x1b[1;{m}{c}"),
        (false, true) => format!("\x1bO{c}"),
        (false, false) => format!("\x1b[{c}"),
    };
    let tilde = |n: u8| {
        if m > 1 {
            format!("\x1b[{n};{m}~")
        } else {
            format!("\x1b[{n}~")
        }
    };
    let alt = |b: Vec<u8>| {
        if mods.alt {
            [b"\x1b".to_vec(), b].concat()
        } else {
            b
        }
    };
    let named = match key {
        Key::Named(k) => k,
        Key::Character(c) => {
            let ch = c.chars().next()?;
            // Non-ASCII layouts (Cyrillic `с`) fall back to the base key for Ctrl.
            let ch = match base {
                Some(b) if !ch.is_ascii() => b,
                _ => ch,
            };
            let bytes = match (mods.ctrl, ch.to_ascii_lowercase()) {
                (true, l @ 'a'..='z') => vec![l as u8 - b'a' + 1],
                (true, '@' | '2' | ' ') => vec![0],
                (true, '[' | '3') => vec![0x1b],
                (true, '\\' | '4') => vec![0x1c],
                (true, ']' | '5') => vec![0x1d],
                (true, '^' | '6') => vec![0x1e],
                (true, '_' | '/' | '7') => vec![0x1f],
                (true, '8' | '?') => vec![0x7f],
                _ => text.unwrap_or(c).as_bytes().to_vec(),
            };
            return Some(alt(bytes));
        }
        _ => return text.map(|t| alt(t.as_bytes().to_vec())),
    };
    let s = match named {
        NamedKey::ArrowUp => letter('A', app),
        NamedKey::ArrowDown => letter('B', app),
        NamedKey::ArrowRight => letter('C', app),
        NamedKey::ArrowLeft => letter('D', app),
        NamedKey::Home => letter('H', app),
        NamedKey::End => letter('F', app),
        NamedKey::F1 => letter('P', true),
        NamedKey::F2 => letter('Q', true),
        NamedKey::F3 => letter('R', true),
        NamedKey::F4 => letter('S', true),
        NamedKey::Insert => tilde(2),
        NamedKey::Delete => tilde(3),
        NamedKey::PageUp => tilde(5),
        NamedKey::PageDown => tilde(6),
        NamedKey::F5 => tilde(15),
        NamedKey::F6 => tilde(17),
        NamedKey::F7 => tilde(18),
        NamedKey::F8 => tilde(19),
        NamedKey::F9 => tilde(20),
        NamedKey::F10 => tilde(21),
        NamedKey::F11 => tilde(23),
        NamedKey::F12 => tilde(24),
        NamedKey::Tab if mods.shift => "\x1b[Z".into(),
        NamedKey::Tab => return Some(alt(b"\t".to_vec())),
        // Claude Code reads ESC CR as a newline.
        NamedKey::Enter if mods.shift => return Some(b"\x1b\r".to_vec()),
        NamedKey::Enter => return Some(alt(b"\r".to_vec())),
        NamedKey::Escape => return Some(alt(b"\x1b".to_vec())),
        NamedKey::Backspace => return Some(alt(vec![if mods.ctrl { 0x08 } else { 0x7f }])),
        NamedKey::Space => return Some(alt(if mods.ctrl { vec![0] } else { b" ".to_vec() })),
        _ => return text.map(|t| alt(t.as_bytes().to_vec())),
    };
    Some(s.into_bytes())
}

/// Strips ESC and C1 controls, turns `\r\n` / `\n` into `\r`, and brackets the paste when the
/// app asked for it.
pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    let body = text
        .replace(
            |c: char| c == '\x1b' || ('\u{80}'..='\u{9f}').contains(&c),
            "",
        )
        .replace("\r\n", "\r")
        .replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{body}\x1b[201~").into_bytes()
    } else {
        body.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::NamedKey;

    #[test]
    fn arrows_respect_app_cursor_and_mods() {
        let up = Key::Named(NamedKey::ArrowUp);
        assert_eq!(
            encode_key(&up, None, None, Mods::default(), TermMode::empty(), false).unwrap(),
            b"\x1b[A"
        );
        assert_eq!(
            encode_key(
                &up,
                None,
                None,
                Mods::default(),
                TermMode::APP_CURSOR,
                false
            )
            .unwrap(),
            b"\x1bOA"
        );
        assert_eq!(
            encode_key(
                &up,
                None,
                None,
                Mods {
                    ctrl: true,
                    ..Default::default()
                },
                TermMode::empty(),
                false
            )
            .unwrap(),
            b"\x1b[1;5A"
        );
    }

    #[test]
    fn control_and_alt_chars() {
        let c = Key::Character("c".into());
        let ctrl = Mods {
            ctrl: true,
            ..Default::default()
        };
        assert_eq!(
            encode_key(&c, None, Some("c"), ctrl, TermMode::empty(), false).unwrap(),
            [0x03]
        );
        let alt = Mods {
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            encode_key(
                &Key::Character("x".into()),
                None,
                Some("x"),
                alt,
                TermMode::empty(),
                false
            )
            .unwrap(),
            b"\x1bx"
        );
        assert_eq!(
            encode_key(
                &Key::Named(NamedKey::Tab),
                None,
                None,
                Mods {
                    shift: true,
                    ..Default::default()
                },
                TermMode::empty(),
                false
            )
            .unwrap(),
            b"\x1b[Z"
        );
        assert_eq!(
            encode_key(
                &Key::Named(NamedKey::F5),
                None,
                None,
                Mods::default(),
                TermMode::empty(),
                false
            )
            .unwrap(),
            b"\x1b[15~"
        );
    }

    #[test]
    fn paste_is_bracketed_and_sanitized() {
        assert_eq!(
            encode_paste("a\x1b[31mb\nc", TermMode::BRACKETED_PASTE),
            b"\x1b[200~a[31mb\rc\x1b[201~"
        );
        assert_eq!(encode_paste("x\r\ny", TermMode::empty()), b"x\ry");
    }

    const CTRL: Mods = Mods {
        ctrl: true,
        shift: false,
        alt: false,
        logo: false,
    };

    #[test]
    fn ctrl_letter_uses_base_key_on_cyrillic() {
        let key = Key::Character("с".into());
        let out = encode_key(&key, Some('c'), Some("с"), CTRL, TermMode::empty(), false);
        assert_eq!(out, Some(vec![0x03]));
    }

    #[test]
    fn ctrl_digits_send_legacy_bytes() {
        for (d, b) in [("2", 0x00), ("3", 0x1b), ("7", 0x1f), ("8", 0x7f)] {
            let key = Key::Character(d.into());
            let out = encode_key(
                &key,
                d.chars().next(),
                Some(d),
                CTRL,
                TermMode::empty(),
                false,
            );
            assert_eq!(out, Some(vec![b]), "ctrl+{d}");
        }
        let q = Key::Character("?".into());
        assert_eq!(
            encode_key(&q, Some('/'), Some("?"), CTRL, TermMode::empty(), false),
            Some(vec![0x7f])
        );
    }

    #[test]
    fn shift_enter_sends_esc_cr() {
        let enter = Key::Named(NamedKey::Enter);
        let shift = Mods {
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            encode_key(&enter, None, None, shift, TermMode::empty(), false),
            Some(b"\x1b\r".to_vec())
        );
        assert_eq!(
            encode_key(&enter, None, None, CTRL, TermMode::empty(), false),
            Some(b"\r".to_vec())
        );
    }

    #[test]
    fn app_keypad_enter() {
        let enter = Key::Named(NamedKey::Enter);
        let none = Mods::default();
        let app = TermMode::APP_KEYPAD;
        assert_eq!(
            encode_key(&enter, None, None, none, app, true),
            Some(b"\x1bOM".to_vec())
        );
        // Main Enter, or keypad without APP_KEYPAD, stays CR.
        assert_eq!(
            encode_key(&enter, None, None, none, app, false),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            encode_key(&enter, None, None, none, TermMode::empty(), true),
            Some(b"\r".to_vec())
        );
        for (k, out) in [
            ("0", "p"),
            ("5", "u"),
            ("9", "y"),
            ("+", "k"),
            ("-", "m"),
            ("*", "j"),
            ("/", "o"),
            (".", "n"),
        ] {
            let key = Key::Character(k.into());
            assert_eq!(
                encode_key(&key, None, Some(k), none, app, true),
                Some(format!("\x1bO{out}").into_bytes()),
                "keypad {k}"
            );
            assert_eq!(
                encode_key(&key, None, Some(k), none, TermMode::empty(), true),
                Some(k.as_bytes().to_vec())
            );
        }
    }

    #[test]
    fn paste_strips_c1_controls() {
        let out = encode_paste("a\u{9b}31mb", TermMode::empty());
        assert_eq!(out, b"a31mb");
    }
}
