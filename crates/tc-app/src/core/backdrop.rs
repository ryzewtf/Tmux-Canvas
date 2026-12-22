//! The cursor's trail on the background (user, 2026-12-11: no circle around the cursor; the
//! gradient aura *is* the trail): a stroke along its recent path over empty canvas, as in
//! `drawing-cursor.json`. Points fade over `DECAY`, so a resting cursor leaves nothing; the
//! stroke thins a little as the cursor speeds up. Screen logical px throughout.

use tc_types::{TrailPoint, Vec2};

/// One trail point per this much cursor travel.
const TRAIL_SPACING: f32 = 10.0;
/// The renderer draws at most this many (tc_render::TRAIL_MAX).
pub(super) const TRAIL_MAX: usize = 64;
/// Secs a point takes to fade out (user: "shorter tail"; the reference uses 800 ms).
const DECAY: f32 = 0.4;
/// A pause longer than this starts a new stroke (the reference's `STROKE_BREAK_MS`).
const STROKE_BREAK: f32 = 0.12;
/// Logical px: the band's width while the cursor moves slowly.
pub(super) const TRAIL_WIDTH: f32 = 160.0;
/// Fast strokes thin down to this fraction.
const MIN_WIDTH: f32 = 0.85;
/// Width lost per px/ms of speed (the reference's `SPEED_TO_WIDTH_SCALE`).
const SPEED_TO_WIDTH: f32 = 0.12;

#[derive(Default)]
pub(super) struct Backdrop {
    /// Last cursor position inside the window; `None` once it left.
    pointer: Option<Vec2>,
    /// Where the last trail point was left; `None` when the cursor isn't over empty canvas.
    anchor: Option<Vec2>,
    /// Secs since the last move over the canvas (for stroke breaks); `None` = never.
    since_trail: Option<f32>,
    /// Cursor travel since the last tick, and the smoothed speed in px/s it gives.
    travel: f32,
    speed: f32,
}

impl Backdrop {
    /// The cursor moved to `pos`. Over empty canvas (and with motion allowed) it extends the
    /// trail every `TRAIL_SPACING` px along the way.
    pub(super) fn moved(&mut self, pos: Vec2, trail_ok: bool, trail: &mut Vec<TrailPoint>) {
        if let Some(p) = self.pointer {
            self.travel += (pos - p).len();
        }
        self.pointer = Some(pos);
        if !trail_ok {
            self.anchor = None;
            return;
        }
        let broke = self.since_trail.is_none_or(|s| s > STROKE_BREAK) || trail.is_empty();
        self.since_trail = Some(0.0);
        let at = match self.anchor {
            Some(at) if !broke => at,
            _ => {
                self.anchor = Some(pos);
                self.push(pos, true, trail);
                return;
            }
        };
        let d = pos - at;
        let len = d.len();
        if len < TRAIL_SPACING {
            return;
        }
        let step = d * (TRAIL_SPACING / len);
        let mut at = at;
        for _ in 0..(len / TRAIL_SPACING) as usize {
            at = at + step;
            self.push(at, false, trail);
        }
        self.anchor = Some(at);
    }

    fn push(&self, pos: Vec2, start: bool, trail: &mut Vec<TrailPoint>) {
        let factor = (1.0 - self.speed / 1000.0 * SPEED_TO_WIDTH).clamp(MIN_WIDTH, 1.0);
        trail.push(TrailPoint {
            pos,
            life: 1.0,
            width: TRAIL_WIDTH * factor,
            start,
        });
        if trail.len() > TRAIL_MAX {
            trail.remove(0);
        }
    }

    /// The cursor, while it is inside the window.
    pub(super) fn pointer(&self) -> Option<Vec2> {
        self.pointer
    }

    /// The cursor left the window.
    pub(super) fn left(&mut self) {
        self.pointer = None;
        self.anchor = None;
    }

    /// Fades the trail. `rm` (reduced motion) drops it. True while any of it is left.
    pub(super) fn tick(&mut self, dt: f32, rm: bool, trail: &mut Vec<TrailPoint>) -> bool {
        self.since_trail = self.since_trail.map(|s| s + dt);
        if dt > 0.0 {
            // Smoothed like the reference's pointer coalescing; idle ticks slow it down.
            self.speed = 0.5 * self.speed + 0.5 * self.travel / dt;
            self.travel = 0.0;
        }
        for d in trail.iter_mut() {
            d.life -= dt / DECAY;
        }
        trail.retain(|d| d.life > 0.0 && !rm);
        !trail.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(b: &mut Backdrop, trail: &mut Vec<TrailPoint>) {
        for _ in 0..200 {
            b.tick(1.0 / 60.0, false, trail);
        }
    }

    #[test]
    fn trail_points_are_spaced_along_the_path() {
        let (mut b, mut t) = (Backdrop::default(), Vec::new());
        b.moved(Vec2::new(0.0, 0.0), true, &mut t);
        // One fast 35 px move: the start point plus 3 more, 10 px apart, not one per event.
        b.moved(Vec2::new(35.0, 0.0), true, &mut t);
        let xs: Vec<f32> = t.iter().map(|d| d.pos.x).collect();
        assert_eq!(xs, vec![0.0, 10.0, 20.0, 30.0]);
        let starts: Vec<bool> = t.iter().map(|d| d.start).collect();
        assert_eq!(starts, vec![true, false, false, false], "one stroke");
        b.moved(Vec2::new(38.0, 0.0), true, &mut t);
        assert_eq!(t.len(), 4, "tiny moves add nothing until another 10 px");
    }

    #[test]
    fn trail_fades_over_its_decay_in_place() {
        let (mut b, mut t) = (Backdrop::default(), Vec::new());
        b.moved(Vec2::new(100.0, 100.0), true, &mut t);
        b.tick(0.2, false, &mut t);
        assert_eq!(
            t[0].pos,
            Vec2::new(100.0, 100.0),
            "a point stays where it was left"
        );
        assert!(
            (t[0].life - 0.5).abs() < 0.01,
            "half faded at 0.2 s: {}",
            t[0].life
        );
        b.tick(0.22, false, &mut t);
        assert!(t.is_empty(), "gone after 0.4 s");
    }

    #[test]
    fn a_pause_starts_a_new_stroke() {
        let (mut b, mut t) = (Backdrop::default(), Vec::new());
        b.moved(Vec2::new(0.0, 0.0), true, &mut t);
        b.moved(Vec2::new(20.0, 0.0), true, &mut t);
        b.tick(0.05, false, &mut t);
        b.moved(Vec2::new(30.0, 0.0), true, &mut t);
        assert!(!t.last().unwrap().start, "a short gap continues the stroke");
        b.tick(0.2, false, &mut t);
        b.moved(Vec2::new(200.0, 0.0), true, &mut t);
        let last = t.last().unwrap();
        assert!(last.start && last.pos.x == 200.0, "{last:?}");
    }

    #[test]
    fn fast_moves_draw_a_thinner_line() {
        let width_at = |px_per_frame: f32| {
            let (mut b, mut t) = (Backdrop::default(), Vec::new());
            let mut x = 0.0;
            for _ in 0..30 {
                x += px_per_frame;
                b.moved(Vec2::new(x, 0.0), true, &mut t);
                b.tick(1.0 / 60.0, false, &mut t);
            }
            t.last().unwrap().width
        };
        let (slow, fast) = (width_at(2.0), width_at(80.0));
        assert!(slow > TRAIL_WIDTH * 0.9, "slow: {slow}");
        // A little thinner, but it stays a wide band (user: "a lot wider").
        assert!(
            fast < slow * 0.9 && fast >= TRAIL_WIDTH * MIN_WIDTH - 0.01,
            "fast: {fast}"
        );
    }

    #[test]
    fn trail_keeps_only_the_newest_points() {
        let (mut b, mut t) = (Backdrop::default(), Vec::new());
        b.moved(Vec2::new(0.0, 0.0), true, &mut t);
        b.moved(Vec2::new(10.0 * 100.0, 0.0), true, &mut t);
        assert_eq!(t.len(), TRAIL_MAX);
        assert_eq!(t.last().unwrap().pos.x, 1000.0);
    }

    #[test]
    fn no_trail_off_canvas_or_with_reduced_motion() {
        let (mut b, mut t) = (Backdrop::default(), Vec::new());
        b.moved(Vec2::new(0.0, 0.0), false, &mut t);
        b.moved(Vec2::new(50.0, 0.0), false, &mut t);
        assert!(t.is_empty());
        b.moved(Vec2::new(0.0, 0.0), true, &mut t);
        assert_eq!(t.len(), 1);
        assert!(!b.tick(0.01, true, &mut t) || t.is_empty());
        assert!(t.is_empty(), "reduced motion drops the trail");
    }

    #[test]
    fn idle_once_the_trail_has_faded() {
        let (mut b, mut t) = (Backdrop::default(), Vec::new());
        b.moved(Vec2::new(0.0, 0.0), true, &mut t);
        b.moved(Vec2::new(40.0, 0.0), true, &mut t);
        assert!(b.tick(0.1, false, &mut t), "busy while the trail fades");
        settle(&mut b, &mut t);
        assert!(t.is_empty());
        assert!(
            !b.tick(1.0 / 60.0, false, &mut t),
            "nothing left to animate"
        );
    }
}
