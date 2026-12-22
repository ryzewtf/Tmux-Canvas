//! When the docks show. They slide in for a reason (the pointer at the bottom edge, a camera
//! move, Modifier+B) and hide `HOLD` later, but stay while a session needs you.
//! Going to the only one that needs you shuts them. Times are app-clock seconds, not summed frame times:
//! frames clamp `dt`, so a summed timer would run slow while idle.

use tc_motion::{Spring, SpringKind};
use tc_types::Camera;

/// Secs the docks stay once nothing holds them open.
pub(super) const HOLD: f64 = 3.0;

/// Where the sessions that need you are.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Need {
    No,
    /// Only the focused one does.
    Focused,
    Elsewhere,
}

pub(super) struct DockReveal {
    open: bool,
    hide_at: f64,
    /// The pointer or a session that needs you holds them open, as of the last step.
    held: bool,
    /// Hidden by `toggle`: the pointer doesn't count until it has left once.
    ignore_near: bool,
    /// Hidden by `toggle`: the sessions that need you don't count until shown again.
    dismissed: bool,
    /// `answering` as of the last step.
    answering: bool,
    /// The camera at the last step.
    cam: Option<Camera>,
    slide: Spring,
}

impl DockReveal {
    /// Open, hiding at `now + HOLD`.
    pub fn new(now: f64) -> Self {
        DockReveal {
            open: true,
            hide_at: now + HOLD,
            held: false,
            ignore_near: false,
            dismissed: false,
            answering: false,
            cam: None,
            slide: Spring::new(1.0, SpringKind::Glide),
        }
    }

    pub fn show(&mut self, now: f64) {
        self.open = true;
        self.hide_at = now + HOLD;
        self.ignore_near = false;
        self.dismissed = false;
    }

    /// Modifier+B: hides open docks, even when held; else shows them.
    pub fn toggle(&mut self, now: f64) {
        if self.open {
            self.open = false;
            self.held = false;
            self.ignore_near = true;
            self.dismissed = true;
        } else {
            self.show(now);
        }
    }

    /// Shut at once. The last camera is kept, so only a new move shows the docks again.
    #[cfg(test)]
    pub fn close(&mut self) {
        self.open = false;
        self.held = false;
        self.slide.jump(0.0);
    }

    /// One frame; `near` = the pointer is at the bottom edge or on a dock, True only while
    /// the slide is moving: waiting to hide needs no frames, just a wake at `deadline`.
    pub fn step(
        &mut self,
        cam: Camera,
        near: bool,
        need: Need,
        now: f64,
        dt: f32,
        rm: bool,
    ) -> bool {
        let (urgent, answering) = (need == Need::Elsewhere, need == Need::Focused);
        // The flight to the asking tile is a camera move too: it must not bring them back.
        if self.cam.replace(cam).is_some_and(|c| c != cam) && !answering {
            self.show(now);
        }
        if answering && !std::mem::replace(&mut self.answering, true) {
            // Even under the pointer: a click on its dock cell is how you get there.
            (self.open, self.held, self.ignore_near) = (false, false, true);
        }
        self.answering = answering;
        self.ignore_near &= near;
        self.dismissed &= urgent;
        let held = (near && !self.ignore_near) || (urgent && !self.dismissed);
        let was_held = std::mem::replace(&mut self.held, held);
        if self.held || was_held {
            // `was_held` too: the last held frame may be long past.
            self.show(now);
        } else if now >= self.hide_at {
            self.open = false;
        }
        self.slide.set_target(if self.open { 1.0 } else { 0.0 });
        if !rm {
            self.slide.step(dt);
        }
        // A settled slide lands exactly: docks left at 0.004 open never read as closed.
        if rm || self.slide.settled() {
            self.slide.snap();
        }
        !self.slide.settled()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 0 = closed, 1 = open.
    pub fn value(&self) -> f32 {
        self.slide.value
    }

    /// When open docks that nothing holds must hide.
    pub fn deadline(&self) -> Option<f64> {
        (self.open && !self.held).then_some(self.hide_at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_types::Vec2;

    const DT: f32 = 1.0 / 60.0;
    const CAM: Camera = Camera {
        center: Vec2::new(0.0, 0.0),
        zoom: 1.0,
    };

    /// 60 fps frames over `from..to` with a still camera.
    fn run(d: &mut DockReveal, near: bool, from: f64, to: f64) {
        let mut t = from;
        while t < to {
            d.step(CAM, near, Need::No, t, DT, false);
            t += DT as f64;
        }
    }

    #[test]
    fn hides_three_seconds_after_start() {
        let mut d = DockReveal::new(0.0);
        run(&mut d, false, 0.0, 2.9);
        assert_eq!(d.value(), 1.0);
        run(&mut d, false, 2.9, 3.1);
        assert!(d.value() < 1.0, "sliding out at 3.1 s");
        run(&mut d, false, 3.1, 4.0);
        assert_eq!(d.value(), 0.0);
    }

    #[test]
    fn pointer_holds_it_open_then_it_hides() {
        let mut d = DockReveal::new(0.0);
        run(&mut d, true, 0.0, 10.0);
        assert_eq!((d.value(), d.deadline()), (1.0, None));
        // No frames while the pointer rested (reduced motion): the wait still starts now.
        d.step(CAM, false, Need::No, 20.0, DT, false);
        assert_eq!(d.deadline(), Some(20.0 + HOLD));
        run(&mut d, false, 20.0, 22.9);
        assert_eq!(d.value(), 1.0);
        run(&mut d, false, 22.9, 24.0);
        assert_eq!(d.value(), 0.0);
        // Back at the edge: it opens again.
        run(&mut d, true, 24.0, 25.0);
        assert_eq!(d.value(), 1.0);
    }

    #[test]
    fn camera_motion_shows_it() {
        let moved = Camera { zoom: 0.5, ..CAM };
        let mut d = DockReveal::new(0.0);
        d.close();
        assert!(
            !d.step(CAM, false, Need::No, 1.0, DT, false),
            "the first camera"
        );
        assert_eq!((d.value(), d.deadline()), (0.0, None));
        assert!(d.step(moved, false, Need::No, 5.0, DT, false));
        assert_eq!(d.deadline(), Some(5.0 + HOLD));
        // Closing keeps the camera: the same one is no move.
        d.close();
        assert!(!d.step(moved, false, Need::No, 6.0, DT, false));
        assert_eq!(d.value(), 0.0);
    }

    #[test]
    fn toggle_wins_over_a_resting_pointer() {
        let mut d = DockReveal::new(0.0);
        run(&mut d, true, 0.0, 1.0);
        d.toggle(1.0);
        run(&mut d, true, 1.0, 10.0);
        assert_eq!(d.value(), 0.0);
        // The pointer leaves and returns.
        run(&mut d, false, 10.0, 10.1);
        assert_eq!(d.value(), 0.0);
        run(&mut d, true, 10.1, 11.0);
        assert_eq!(d.value(), 1.0);
        // Toggling closed docks shows them for `HOLD`.
        d.close();
        d.toggle(20.0);
        assert_eq!(d.deadline(), Some(20.0 + HOLD));
    }

    #[test]
    fn waiting_to_hide_is_idle() {
        let mut d = DockReveal::new(0.0);
        assert!(!d.step(CAM, false, Need::No, 1.0, DT, false));
        assert_eq!(d.deadline(), Some(HOLD));
        // The frame the deadline wakes starts the slide, and that asks for the next frames.
        assert!(d.step(CAM, false, Need::No, HOLD, 0.0, false));
        assert_eq!(d.deadline(), None);
    }

    #[test]
    fn reduced_motion_snaps() {
        let mut d = DockReveal::new(0.0);
        assert!(!d.step(CAM, false, Need::No, HOLD, DT, true));
        assert_eq!(d.value(), 0.0);
        assert!(!d.step(CAM, true, Need::No, HOLD, DT, true));
        assert_eq!(d.value(), 1.0);
    }

    #[test]
    fn a_session_that_needs_you_holds_it_open() {
        let mut d = DockReveal::new(0.0);
        d.close();
        d.step(CAM, false, Need::Elsewhere, 1.0, DT, true);
        d.step(CAM, false, Need::Elsewhere, 60.0, DT, true);
        assert_eq!((d.value(), d.deadline()), (1.0, None));
        // Answered: the usual wait starts.
        d.step(CAM, false, Need::No, 70.0, DT, true);
        assert_eq!(d.deadline(), Some(70.0 + HOLD));
        // Toggle hides it even so; the next one opens it again.
        d.step(CAM, false, Need::Elsewhere, 71.0, DT, true);
        d.toggle(72.0);
        d.step(CAM, false, Need::Elsewhere, 80.0, DT, true);
        assert_eq!(d.value(), 0.0);
        d.step(CAM, false, Need::No, 81.0, DT, true);
        d.step(CAM, false, Need::Elsewhere, 82.0, DT, true);
        assert_eq!(d.value(), 1.0);
    }

    #[test]
    fn going_to_the_asking_tile_shuts_it() {
        let moved = Camera { zoom: 0.5, ..CAM };
        let mut d = DockReveal::new(0.0);
        d.step(CAM, true, Need::Elsewhere, 1.0, DT, true);
        // Clicked its cell: shut under the pointer, and the flight there keeps it shut.
        d.step(CAM, true, Need::Focused, 2.0, DT, true);
        d.step(moved, true, Need::Focused, 2.1, DT, true);
        assert_eq!(d.value(), 0.0);
        // The pointer leaves and comes back: it still opens on demand.
        d.step(moved, false, Need::Focused, 3.0, DT, true);
        d.step(moved, true, Need::Focused, 4.0, DT, true);
        assert_eq!(d.value(), 1.0);
    }
}
