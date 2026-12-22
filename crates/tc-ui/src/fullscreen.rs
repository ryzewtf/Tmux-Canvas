//! Full screen: one tile's terminal fills the window, like a plain terminal; no canvas,
//! dock or chrome. An "Exit full screen" button shows near the top-right corner.

use tc_layout::letterbox;
use tc_types::{DrawCmd, Rect, Vec2};

use crate::input::{Hit, UiInput};
use crate::overlay::{est_w, shape, text_mid};
use crate::world::CLEAR;

const EXIT_W: f32 = 150.0;
const EXIT_H: f32 = 30.0;
const MARGIN: f32 = 14.0;
/// Logical px around the button where the pointer reveals it.
const REVEAL: f32 = 70.0;

/// The full-screen terminal's screen rect: the window, letterboxed to the tile's grid.
pub fn rect(i: &UiInput) -> Option<Rect> {
    let k = i.fullscreen?;
    let (cols, rows) = i
        .anim
        .get(k)
        .and_then(|a| a.grid)
        .or_else(|| crate::world::session(i, k).map(|s| (s.cols, s.rows)))
        .unwrap_or((0, 0));
    let vp = Rect::new(0.0, 0.0, i.viewport.x, i.viewport.y);
    Some(letterbox(vp, cols, rows, i.cell_aspect))
}

pub fn exit_rect(i: &UiInput) -> Rect {
    Rect::new(i.viewport.x - MARGIN - EXIT_W, MARGIN, EXIT_W, EXIT_H)
}

/// The top-right area where the pointer shows the exit button.
pub fn reveal_zone(viewport: Vec2) -> Rect {
    let x = viewport.x - MARGIN - EXIT_W - REVEAL;
    Rect::new(x, 0.0, viewport.x - x, MARGIN + EXIT_H + REVEAL)
}

pub(crate) fn build(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let (Some(k), Some(r)) = (i.fullscreen, rect(i)) else {
        return;
    };
    let t = i.theme;
    out.push(shape(
        Rect::new(0.0, 0.0, i.viewport.x, i.viewport.y),
        0.0,
        t.void,
        CLEAR,
        0.0,
    ));
    out.push(DrawCmd::Terminal {
        key: k.clone(),
        rect: r,
        alpha: 1.0,
    });
    if i.fs_exit {
        let b = exit_rect(i);
        let lit = *i.hover == Hit::ExitFullscreen;
        out.push(shape(
            b,
            8.0,
            t.surface.alpha(0.92),
            if lit { t.muted } else { t.line },
            1.0,
        ));
        let label = "Exit full screen";
        let x = b.x + (b.w - est_w(label, 12.0)) * 0.5;
        out.push(text_mid(
            x,
            b.center().y,
            label,
            12.0,
            500,
            if lit { t.text } else { t.muted },
            None,
        ));
    }
}

/// While full screen: the exit button (when shown), else the terminal, everywhere.
pub(crate) fn hit(i: &UiInput, p: Vec2) -> Option<Hit> {
    let k = i.fullscreen?;
    if i.fs_exit && exit_rect(i).contains(p) {
        return Some(Hit::ExitFullscreen);
    }
    Some(Hit::FullscreenTerm(k.clone(), p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Hit;
    use crate::world::tests::{Fx, key};
    use tc_types::{DrawCmd, Vec2};

    fn terminals(s: &tc_types::Scene) -> Vec<(tc_types::SessionKey, tc_types::Rect)> {
        s.world
            .iter()
            .chain(&s.screen)
            .filter_map(|c| match c {
                DrawCmd::Terminal { key, rect, .. } => Some((key.clone(), *rect)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn full_screen_draws_only_that_terminal_filling_the_window() {
        let mut fx = Fx::new();
        fx.fullscreen = Some(key(2));
        fx.anim.entry(key(2)).or_default().grid = Some((200, 62));
        let i = fx.input();
        let s = crate::build_scene(&i);
        let t = terminals(&s);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].0, key(2));
        let r = t[0].1;
        // 200 cols × 0.5 aspect / 62 rows ≈ the 1600×1000 window's shape: nearly all of it.
        assert!(
            r.w > 1580.0 && r.h > 960.0 && r.x >= 0.0 && r.y >= 0.0,
            "{r:?}"
        );
        assert!(
            r.right() <= 1600.0 + 0.01 && r.bottom() <= 1000.0 + 0.01,
            "{r:?}"
        );
        // No canvas: no frames, tile chrome or dock text.
        let texts: Vec<&str> = s
            .world
            .iter()
            .chain(&s.screen)
            .filter_map(|c| match c {
                DrawCmd::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            !texts.contains(&"devbox") && !texts.contains(&"api"),
            "{texts:?}"
        );
        assert!(
            !texts.contains(&"Exit full screen"),
            "hidden until the pointer is near"
        );
        // The whole window is the terminal.
        let p = Vec2::new(800.0, 500.0);
        assert_eq!(crate::hit_test(&i, p), Hit::FullscreenTerm(key(2), p));
    }

    #[test]
    fn exit_button_shows_near_the_top_right_and_is_hit() {
        let mut fx = Fx::new();
        fx.fullscreen = Some(key(2));
        fx.fs_exit = true;
        let i = fx.input();
        let s = crate::build_scene(&i);
        let b = exit_rect(&i);
        assert!(b.right() <= 1600.0 && b.y < 60.0 && b.x > 1200.0, "{b:?}");
        assert!(
            s.screen
                .iter()
                .any(|c| matches!(c, DrawCmd::Text(t) if t.text == "Exit full screen"))
        );
        assert_eq!(crate::hit_test(&i, b.center()), Hit::ExitFullscreen);
        assert!(reveal_zone(i.viewport).contains(Vec2::new(1590.0, 10.0)));
        assert!(!reveal_zone(i.viewport).contains(Vec2::new(800.0, 500.0)));
    }
}
