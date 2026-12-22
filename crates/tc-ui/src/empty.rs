//! Empty-state copy, centered on the screen.

use tc_types::{DrawCmd, HookState, HostState, Rect, Vec2};

use crate::input::UiInput;
use crate::world::{est_w, shape, text};

const GAP: f32 = 10.0;
const WRAP: f32 = 420.0;

/// Greedy word wrap by estimated width.
fn wrap(s: &str, size: f32, max: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for w in s.split(' ') {
        match lines.last_mut() {
            Some(l) if est_w(&format!("{l} {w}"), size) <= max => {
                l.push(' ');
                l.push_str(w);
            }
            _ => lines.push(w.to_string()),
        }
    }
    lines
}

/// One run of the hint line: plain text or a kbd chip.
fn hint_parts(m: &str) -> [(String, bool); 4] {
    [
        ("Press".into(), false),
        (format!("{m}+N"), true),
        ("to start one.".into(), false),
        (format!("{m}+/"), true),
    ]
}

pub(crate) fn build(i: &UiInput, out: &mut Vec<DrawCmd>) {
    if !i.frames.is_empty() {
        return;
    }
    let t = i.theme;
    let title = if i.hosts.iter().any(|h| h.state == HostState::Probing) {
        "Looking for tmux sessions…"
    } else {
        "No tmux sessions found."
    };
    let missing = i
        .hosts
        .iter()
        .any(|h| h.state == HostState::Online && i.hooks.get(&h.id) == Some(&HookState::Missing));
    let note = if missing {
        wrap(
            "Tiles stay grey until the status hook is installed — use the button on each \
             host's frame.",
            13.0,
            WRAP,
        )
    } else {
        vec![]
    };
    const HINT_H: f32 = 22.0;
    let total = 18.0 * 1.2
        + GAP
        + HINT_H
        + if note.is_empty() {
            0.0
        } else {
            GAP * 2.0 + note.len() as f32 * 20.0
        };
    let (left, width) = (0.0, i.viewport.x);
    let cx = left + width / 2.0;
    let mut y = (i.viewport.y - total) / 2.0;
    out.push(text(
        Vec2::new(cx - est_w(title, 18.0) / 2.0, y),
        title,
        18.0,
        600,
        t.text,
        Some(width),
    ));
    y += 18.0 * 1.2 + GAP;
    // Hint line: "Press [kbd] to start one. [kbd] shows all shortcuts."
    let tail = "shows all shortcuts.";
    let parts = hint_parts(i.modifier_label);
    let space = est_w(" ", 14.0);
    let chip_w = |s: &str| est_w(s, 12.0) + 12.0;
    let w_of = |(s, kbd): &(String, bool)| if *kbd { chip_w(s) } else { est_w(s, 14.0) };
    let line_w = parts.iter().map(w_of).sum::<f32>() + est_w(tail, 14.0) + 4.0 * space;
    let mut x = cx - line_w / 2.0;
    let ty = y + (HINT_H - 14.0 * 1.2) / 2.0;
    let mut put = |x: &mut f32, s: &str, kbd: bool| {
        if kbd {
            let w = chip_w(s);
            let r = Rect::new(*x, y + (HINT_H - 18.4) / 2.0, w, 18.4);
            out.push(shape(r, 4.0, t.raised, t.edge, 1.0));
            out.push(text(
                Vec2::new(*x + 6.0, r.y + 2.0),
                s,
                12.0,
                500,
                t.text,
                Some(w - 12.0),
            ));
            *x += w + space;
        } else {
            let w = est_w(s, 14.0);
            out.push(text(Vec2::new(*x, ty), s, 14.0, 400, t.muted, Some(w)));
            *x += w + space;
        }
    };
    for (s, kbd) in &parts {
        put(&mut x, s, *kbd);
    }
    put(&mut x, tail, false);
    y += HINT_H + GAP * 2.0;
    for l in &note {
        out.push(text(
            Vec2::new(cx - est_w(l, 13.0) / 2.0, y),
            l,
            13.0,
            400,
            t.muted,
            Some(WRAP),
        ));
        y += 20.0;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::overlay::fixture::{Fx, find_text};
    use crate::world::tests::texts;

    fn lines(fx: &Fx) -> Vec<String> {
        let mut out = Vec::new();
        build(&fx.input(), &mut out);
        texts(&out).map(|t| t.text.clone()).collect()
    }

    #[test]
    fn empty_state_mentions_the_hook() {
        let mut fx = Fx::new();
        fx.frames.clear();
        fx.tiles.clear();
        let l = lines(&fx);
        assert!(!l.iter().any(|s| s.contains("status hook")), "{l:?}");
        assert!(l.contains(&"Ctrl+Alt+/".to_string()));
        assert!(l.contains(&"shows all shortcuts.".to_string()));
        fx.hooks = HashMap::from([(0, HookState::Missing)]);
        let l = lines(&fx);
        assert!(l.iter().any(|s| s.contains("status hook")), "{l:?}");
        // Missing on an offline host (2 = "web") says nothing: the button lives on online frames.
        fx.hooks = HashMap::from([(2, HookState::Missing)]);
        assert!(!lines(&fx).iter().any(|s| s.contains("status hook")));
    }

    #[test]
    fn empty_state_copy_and_kbd_chips() {
        let mut fx = Fx::new();
        fx.frames.clear();
        let mut out = Vec::new();
        build(&fx.input(), &mut out);
        let t = find_text(&out, "No tmux sessions found.");
        assert_eq!((t.size, t.weight), (18.0, 600));
        let kbd = find_text(&out, "Ctrl+Alt+N");
        let chip = out.iter().any(|c| matches!(c, DrawCmd::Shape(s)
            if s.fill == fx.theme.raised && s.rect.contains(Vec2::new(kbd.pos.x + 1.0, kbd.pos.y + 1.0))));
        assert!(chip);
    }
}
