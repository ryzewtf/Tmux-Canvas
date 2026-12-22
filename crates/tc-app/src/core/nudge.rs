//! While the docks are open the view moves up, and shrinks if it must, so they don't cover the
//! focused tile. A screen transform over `camera`, which stays where the user put it.

use tc_motion::{SpringKind, SpringRect};
use tc_types::{Camera, Rect, Vec2};

use super::AppCore;

/// Screen px kept clear around the tile.
const GAP: f32 = 8.0;

/// Where the window's picture goes so `tile` (on screen now) lies between `ceil` and `floor`.
/// The window itself = no nudge: the tile is clear already, or it isn't wholly on screen.
fn target(tile: Rect, window: Rect, ceil: f32, floor: f32) -> Rect {
    let inside = tile.y >= -1.0
        && tile.bottom() <= window.h + 1.0
        && tile.right() > 0.0
        && tile.x < window.w;
    if !inside || tile.bottom() <= floor || floor - ceil < 64.0 {
        return window;
    }
    let k = ((floor - ceil) / tile.h).min(1.0);
    let x = tile.center().x * (1.0 - k);
    let y = floor - k * tile.bottom();
    Rect::new(x, y, window.w * k, window.h * k)
}

impl AppCore {
    /// The nudge now: scale and offset of the screen.
    fn nudge_now(&self) -> (f32, Vec2) {
        self.nudge.as_ref().map_or((1.0, Vec2::new(0.0, 0.0)), |n| {
            (n.w.value / self.viewport.x, Vec2::new(n.x.value, n.y.value))
        })
    }

    /// The camera that draws the canvas and reads the pointer.
    pub(super) fn view(&self) -> Camera {
        let (k, off) = self.nudge_now();
        if k == 1.0 && off == Vec2::new(0.0, 0.0) {
            return self.camera;
        }
        let half = self.viewport * 0.5;
        let zoom = self.camera.zoom * k;
        Camera {
            center: self.camera.center - (half * k + off - half) * (1.0 / zoom),
            zoom,
        }
    }

    /// A screen point as `camera`, without the nudge, would have it.
    pub(super) fn unnudge(&self, p: Vec2) -> Vec2 {
        let (k, off) = self.nudge_now();
        (p - off) * (1.0 / k)
    }

    /// One frame; true while the view is moving. The target changes only with the docks, the
    /// tile, the window or a flight, so panning and zooming by hand are not fought.
    pub(super) fn step_nudge(&mut self, dt: f32, rm: bool) -> bool {
        let vp = self.viewport;
        if self.fullscreen.is_some() || vp.x <= 0.0 || vp.y <= 0.0 {
            (self.nudge, self.nudge_key) = (None, None);
            return false;
        }
        let window = Rect::new(0.0, 0.0, vp.x, vp.y);
        let tile = self.m.focus.as_ref().and_then(|k| self.m.target(k));
        let key = (self.dock.is_open(), tile, vp);
        if self.nudge_key != Some(key) {
            if self.nudge_key.is_some_and(|k| k.2 != vp) {
                self.nudge = None;
            }
            self.nudge_key = Some(key);
            let cam = self.cam_target();
            let to = self.with_ui(|ui| {
                let top = tc_ui::dock::open_top(ui)?;
                let banner = tc_ui::login::bottom_right_of(ui, 0.0).unwrap_or(0.0);
                let ceil = banner.min(vp.y * 0.5) + GAP;
                Some(target(
                    cam.rect_to_screen(tile?, vp),
                    window,
                    ceil,
                    top - GAP,
                ))
            });
            let to = to.filter(|_| key.0).unwrap_or(window);
            self.nudge
                .get_or_insert_with(|| SpringRect::new(window))
                .set_target(to, SpringKind::Glide);
        }
        let Some(n) = &mut self.nudge else {
            return false;
        };
        if !rm {
            n.step(dt);
        }
        if rm || n.settled() {
            n.snap();
        }
        !n.settled()
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;

    const WINDOW: Rect = Rect::new(0.0, 0.0, 1000.0, 800.0);

    #[test]
    fn nudges_only_a_covered_tile() {
        let clear = Rect::new(100.0, 100.0, 400.0, 500.0);
        assert_eq!(target(clear, WINDOW, 8.0, 700.0), WINDOW);
        let zoomed_past = Rect::new(-500.0, -500.0, 3000.0, 2000.0);
        assert_eq!(target(zoomed_past, WINDOW, 8.0, 700.0), WINDOW);
        // Room above: it only moves up.
        let low = Rect::new(100.0, 300.0, 400.0, 480.0);
        let to = target(low, WINDOW, 8.0, 700.0);
        assert_eq!(to, Rect::new(0.0, -80.0, 1000.0, 800.0));
    }

    #[test]
    fn a_zoomed_tile_clears_the_open_dock_and_returns() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let k = key(0, 0);
        c.focus(&k);
        c.zoom_to(&k);
        for _ in 0..200 {
            c.tick(1.0 / 60.0);
        }
        let cam = c.camera;
        c.dock.show(c.now());
        for _ in 0..100 {
            c.tick(1.0 / 60.0);
        }
        let top = c.with_ui(tc_ui::dock::open_top).expect("dock");
        let r = c.view().rect_to_screen(c.m.target(&k).unwrap(), c.viewport);
        assert!(r.y >= 0.0 && r.bottom() <= top, "{r:?} dock at {top}");
        assert_eq!(c.camera, cam, "the user's camera stays");
        c.dock.toggle(c.now());
        for _ in 0..200 {
            c.tick(1.0 / 60.0);
        }
        assert_eq!(c.view(), cam);
    }
}
