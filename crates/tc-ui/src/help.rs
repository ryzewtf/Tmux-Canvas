//! The shortcuts window: opened by the bottom-left "?" button or the app modifier + `/`.

use tc_types::{DrawCmd, Rect, Vec2};

use crate::input::{Hit, UiInput};
use crate::overlay::{est_w, modal_card, modal_rect, shape, text, text_mid};

const W: f32 = 680.0;
const PAD: f32 = 24.0;
const TITLE_H: f32 = 52.0;
const SECTION_H: f32 = 28.0;
const ROW_H: f32 = 22.0;
pub(crate) const ROW_SIZE: f32 = 13.0;
/// x of the action column, from the card's left.
const ACTION_X: f32 = 300.0;
const CLOSE: f32 = 28.0;
const BUTTON: f32 = 32.0;
const BUTTON_MARGIN: f32 = 16.0;

/// Sections of (keys, what they do). `m` = the app modifier's label, e.g. "Ctrl+Alt".
pub fn shortcuts(m: &str) -> Vec<(&'static str, Vec<(String, &'static str)>)> {
    let k = |s: &str| format!("{m}+{s}");
    vec![
        (
            "Keyboard",
            vec![
                (k("Arrows"), "Move focus to the neighbouring tile"),
                (k("Enter"), "Zoom to the focused tile, or back out"),
                (k("W"), "Next agent that needs you (opens its pane)"),
                (k("N"), "New session"),
                (k("F"), "Fit the current host; again for everything"),
                (k("B"), "Show or hide the dock"),
                (k("R"), "Rename the focused session"),
                (k("K"), "Kill the selected sessions, or the focused one"),
                (k("A"), "Select every tile; again to clear"),
                (k("/"), "Show these shortcuts"),
                (k("P"), "Jump to a session by name"),
                (k("M"), "Menu for the focused tile"),
                (k("Shift+F"), "Full screen on / off"),
                (format!("{m}+Shift+= / {m}+Shift+-"), "Zoom canvas in / out"),
                (
                    format!("{m}+= / {m}+- / {m}+0"),
                    "Text size bigger / smaller / reset",
                ),
                ("Ctrl+Shift+C / V".into(), "Copy / paste"),
            ],
        ),
        (
            "Mouse",
            vec![
                ("Drag empty canvas".into(), "Select tiles"),
                (
                    "Drag a title bar".into(),
                    "Move a tile, or the whole selection",
                ),
                ("Drag a tile's corner".into(), "Resize"),
                ("Double-click a card".into(), "Zoom to that tile"),
                (
                    "Right-click".into(),
                    "Menu; on a selected tile, kill the selection",
                ),
                ("Scroll".into(), "Scroll the focused tile; pan elsewhere"),
                ("Ctrl+Scroll / pinch".into(), "Zoom at the pointer"),
                ("Middle-drag".into(), "Pan"),
                ("Middle-click on a terminal".into(), "Paste the selection"),
                (
                    "Shift+drag on a terminal".into(),
                    "Select text even when the app uses the mouse",
                ),
                ("× on a tile".into(), "Hide it (K kills)"),
                (
                    "Clicking a window tab".into(),
                    "Also switches that window in your other terminals",
                ),
                ("Esc".into(), "Cancel a drag, close menus and dialogs"),
                (
                    "Enter / Esc / ↑ ↓".into(),
                    "Confirm, cancel, move in dialogs and pickers",
                ),
            ],
        ),
    ]
}

/// The "?" button: bottom-left, or just above a dock wide enough to reach under it.
pub fn button_rect(i: &UiInput) -> Rect {
    let mut bottom = i.viewport.y - BUTTON_MARGIN;
    if let Some(d) = crate::dock::dock_rect(i)
        && d.x < BUTTON_MARGIN + BUTTON
    {
        bottom = bottom.min(d.y - BUTTON_MARGIN / 2.0);
    }
    Rect::new(BUTTON_MARGIN, bottom - BUTTON, BUTTON, BUTTON)
}

/// Translucent over the canvas, solid under the pointer.
pub(crate) fn build_button(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let t = i.theme;
    let r = button_rect(i);
    let (alpha, c) = if *i.hover == Hit::HelpButton {
        (1.0, t.text)
    } else {
        (0.55, t.muted)
    };
    let fill = t.surface.alpha(alpha);
    out.push(shape(r, r.w / 2.0, fill, t.edge.alpha(alpha), 1.0));
    let x = r.x + (r.w - est_w("?", 14.0)) * 0.5;
    out.push(text_mid(x, r.center().y, "?", 14.0, 500, c, None));
}

pub(crate) fn hit_button(i: &UiInput, p: Vec2) -> Option<Hit> {
    button_rect(i).contains(p).then_some(Hit::HelpButton)
}

pub(crate) fn card_rect(i: &UiInput) -> Rect {
    let rows: usize = shortcuts(i.modifier_label)
        .iter()
        .map(|(_, r)| r.len())
        .sum();
    let n = shortcuts(i.modifier_label).len();
    let h = TITLE_H + n as f32 * SECTION_H + rows as f32 * ROW_H + PAD;
    modal_rect(i, W, h)
}

fn close_rect(card: Rect) -> Rect {
    Rect::new(card.right() - 12.0 - CLOSE, card.y + 12.0, CLOSE, CLOSE)
}

pub(crate) fn build(i: &UiInput, out: &mut Vec<DrawCmd>) {
    if !i.overlays.help {
        return;
    }
    let t = i.theme;
    let c = card_rect(i);
    let card = modal_card(i, out, c.w, c.h);
    out.push(text(
        Vec2::new(card.x + PAD, card.y + PAD - 4.0),
        "Shortcuts",
        16.0,
        600,
        t.text,
        None,
    ));
    let x = close_rect(card);
    let lit = *i.hover == Hit::HelpClose;
    out.push(text_mid(
        x.x + (x.w - est_w("×", 18.0)) * 0.5,
        x.center().y,
        "×",
        18.0,
        400,
        if lit { t.text } else { t.muted },
        None,
    ));
    let mut y = card.y + TITLE_H;
    for (section, rows) in shortcuts(i.modifier_label) {
        out.push(text_mid(
            card.x + PAD,
            y + SECTION_H * 0.55,
            section,
            13.0,
            600,
            t.muted,
            None,
        ));
        y += SECTION_H;
        for (keys, what) in rows {
            let cy = y + ROW_H * 0.5;
            out.push(text_mid(
                card.x + PAD,
                cy,
                &keys,
                ROW_SIZE,
                500,
                t.text,
                Some(ACTION_X - PAD - 8.0),
            ));
            out.push(text_mid(
                card.x + ACTION_X,
                cy,
                what,
                ROW_SIZE,
                400,
                t.muted,
                Some(card.w - ACTION_X - PAD),
            ));
            y += ROW_H;
        }
    }
}

/// Modal while open: the × and the scrim close it; the card itself takes clicks.
pub(crate) fn hit(i: &UiInput, p: Vec2) -> Option<Hit> {
    if !i.overlays.help {
        return None;
    }
    let card = card_rect(i);
    Some(if close_rect(card).contains(p) || !card.contains(p) {
        Hit::HelpClose
    } else {
        Hit::HelpBlank
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Hit;
    use crate::overlay::fixture::{Fx, find_text, on};
    use crate::overlay::hit_overlays;
    use tc_types::Vec2;

    #[test]
    fn shortcuts_name_every_app_key() {
        let all: Vec<String> = shortcuts("Ctrl+Alt")
            .into_iter()
            .flat_map(|(_, rows)| rows.into_iter().map(|(k, _)| k))
            .collect();
        for k in [
            "Ctrl+Alt+Arrows",
            "Ctrl+Alt+Enter",
            "Ctrl+Alt+W",
            "Ctrl+Alt+N",
            "Ctrl+Alt+F",
            "Ctrl+Alt+B",
            "Ctrl+Alt+R",
            "Ctrl+Alt+K",
            "Ctrl+Alt+A",
            "Ctrl+Alt+/",
            "Ctrl+Alt+P",
            "Ctrl+Alt+M",
            "Ctrl+Alt+Shift+F",
            "Ctrl+Alt+Shift+= / Ctrl+Alt+Shift+-",
            "Ctrl+Alt+= / Ctrl+Alt+- / Ctrl+Alt+0",
            "Ctrl+Shift+C / V",
            "Scroll",
            "Ctrl+Scroll / pinch",
            "Middle-drag",
            "Middle-click on a terminal",
            "Shift+drag on a terminal",
            "Drag a tile's corner",
            "Esc",
            "Enter / Esc / ↑ ↓",
            "Double-click a card",
            "× on a tile",
            "Clicking a window tab",
        ] {
            assert!(all.iter().any(|a| a == k), "{k} missing from {all:?}");
        }
        for gone in ["F11", "Ctrl + + / - / 0", "Ctrl+Alt+Shift+B"] {
            assert!(!all.iter().any(|a| a == gone), "{gone} should be gone");
        }
    }

    #[test]
    fn button_sits_bottom_left_and_clears_a_wide_dock() {
        let mut fx = Fx::new();
        let i = fx.input();
        let r = button_rect(&i);
        assert_eq!((r.x, r.bottom()), (16.0, i.viewport.y - 16.0));
        assert_eq!(hit_overlays(&i, r.center()), Some(Hit::HelpButton));
        let q = find_text(&fx.draw(), "?").clone();
        assert!(r.contains(on(&q)));

        fx.overlays.dock_open = 1.0;
        let mut i = fx.input();
        i.viewport.x = 360.0; // the panels reach under the button
        let d = crate::dock::dock_rect(&i).unwrap();
        let r = button_rect(&i);
        assert!(r.bottom() <= d.y, "{r:?} under {d:?}");
    }

    #[test]
    fn help_window_draws_and_closes_on_the_scrim() {
        let mut fx = Fx::new();
        fx.overlays.help = true;
        let cmds = fx.draw();
        find_text(&cmds, "Shortcuts");
        let k = find_text(&cmds, "Ctrl+Alt+K");
        let i = fx.input();
        assert_eq!(
            hit_overlays(&i, on(k)),
            Some(Hit::HelpBlank),
            "inside the card"
        );
        assert_eq!(
            hit_overlays(&i, Vec2::new(3.0, 3.0)),
            Some(Hit::HelpClose),
            "the scrim"
        );
        let x = find_text(&cmds, "×");
        assert_eq!(hit_overlays(&i, on(x)), Some(Hit::HelpClose));
        // Every row fits inside the card.
        let card = card_rect(&i);
        for c in &cmds {
            if let tc_types::DrawCmd::Text(t) = c
                && t.size == ROW_SIZE
            {
                assert!(
                    card.contains(Vec2::new(t.pos.x, t.pos.y)),
                    "{t:?} outside {card:?}"
                );
            }
        }
    }
}
