//! Frame pacing (spec §5.7): input-driven frames at display rate (vsync), the background at
//! the period the core asks for (faster while there is sound), and one wake at the core's next deadline (respawns, held-back tile redraws).

use std::time::{Duration, Instant};

/// Retry period while only a failed surface acquire says the window is hidden.
const OCCLUDED_PROBE: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq)]
pub enum Wake {
    Now,
    At(Instant),
    Idle,
}

pub struct Pacer {
    last_bg: Instant,
    occluded: bool,
    /// The occlusion came from the surface (macOS Metal), which no window event ends.
    probe: bool,
}

impl Pacer {
    pub fn new(now: Instant) -> Pacer {
        Pacer {
            last_bg: now,
            occluded: false,
            probe: false,
        }
    }

    /// From window events (`Occluded`, `Focused`) and successful acquires.
    pub fn set_occluded(&mut self, o: bool) {
        self.occluded = o;
        self.probe = false;
    }

    /// The surface reported occlusion: while it lasts, every frame arms a retry
    /// [`OCCLUDED_PROBE`] later, whose acquire ends it.
    pub fn surface_occluded(&mut self) {
        self.occluded = true;
        self.probe = true;
    }

    /// Called after each frame. A frame drawn at or after the due background tick used it.
    /// Idle: wake at the earlier of the next background tick (`background` is its period) and `deadline`.
    /// Occluded: no frames and no background tick, but `deadline` (respawns, retries) still wakes.
    pub fn next(
        &mut self,
        now: Instant,
        animating: bool,
        dirty: bool,
        background: Option<Duration>,
        deadline: Option<Instant>,
    ) -> Wake {
        if self.occluded {
            let probe = self.probe.then_some(now + OCCLUDED_PROBE);
            let wake = deadline.into_iter().chain(probe).min();
            return wake.map_or(Wake::Idle, Wake::At);
        }
        if background.is_some_and(|p| now >= self.last_bg + p) {
            self.last_bg = now;
        }
        if animating || dirty {
            return Wake::Now;
        }
        let tick = background.map(|p| self.last_bg + p);
        match tick.into_iter().chain(deadline).min() {
            Some(t) => Wake::At(t),
            None => Wake::Idle,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pacer_rules() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let bg = Some(ms(100));
        let mut p = Pacer::new(t0);
        assert_eq!(p.next(t0, true, false, bg, None), Wake::Now);
        assert_eq!(p.next(t0, false, false, None, None), Wake::Idle);
        assert_eq!(p.next(t0, false, false, bg, None), Wake::At(t0 + ms(100)));
        // A frame at the due tick uses it; the next one is 100 ms later.
        assert_eq!(
            p.next(t0 + ms(100), false, false, bg, None),
            Wake::At(t0 + ms(200))
        );
        let late = t0 + ms(2000);
        assert_eq!(
            p.next(t0 + ms(100), false, false, None, Some(late)),
            Wake::At(late)
        );
        let early = t0 + ms(150);
        assert_eq!(
            p.next(t0 + ms(100), false, false, bg, Some(early)),
            Wake::At(early)
        );
        assert_eq!(
            p.next(t0 + ms(100), false, true, bg, Some(early)),
            Wake::Now
        );
        // Sound asks for a faster tick, and silence goes back to the slow one.
        let fast = Some(ms(33));
        assert_eq!(
            p.next(t0 + ms(110), false, false, fast, None),
            Wake::At(t0 + ms(133))
        );
        assert_eq!(
            p.next(t0 + ms(133), false, false, fast, None),
            Wake::At(t0 + ms(166))
        );
        assert_eq!(
            p.next(t0 + ms(166), false, false, bg, None),
            Wake::At(t0 + ms(233))
        );
        // Occluded: no frames or background tick, but deadlines still wake.
        p.set_occluded(true);
        assert_eq!(p.next(t0, true, true, bg, Some(late)), Wake::At(late));
        assert_eq!(p.next(t0, false, false, None, Some(late)), Wake::At(late));
        assert_eq!(p.next(t0, true, true, bg, None), Wake::Idle);
        // Occluded by the surface: a retry 1 s out, or the earlier deadline.
        p.surface_occluded();
        let probe = Wake::At(t0 + ms(1000));
        assert_eq!(p.next(t0, true, true, bg, None), probe);
        assert_eq!(p.next(t0, false, false, None, Some(late)), probe);
        assert_eq!(p.next(t0, false, false, None, Some(early)), Wake::At(early));
        // A window event or an acquired frame ends it, probe included.
        p.set_occluded(false);
        assert_eq!(p.next(t0, true, false, None, None), Wake::Now);
        p.surface_occluded();
        p.set_occluded(true);
        assert_eq!(p.next(t0, false, false, None, None), Wake::Idle);
    }
}
