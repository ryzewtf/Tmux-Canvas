//! Wheel and trackpad scrolling: terminal scrollback or canvas pan.

use alacritty_terminal::term::TermMode;
use tc_layout::{content_rect, letterbox};
use tc_term::mouse::{sgr_wheel, wants_mouse};
use tc_term::scroll::{ScrollInput, ScrollOut};
use tc_term::text::select_clear;
use tc_types::{Mods, SessionKey, TmuxCmd, Vec2};
use tc_ui::input::Hit;

use super::{AppCore, Effect};
/// Pixels per wheel line when panning.
const LINE_PAN_PX: f32 = 40.0;
/// Events closer than this belong to one gesture and keep its target, so a trackpad pan
/// that glides under a tile keeps panning.
const LATCH_SECS: f64 = 0.15;

/// What a wheel gesture scrolls.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ScrollTarget {
    Tile(SessionKey),
    Canvas,
}

impl AppCore {
    // ---- scroll ----

    pub(super) fn scroll(&mut self, pos: Vec2, input: ScrollInput, mods: Mods) -> Vec<Effect> {
        let hit = self.hit_at(pos);
        if let Some((k, _)) = self.fullscreen.clone() {
            if matches!(hit, Hit::FullscreenTerm(..)) {
                self.scroll_tile(&k, pos, input, mods);
            }
            return vec![];
        }
        let now = self.now();
        let target = match self.scroll_latch.take() {
            Some((t, last)) if now - last < LATCH_SECS => t,
            _ if hit.is_overlay() => return vec![],
            // A summary card has no visible terminal: it scrolls like the canvas.
            _ => match hit
                .tile()
                .filter(|_| !matches!(hit, Hit::Card(_) | Hit::CardAct(..) | Hit::Subs(_)))
            {
                Some(k) => ScrollTarget::Tile(k.clone()),
                None => ScrollTarget::Canvas,
            },
        };
        self.scroll_latch = Some((target.clone(), now));
        let app = self.cfg.modifier != Mods::default() && mods.contains(self.cfg.modifier);
        match target {
            // Ctrl+wheel zooms around the pointer [call], over tiles too (mice on X11).
            _ if mods.ctrl && !app => {
                let dy = match input {
                    ScrollInput::Lines { dy, .. } => dy,
                    ScrollInput::Pixels { dy, .. } => dy / LINE_PAN_PX,
                };
                self.zoom_at(pos, 1.1f32.powf(dy));
            }
            // Only the focused tile takes the wheel; any other tile pans the canvas.
            ScrollTarget::Tile(k) if !app && self.m.focus.as_ref() == Some(&k) => {
                self.scroll_tile(&k, pos, input, mods);
            }
            _ => {
                let d = match input {
                    ScrollInput::Pixels { dx, dy } => Vec2::new(dx, dy),
                    ScrollInput::Lines { dx, dy } => Vec2::new(dx, dy) * LINE_PAN_PX,
                };
                self.pan(d);
            }
        }
        vec![]
    }

    /// Does nothing when the tile has no terminal.
    fn scroll_tile(&mut self, k: &SessionKey, pos: Vec2, input: ScrollInput, mods: Mods) {
        let world = self.view().to_world(pos, self.viewport);
        let Some((col, row)) = self.cell(k, world) else {
            return;
        };
        let (Some(r), Some(s)) = (self.m.tiles_now.get(k).copied(), self.m.session(k).cloned())
        else {
            return;
        };
        let (cols, rows) = self.grid_of(k);
        let line_px = match self.fullscreen.as_ref().filter(|f| &f.0 == k) {
            Some(_) => {
                self.with_ui(tc_ui::fullscreen::rect).map_or(1.0, |r| r.h) / rows.max(1) as f32
            }
            None => {
                let lb = letterbox(content_rect(r), cols, rows, self.cell_aspect);
                lb.h / rows.max(1) as f32 * self.view().zoom
            }
        }
        .max(1.0);
        let now = self.now();
        let Some(rt) = self.rt.map.get_mut(k) else {
            return;
        };
        rt.scroll.set_line_px(line_px);
        match rt.scroll.push(input, now) {
            ScrollOut::None => {}
            ScrollOut::Horizontal(dx) => self.pan(Vec2::new(dx, 0.0)),
            ScrollOut::Lines(n) => {
                let Some(t) = rt.tile.as_ref() else {
                    return;
                };
                let mut term = t.term.lock();
                // Shift hands the wheel to tmux's history even when the app wants the mouse.
                if wants_mouse(*term.mode()) && !mods.shift {
                    drop(term);
                    t.write(sgr_wheel(n, col, row));
                } else if s.alternate {
                    // less/vim in the pane: alternate scroll, as xterm does. The tile's own
                    // mode can't tell (the tmux client always holds the alternate screen).
                    let app_cursor = term.mode().contains(TermMode::APP_CURSOR);
                    select_clear(&mut term); // the app scrolls under it too
                    drop(term);
                    t.write(wheel_bytes(n, app_cursor));
                } else {
                    // tmux scrolls under the selection, which would then mark other text.
                    select_clear(&mut term);
                    drop(term);
                    self.send(TmuxCmd::Scroll {
                        key: k.clone(),
                        pane: s.active_pane,
                        lines: n,
                    });
                }
            }
        }
    }
}

/// `|lines|` cursor-up (positive) or cursor-down presses.
fn wheel_bytes(lines: i32, app_cursor: bool) -> Vec<u8> {
    let key = match (lines > 0, app_cursor) {
        (true, true) => "\x1bOA",
        (true, false) => "\x1b[A",
        (false, true) => "\x1bOB",
        (false, false) => "\x1b[B",
    };
    key.repeat(lines.unsigned_abs() as usize).into_bytes()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::test_util::*;
    use super::*;
    use tc_types::Camera;

    /// One tile at zoom 1 (its terminal is legible, not a card), dock closed.
    fn one_tile() -> (AppCore, SessionKey) {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        let k = key(0, 0);
        c.camera = Camera {
            center: c.m.tiles_now[&k].center(),
            zoom: 1.0,
        };
        (c, k)
    }

    fn over_term(c: &AppCore, k: &SessionKey) -> Vec2 {
        let p = c
            .camera
            .rect_to_screen(c.m.tiles_now[k], c.viewport)
            .center();
        assert!(
            matches!(c.hit_at(p), Hit::Terminal(..)),
            "{:?}",
            c.hit_at(p)
        );
        p
    }

    fn over_canvas(c: &AppCore) -> Vec2 {
        let mut y = 0.0;
        while y < c.viewport.y {
            let mut x = 0.0;
            while x < c.viewport.x {
                let p = Vec2::new(x, y);
                if matches!(c.hit_at(p), Hit::Canvas | Hit::None) {
                    return p;
                }
                x += 10.0;
            }
            y += 10.0;
        }
        panic!("no empty canvas on screen");
    }

    fn wheel(c: &mut AppCore, p: Vec2, mods: Mods) {
        c.on_scroll(p, ScrollInput::Lines { dx: 0.0, dy: 1.0 }, mods);
    }

    fn sent_scroll(c: &AppCore) -> bool {
        c.sent.iter().any(|m| matches!(m, TmuxCmd::Scroll { .. }))
    }

    #[test]
    fn alternate_pane_wheel_sends_arrows() {
        assert_eq!(wheel_bytes(2, false), b"\x1b[A\x1b[A");
        assert_eq!(wheel_bytes(-1, false), b"\x1b[B");
        assert_eq!(wheel_bytes(1, true), b"\x1bOA");
        assert_eq!(wheel_bytes(-2, true), b"\x1bOB\x1bOB");
        assert!(wheel_bytes(0, true).is_empty());
    }

    #[test]
    fn ctrl_wheel_over_a_tile_zooms() {
        let (mut c, k) = one_tile();
        c.m.focus = Some(k.clone());
        let p = over_term(&c, &k);
        let z = c.camera.zoom;
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        wheel(&mut c, p, ctrl);
        let r = c.camera.zoom / z;
        assert!((r / 1.1 - 1.0).abs() < 0.01, "{r}");
        assert!(!sent_scroll(&c));
    }

    #[test]
    fn wheel_over_unfocused_tile_pans() {
        let (mut c, k) = one_tile();
        assert!(c.m.focus.is_none());
        let p = over_term(&c, &k);
        let cam = c.camera;
        wheel(&mut c, p, Mods::default());
        assert_ne!(c.camera.center, cam.center);
        assert!(!sent_scroll(&c));
    }

    #[test]
    fn wheel_over_focused_tile_scrolls_it() {
        // No terminal in a unit core: the wheel goes to the tile (a no-op), not the canvas.
        let (mut c, k) = one_tile();
        c.m.focus = Some(k.clone());
        let p = over_term(&c, &k);
        let cam = c.camera;
        wheel(&mut c, p, Mods::default());
        assert_eq!(c.camera, cam);
    }

    #[test]
    fn latch_keeps_the_gesture_on_the_canvas() {
        let (mut c, k) = one_tile();
        c.m.focus = Some(k.clone());
        let none = Mods::default();
        let cam = c.camera;
        let p = over_canvas(&c);
        wheel(&mut c, p, none);
        assert_ne!(c.camera, cam, "the canvas pans");
        // Moving `start` back moves the core's clock forward.
        c.start -= Duration::from_millis(50);
        let (cam, p) = (c.camera, over_term(&c, &k));
        wheel(&mut c, p, none);
        assert_ne!(c.camera, cam, "same gesture: still panning");
        c.start -= Duration::from_millis(300);
        let (cam, p) = (c.camera, over_term(&c, &k));
        wheel(&mut c, p, none);
        assert_eq!(c.camera, cam, "new gesture: the focused tile takes it");
    }
}
