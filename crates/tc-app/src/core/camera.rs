//! Camera moves: fit, fly, zoom, pan and the per-frame animation step.

use std::time::Instant;

use super::dock::Need;
use tc_layout::fit;
use tc_motion::{Fly, SpringRect};
use tc_types::{Camera, HostState, Rect, SessionKey, Vec2};
use tc_ui::input::Hit;
use tc_ui::toasts;

use super::AppCore;
const ZOOM_MIN: f32 = 0.02;
const ZOOM_MAX: f32 = 4.0;

impl AppCore {
    // ---- camera ----

    /// `fit` into the window below any login banners; docks slide over the canvas.
    pub(super) fn fit_cam(&self, bounds: Rect, margin: f32) -> Camera {
        self.fit_cam_max(bounds, margin, ZOOM_MAX)
    }

    /// Like `fit_cam`, never zooming in past `max` (overviews use 1.0: they never magnify).
    pub(super) fn fit_cam_max(&self, bounds: Rect, margin: f32, max: f32) -> Camera {
        // Login banners stack along the top.
        let top = self
            .with_ui(|ui| tc_ui::login::bottom_right_of(ui, 0.0))
            .map_or(0.0, |b| b.min(self.viewport.y * 0.5));
        let mut c = fit(
            bounds,
            Vec2::new(self.viewport.x, self.viewport.y - top),
            margin,
        );
        // `fit` gives zoom <= 0 when the viewport is no larger than twice the margin.
        c.zoom = c.zoom.clamp(ZOOM_MIN, max.min(ZOOM_MAX));
        c.center.y -= top / 2.0 / c.zoom;
        c
    }

    /// Once every host has answered: a camera restored from the last run that shows no tile or
    /// frame gives way to fitting everything.
    pub(super) fn check_restored_cam(&mut self) {
        let Some(cam) = self.restored_cam else { return };
        if self.camera != cam || self.fly.is_some() {
            self.restored_cam = None; // the user moved it
            return;
        }
        let answered = |h| {
            self.m
                .host(h)
                .is_some_and(|v| v.state != HostState::Probing)
        };
        let empty = self.m.bounds_all().is_none(); // tmux may start after the app
        if empty || self.viewport.x <= 0.0 || !self.specs.iter().all(|s| answered(s.id)) {
            return;
        }
        self.restored_cam = None;
        let window = Rect::new(0.0, 0.0, self.viewport.x, self.viewport.y);
        let frames = self.m.frame_rects.iter().map(|(_, r)| r.target());
        let mut all = frames.chain(self.m.rects.values().map(|r| r.target()));
        if !all.any(|r| cam.rect_to_screen(r, self.viewport).intersects(&window)) {
            self.cam_touched = false;
            self.auto_fit();
        }
    }

    /// Where the camera is going (the flight's end, or where it is).
    pub(super) fn cam_target(&self) -> Camera {
        self.fly
            .as_ref()
            .map_or(self.camera, |(f, _)| f.at(f32::MAX))
    }

    pub(super) fn fly_to(&mut self, to: Camera) {
        self.nudge_key = None; // aim it again from where the flight ends
        self.cam_touched = true;
        if self.cfg.reduce_motion || self.viewport.x <= 0.0 {
            self.camera = to;
            self.fly = None;
            self.zoom_changed = Instant::now();
        } else {
            let fly = if self.fly.is_some() {
                Fly::chained(self.camera, to, self.viewport)
            } else {
                Fly::new(self.camera, to, self.viewport)
            };
            self.fly = Some((fly, 0.0));
        }
    }

    /// Save the camera (unless already zoomed) and fly to the tile.
    pub(super) fn zoom_to(&mut self, k: &SessionKey) {
        let Some(r) = self.m.target(k) else { return };
        let saved = self.zoomed.take().map_or(self.cam_target(), |(_, cam)| cam);
        self.zoomed = Some((k.clone(), saved));
        let to = self.tile_cam(r);
        self.fly_to(to);
    }

    /// Camera for zoom-to-tile: fills the window with tile rect `r`, whatever its text size.
    pub(super) fn tile_cam(&self, r: Rect) -> Camera {
        self.fit_cam(r, 24.0)
    }

    pub(super) fn zoom_toggle(&mut self, k: &SessionKey) {
        match self.zoomed.take() {
            Some((z, saved)) if z == *k => self.fly_to(saved),
            other => {
                self.zoomed = other;
                self.zoom_to(k);
            }
        }
    }

    /// Zoom by `factor` keeping the world point under `pos` fixed; cancels any flight.
    pub(super) fn zoom_at(&mut self, pos: Vec2, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let pos = self.unnudge(pos);
        let w = self.camera.to_world(pos, self.viewport);
        self.camera.zoom = (self.camera.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        // Solve center so that `w` stays under `pos`.
        self.camera.center = w - (pos - self.viewport * 0.5) * (1.0 / self.camera.zoom);
        self.fly = None;
        self.cam_touched = true;
        self.zoom_changed = Instant::now();
    }

    /// Direct pan by a screen delta (content follows the pointer).
    pub(super) fn pan(&mut self, d: Vec2) {
        self.camera.center = self.camera.center - d * (1.0 / self.view().zoom);
        self.fly = None;
        self.cam_touched = true;
    }

    // ---- animation ----

    pub(super) fn step(&mut self, dt: f32) -> bool {
        // A full-screen session that ended (killed, or gone from its host) returns to the canvas.
        if self
            .fullscreen
            .as_ref()
            .is_some_and(|(k, _)| !self.m.rects.contains_key(k))
        {
            self.fullscreen = None;
            self.fs_exit = false;
            self.fs_btn = None;
        }
        let rm = self.cfg.reduce_motion;
        let mut busy = self.m.step(dt, rm);
        busy |= self.peers.step(self.now());
        if let Some((f, t)) = &mut self.fly {
            *t += dt;
            self.camera = f.at(*t);
            self.zoom_changed = Instant::now();
            if *t >= f.duration() {
                self.fly = None;
            } else {
                busy = true;
            }
        }
        // Focus light glides to the focused tile.
        match self.m.focus.as_ref().and_then(|k| self.m.tiles_now.get(k)) {
            Some(r) => {
                let l = self.light.get_or_insert_with(|| SpringRect::new(*r));
                l.set_target(*r, tc_motion::SpringKind::Glide);
                if rm {
                    l.snap();
                } else {
                    l.step(dt);
                }
                busy |= !l.settled();
            }
            None => self.light = None,
        }
        // Dragging or selecting text to the bottom edge must not open the docks. `busy` leaves
        // out a held terminal button, hence `btn_held`.
        let free = self.fullscreen.is_none() && !self.btn_held && !self.interact.busy();
        let pointer = self.backdrop.pointer().filter(|_| free);
        let near = pointer.is_some_and(|p| self.with_ui(|ui| tc_ui::dock::near(ui, p)));
        let now = self.now();
        // An offline host keeps its last statuses: nothing there can be answered.
        let online = self.m.hosts.iter().filter(|h| h.state == HostState::Online);
        let mut need = Need::No;
        for s in online.flat_map(|h| &h.sessions) {
            if s.status.needs_you() {
                if self.m.focus.as_ref() != Some(&s.key) {
                    need = Need::Elsewhere;
                    break;
                }
                need = Need::Focused;
            }
        }
        busy |= self.dock.step(self.camera, near, need, now, dt, rm);
        self.overlays.dock_open = self.dock.value();
        if self.step_nudge(dt, rm) {
            self.zoom_changed = Instant::now();
            busy = true;
        }
        for t in &mut self.overlays.toasts {
            t.appear = if rm {
                1.0
            } else {
                (t.appear + dt / 0.22).min(1.0)
            };
            busy |= t.appear < 1.0;
        }
        busy |= self.backdrop.tick(dt, rm, &mut self.overlays.trail);
        // Not `busy`: `background_period` paces it, below the display's rate.
        let view = self.view();
        let covered = |p| {
            let mut tiles = self.m.tiles_now.values();
            tiles.any(|r| view.rect_to_screen(*r, self.viewport).contains(p))
        };
        self.sky
            .step(dt, self.viewport, covered, &mut self.overlays.sky);
        let hovered = match self.hover {
            Hit::Toast(n) | Hit::ToastClose(n) => Some(n),
            _ => None,
        };
        toasts::expire(&mut self.overlays.toasts, now, hovered, dt as f64);
        self.save_layout(false);
        busy
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;

    #[test]
    fn fit_uses_the_whole_window() {
        let mut c = core();
        c.inject(plain(0, 1));
        c.tick(0.05);
        assert_eq!(c.overlays.dock_open, 1.0, "the docks are open");
        // Wide and tall enough that height binds.
        let b = Rect::new(0.0, 0.0, 1000.0, 2000.0);
        let s = c.fit_cam_max(b, 0.0, 10.0).rect_to_screen(b, c.viewport);
        assert!(s.y.abs() < 0.5, "{s:?}");
        assert!((s.bottom() - c.viewport.y).abs() < 0.5, "{s:?}");
        assert!((s.center().x - c.viewport.x / 2.0).abs() < 0.5, "{s:?}");
    }

    #[test]
    fn a_closed_dock_settles_shut_and_shows_its_tab() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        c.tick(0.05);
        assert_eq!(c.overlays.dock_open, 0.0, "a still camera opens nothing");
        c.overlay_click(Hit::DockToggle, &mut Vec::new());
        for _ in 0..200 {
            c.tick(1.0 / 60.0);
        }
        assert_eq!(c.overlays.dock_open, 1.0, "its tab opens it");
        c.dock.toggle(c.now());
        for _ in 0..200 {
            c.tick(1.0 / 60.0);
        }
        assert_eq!(c.overlays.dock_open, 0.0);
        assert!(c.with_ui(tc_ui::dock::tab_rect).is_some());
    }

    #[test]
    fn fitting_leaves_the_login_banners_clear() {
        let mut c = core();
        c.inject(plain(0, 2));
        c.inject(tc_types::TmuxEvent::Host(tc_types::HostView {
            id: 1,
            name: "fakebox".into(),
            state: tc_types::HostState::NeedsAuth,
            sessions: vec![],
            usage: Vec::new(),
        }));
        settle(&mut c);
        let banner = c
            .with_ui(|ui| tc_ui::login::bottom_right_of(ui, 0.0))
            .expect("banner");
        let all = c.m.bounds_all().unwrap();
        let s = c.camera.rect_to_screen(all, c.viewport);
        assert!(
            s.y >= banner,
            "content top {} under the banner ending {banner}",
            s.y
        );
        assert!(s.bottom() <= c.viewport.y + 0.5);
    }

    #[test]
    fn idle_canvas_stops_animating() {
        // Nothing moving, the docks open and waiting to hide: no frames beyond the background
        // tick.
        let mut c = core();
        c.inject(plain(0, 2));
        c.focus(&key(0, 0));
        for _ in 0..600 {
            c.tick(1.0 / 60.0);
        }
        let busy: Vec<usize> = (0..120).filter(|_| c.tick(1.0 / 60.0)).collect();
        assert!(
            busy.is_empty(),
            "still animating on {} of 120 frames",
            busy.len()
        );
    }

    #[test]
    fn second_flight_during_first_is_short() {
        let mut c = core();
        c.set_viewport(Vec2::new(1900.0, 1000.0));
        let cam = |x: f32| Camera {
            center: Vec2::new(x, 0.0),
            zoom: 0.5,
        };
        c.fly_to(cam(3000.0));
        c.tick(0.05);
        c.fly_to(cam(-3000.0));
        assert!(c.fly.unwrap().0.duration() <= 0.20);
    }
}
