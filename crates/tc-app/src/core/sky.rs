//! Turns sound into the background's stars (wireframe D of `18-audio-visualizer.html`): the
//! bars light the single-cell stars, and each beat drops a falling star, then a softer one, whose
//! size, speed and brightness follow how hard it hit and whose colour follows its pitch. They
//! cross the whole screen along its diagonal. Screen logical px.

use tc_types::{BARS, FallingStar, Rgba, Sky, Vec2};

use crate::audio::Frame;

/// Secs between two frames from cava.
const FRAME: f32 = 1.0 / 30.0;
/// Bars that count as bass.
const BASS: usize = 6;
/// How fast a bar's held level falls back, per second.
const FALL: f32 = 1.8;
/// Secs the drawn bars take to follow the held level up and down (time constants), so the
/// stars fade in and out instead of popping.
const ATTACK: f32 = 0.06;
const RELEASE: f32 = 0.18;
/// Below this (under one cava step) a dark bar snaps to 0, so the sky goes idle.
const DARK: f32 = 1.0 / 255.0;
/// A beat: the bass rose by this much within 3 frames, to this many times its average.
const BEAT_RISE: f32 = 0.08;
const BEAT_OVER_AVG: f32 = 1.15;
/// Secs between two beats, at least.
const BEAT_GAP: f32 = 0.45;
/// Secs between two rainbow stars, at least.
const RAINBOW_GAP: f32 = 2.0;
/// Secs after which the hardest recent hit stops setting the scale.
const PEAK_FADE: f32 = 8.0;
/// The pitch (0 lowest bar, 1 highest) of the warmest and the coolest falling star, from the
/// beats of real songs.
const PITCH: (f32, f32) = (0.3, 0.6);
/// How far the volume stretches a tail, at most.
const TAIL_MAX: f32 = 1.6;
/// Hits over this aim their star at the gaps between tiles.
const HEAVY: f32 = 0.75;

#[derive(Clone, Copy)]
struct Beat {
    /// 0.25..=1, next to the hardest recent one.
    hit: f32,
    pitch: f32,
}

#[derive(Clone)]
struct Live {
    start: Vec2,
    vel: Vec2,
    /// Negative: still waiting off screen.
    age: f32,
    life: f32,
    tail: f32,
    alpha: f32,
    color: Option<Rgba>,
}

impl Live {
    /// Of 5 points along its path, how many are off screen or `blocked`.
    fn hidden(&self, vp: Vec2, blocked: &impl Fn(Vec2) -> bool) -> usize {
        (0..5)
            .map(|i| self.start + self.vel * (self.life * (0.1 + 0.2 * i as f32)))
            .filter(|&p| p.x < 0.0 || p.y < 0.0 || p.x > vp.x || p.y > vp.y || blocked(p))
            .count()
    }
}

pub(super) struct SkyState {
    /// Rise at once, fall by `FALL`.
    held: [f32; BARS],
    /// What is drawn: eases towards `held`.
    bars: [f32; BARS],
    /// Bass of the last 3 frames, and its average over about a second.
    recent: [f32; 3],
    avg: f32,
    /// The hardest recent rise.
    peak: f32,
    since_beat: f32,
    since_rainbow: f32,
    /// Heard but not drawn yet.
    beat: Option<Beat>,
    stars: Vec<Live>,
    seed: u32,
}

impl Default for SkyState {
    fn default() -> SkyState {
        SkyState {
            held: [0.0; BARS],
            bars: [0.0; BARS],
            recent: [0.0; 3],
            avg: 0.0,
            peak: 0.0,
            since_beat: BEAT_GAP,
            since_rainbow: RAINBOW_GAP,
            beat: None,
            stars: Vec::new(),
            seed: 0,
        }
    }
}

impl SkyState {
    /// Takes one frame from cava.
    pub(super) fn hear(&mut self, f: &Frame) {
        for (b, v) in self.held.iter_mut().zip(f) {
            *b = b.max(*v);
        }
        let bass = bass(f);
        let rise = bass - self.recent.into_iter().fold(bass, f32::min);
        self.since_beat += FRAME;
        self.since_rainbow += FRAME;
        self.peak *= (-FRAME / PEAK_FADE).exp();
        // Half a frame of slack: the gaps are sums of frames.
        let rested = self.since_beat > BEAT_GAP - FRAME / 2.0;
        if rise > BEAT_RISE && bass > self.avg * BEAT_OVER_AVG && rested {
            self.since_beat = 0.0;
            self.peak = self.peak.max(rise);
            let sum: f32 = f.iter().sum();
            let at: f32 = f.iter().enumerate().map(|(i, v)| i as f32 * v).sum();
            self.beat = Some(Beat {
                hit: (rise / self.peak).clamp(0.25, 1.0),
                pitch: at / sum / (BARS - 1) as f32,
            });
        }
        self.avg += (bass - self.avg) * FRAME;
        self.recent = [self.recent[1], self.recent[2], bass];
    }

    /// Moves everything by `dt` and writes what to draw. `blocked`: a tile covers this point.
    pub(super) fn step(
        &mut self,
        dt: f32,
        vp: Vec2,
        blocked: impl Fn(Vec2) -> bool,
        sky: &mut Sky,
    ) {
        for s in &mut self.stars {
            s.age += dt;
        }
        self.stars.retain(|s| s.age < s.life);
        // A window without a size has no diagonal.
        if let Some(b) = self.beat.take().filter(|_| vp.x > 0.0 && vp.y > 0.0) {
            let softer = Beat {
                hit: b.hit * 0.7,
                ..b
            };
            let late = 0.15 + 0.3 * self.rand();
            self.drop_star(softer, late, vp, &blocked);
            self.drop_star(b, 0.0, vp, &blocked);
        }
        let (up, down) = (1.0 - (-dt / ATTACK).exp(), 1.0 - (-dt / RELEASE).exp());
        for (b, h) in self.bars.iter_mut().zip(&mut self.held) {
            *b += (*h - *b) * if *h > *b { up } else { down };
            if *h == 0.0 && *b < DARK {
                *b = 0.0;
            }
            *h = (*h - FALL * dt).max(0.0);
        }
        sky.bars = self.bars;
        sky.bass = bass(&self.bars);
        let level = (self.bars.iter().sum::<f32>() / BARS as f32 * 3.5).min(1.0);
        sky.falling.clear();
        let falling = self.stars.iter().filter(|s| s.age >= 0.0);
        sky.falling.extend(falling.map(|s| FallingStar {
            head: s.start + s.vel * s.age,
            dir: s.vel * (1.0 / s.vel.len()),
            tail: s.tail * (0.4 + (TAIL_MAX - 0.4) * level),
            alpha: s.alpha,
            color: s.color,
        }));
    }

    /// Something is lit or about to be.
    pub(super) fn live(&self) -> bool {
        let lit = self.bars.iter().chain(&self.held).any(|&b| b > 0.0);
        self.beat.is_some() || !self.stars.is_empty() || lit
    }

    /// Drops a star that enters the screen in `late` secs.
    fn drop_star(&mut self, b: Beat, late: f32, vp: Vec2, blocked: &impl Fn(Vec2) -> bool) {
        let rainbow = b.hit > 0.9 && self.since_rainbow >= RAINBOW_GAP;
        if rainbow {
            self.since_rainbow = 0.0;
        }
        let cool = ((b.pitch - PITCH.0) / (PITCH.1 - PITCH.0)).clamp(0.0, 1.0);
        let tries = if b.hit > HEAVY { 8 } else { 1 };
        let star = (0..tries)
            .map(|_| {
                // Parallel to the diagonal, from up to 35 % along the top (off < 0) or right edge
                // to the opposite edge.
                let off = 0.7 * (self.rand() - 0.5);
                let diagonal = Vec2::new(-vp.x, vp.y);
                let speed = 0.25 + 0.2 * b.hit; // diagonals per sec
                let tail = 20.0 + 120.0 * b.hit;
                Live {
                    start: Vec2::new(vp.x * (1.0 + off.min(0.0)), vp.y * off.max(0.0)),
                    vel: diagonal * speed,
                    age: -late,
                    // Until the tail is off screen too.
                    life: (1.0 - off.abs() + tail * TAIL_MAX / diagonal.len()) / speed,
                    tail,
                    alpha: 0.3 + 0.7 * b.hit,
                    color: (!rainbow).then(|| hsl(15.0 + 205.0 * cool, 0.9, 0.7)),
                }
            })
            .min_by_key(|s| s.hidden(vp, blocked));
        self.stars.extend(star);
    }

    /// 0..1 (PCG).
    fn rand(&mut self) -> f32 {
        self.seed = self.seed.wrapping_add(1);
        let s = self.seed.wrapping_mul(747796405).wrapping_add(2891336453);
        let w = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277803737);
        ((w >> 22) ^ w) as f32 / u32::MAX as f32
    }
}

fn bass(f: &Frame) -> f32 {
    f[..BASS].iter().sum::<f32>() / BASS as f32
}

/// CSS hsl(), hue in degrees, `s` and `l` 0..1.
fn hsl(h: f32, s: f32, l: f32) -> Rgba {
    let a = s * l.min(1.0 - l);
    let ch = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    Rgba([ch(0.0), ch(8.0), ch(4.0), 1.0])
}

#[cfg(test)]
mod tests {
    use super::*;

    const VP: Vec2 = Vec2 {
        x: 1600.0,
        y: 1000.0,
    };
    const QUIET: Frame = [0.0; BARS];

    /// `low` on the bass bars, `high` on the top third.
    fn frame(low: f32, high: f32) -> Frame {
        std::array::from_fn(|i| match i {
            0..6 => low,
            27.. => high,
            _ => 0.0,
        })
    }

    struct Rig {
        s: SkyState,
        sky: Sky,
        /// The first star of every beat, as it started.
        dropped: Vec<Live>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig {
                s: SkyState::default(),
                sky: Sky::default(),
                dropped: vec![],
            }
        }

        fn play(&mut self, f: Frame, blocked: impl Fn(Vec2) -> bool) {
            self.s.hear(&f);
            self.s.step(1.0 / 30.0, VP, blocked, &mut self.sky);
            let new = self.s.stars.last().filter(|l| l.age == 0.0);
            self.dropped.extend(new.cloned());
        }

        /// A kick of strength `low` over `high`, dying away over `n` frames (15 = half a second).
        fn kick(&mut self, low: f32, high: f32, n: i32) {
            for i in 0..n {
                self.play(frame(low * 0.6f32.powi(i), high), |_| false);
            }
        }
    }

    #[test]
    fn silence_stays_dark_and_not_live() {
        let mut r = Rig::new();
        for _ in 0..60 {
            r.play(QUIET, |_| false);
        }
        assert!(!r.s.live());
        assert_eq!(r.sky, Sky::default());
    }

    #[test]
    fn a_kick_drops_a_star_and_a_softer_late_one() {
        let mut r = Rig::new();
        r.play(frame(0.8, 0.0), |_| false);
        assert_eq!(r.sky.falling.len(), 1, "the late one waits");
        r.kick(0.0, 0.0, 14);
        assert_eq!(r.dropped.len(), 1);
        let [late, f] = r.sky.falling[..] else {
            panic!("{} stars", r.sky.falling.len());
        };
        assert!(late.alpha < f.alpha);
        assert!(f.dir.x < 0.0 && f.dir.y > 0.0, "down-left: {:?}", f.dir);
        assert!(r.s.live());
    }

    #[test]
    fn stars_cross_the_screen_down_its_diagonal() {
        let mut r = Rig::new();
        for _ in 0..40 {
            r.kick(0.8, 0.0, 15);
        }
        for s in &r.dropped {
            assert!(s.start.x == VP.x || s.start.y == 0.0, "{:?}", s.start);
            let end = s.start + s.vel * s.life;
            let tail_end = end + s.vel * (-s.tail * TAIL_MAX / s.vel.len());
            assert!(tail_end.x < 1.0 || tail_end.y > VP.y - 1.0, "{tail_end:?}");
            assert!((end - s.start).len() > 0.65 * VP.len());
            assert!((s.vel.y / -s.vel.x - VP.y / VP.x).abs() < 1e-3);
        }
    }

    #[test]
    fn a_window_without_a_size_gets_no_star() {
        let mut r = Rig::new();
        r.s.hear(&frame(0.8, 0.0));
        r.s.step(FRAME, Vec2::default(), |_| false, &mut r.sky);
        assert!(r.sky.falling.is_empty());
    }

    #[test]
    fn a_held_bass_note_is_one_beat() {
        let mut r = Rig::new();
        for _ in 0..90 {
            r.play(frame(0.8, 0.0), |_| false);
        }
        assert_eq!(r.dropped.len(), 1);
    }

    #[test]
    fn beats_closer_than_450_ms_drop_one_star() {
        let mut r = Rig::new();
        r.kick(0.8, 0.0, 9);
        r.kick(0.8, 0.0, 4);
        assert_eq!(r.dropped.len(), 1, "300 ms apart");
        r.kick(0.8, 0.0, 4);
        r.kick(0.8, 0.0, 4);
        assert_eq!(r.dropped.len(), 2);
    }

    #[test]
    fn harder_hits_fall_longer_brighter_faster() {
        let mut r = Rig::new();
        r.kick(0.9, 0.0, 15);
        r.kick(0.35, 0.0, 15);
        let [hard, soft] = &r.dropped[..] else {
            panic!("{} stars", r.dropped.len());
        };
        assert!(hard.tail > soft.tail * 1.5);
        assert!(hard.alpha > soft.alpha * 1.3);
        assert!(hard.vel.len() > soft.vel.len() * 1.3);
    }

    #[test]
    fn low_sound_is_warm_high_sound_is_cool() {
        let colour = |high: f32| {
            let mut r = Rig::new();
            // The first hit is a rainbow; the second has its own colour.
            r.kick(0.8, high, 15);
            r.kick(0.8, high, 15);
            r.dropped[1].color.expect("not a rainbow").0
        };
        let (low, high) = (colour(0.0), colour(0.7));
        assert!(low[0] > low[2] + 0.2, "warm: {low:?}");
        assert!(high[2] > high[0] + 0.2, "cool: {high:?}");
    }

    #[test]
    fn a_steady_beat_is_not_all_rainbow() {
        let mut r = Rig::new();
        for _ in 0..16 {
            r.kick(0.8, 0.0, 15);
        }
        assert_eq!(r.dropped.len(), 16);
        let rainbow = r.dropped.iter().filter(|s| s.color.is_none()).count();
        assert!((2..=4).contains(&rainbow), "{rainbow} rainbows in 8 s");
    }

    #[test]
    fn a_heavy_star_prefers_the_gap() {
        // Tiles cover all above the diagonal. Of 5 points on each path, how many are hidden?
        let tiles = |p: Vec2| p.x / VP.x + p.y / VP.y < 1.0;
        let hidden = |aim: bool| {
            let mut r = Rig::new();
            for _ in 0..40 {
                for i in 0..15 {
                    let f = frame(0.8 * 0.6f32.powi(i), 0.0);
                    r.play(f, |p| aim && tiles(p));
                }
            }
            let n: usize = r.dropped.iter().map(|s| s.hidden(VP, &tiles)).sum();
            n as f32 / r.dropped.len() as f32
        };
        let (aimed, random) = (hidden(true), hidden(false));
        assert!(aimed < random * 0.75, "aimed {aimed}, random {random}");
    }

    #[test]
    fn the_tail_follows_the_volume() {
        let tail = |after: Frame| {
            let mut r = Rig::new();
            r.play(frame(0.8, 0.0), |_| false);
            for _ in 0..12 {
                r.play(after, |_| false);
            }
            r.sky.falling[0].tail
        };
        assert!(tail([0.4; BARS]) > tail(QUIET) * 1.5);
    }

    #[test]
    fn bars_fall_back_even_if_frames_stop() {
        let mut r = Rig::new();
        for _ in 0..6 {
            r.play([1.0; BARS], |_| false);
        }
        assert!(r.sky.bars[20] > 0.9 && r.sky.bass > 0.9);
        for _ in 0..150 {
            r.s.step(1.0 / 30.0, VP, |_| false, &mut r.sky);
        }
        assert!(!r.s.live());
        assert_eq!(r.sky, Sky::default());
    }

    #[test]
    fn goes_idle_after_the_music_stops() {
        let mut r = Rig::new();
        r.kick(0.8, 0.3, 15);
        assert!(r.s.live());
        for _ in 0..150 {
            r.play(QUIET, |_| false);
        }
        assert!(!r.s.live());
        assert_eq!(r.sky, Sky::default());
    }
}
