//! Critically damped (glide) and slightly underdamped (magnet) springs.

use tc_types::Rect;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpringKind {
    Glide,
    Magnet,
}

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    omega: f32,
    zeta: f32,
}

impl SpringKind {
    /// (omega, zeta), omega = 6 / visual duration.
    fn params(self) -> (f32, f32) {
        match self {
            SpringKind::Glide => (6.0 / 0.22, 1.0),
            SpringKind::Magnet => (6.0 / 0.28, 0.7),
        }
    }
}

impl Spring {
    pub fn new(v: f32, kind: SpringKind) -> Spring {
        let (omega, zeta) = kind.params();
        Spring {
            value: v,
            velocity: 0.0,
            target: v,
            omega,
            zeta,
        }
    }

    pub fn set_kind(&mut self, kind: SpringKind) {
        (self.omega, self.zeta) = kind.params();
    }

    pub fn set_target(&mut self, t: f32) {
        self.target = t;
    }

    pub fn jump(&mut self, v: f32) {
        self.value = v;
        self.target = v;
        self.velocity = 0.0;
    }

    pub fn snap(&mut self) {
        self.jump(self.target);
    }

    pub fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.1);
        let n = (dt * 240.0).ceil().max(1.0);
        let h = dt / n;
        for _ in 0..n as usize {
            let a = -self.omega * self.omega * (self.value - self.target)
                - 2.0 * self.zeta * self.omega * self.velocity;
            self.velocity += a * h;
            self.value += self.velocity * h;
        }
    }

    pub fn settled(&self) -> bool {
        (self.value - self.target).abs() < 1e-2 && self.velocity.abs() < 1e-2
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SpringRect {
    pub x: Spring,
    pub y: Spring,
    pub w: Spring,
    pub h: Spring,
}

impl SpringRect {
    pub fn new(r: Rect) -> SpringRect {
        let s = |v| Spring::new(v, SpringKind::Glide);
        SpringRect {
            x: s(r.x),
            y: s(r.y),
            w: s(r.w),
            h: s(r.h),
        }
    }

    fn each(&mut self, mut f: impl FnMut(&mut Spring, usize)) {
        for (i, s) in [&mut self.x, &mut self.y, &mut self.w, &mut self.h]
            .into_iter()
            .enumerate()
        {
            f(s, i);
        }
    }

    pub fn set_target(&mut self, r: Rect, kind: SpringKind) {
        let v = [r.x, r.y, r.w, r.h];
        self.each(|s, i| {
            s.set_kind(kind);
            s.set_target(v[i]);
        });
    }

    pub fn jump(&mut self, r: Rect) {
        let v = [r.x, r.y, r.w, r.h];
        self.each(|s, i| s.jump(v[i]));
    }

    pub fn snap(&mut self) {
        self.each(|s, _| s.snap());
    }

    pub fn step(&mut self, dt: f32) {
        self.each(|s, _| s.step(dt));
    }

    pub fn value(&self) -> Rect {
        Rect::new(self.x.value, self.y.value, self.w.value, self.h.value)
    }

    pub fn target(&self) -> Rect {
        Rect::new(self.x.target, self.y.target, self.w.target, self.h.target)
    }

    pub fn settled(&self) -> bool {
        self.x.settled() && self.y.settled() && self.w.settled() && self.h.settled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Spring, secs: f32, dt: f32) -> f32 {
        let mut max = s.value;
        let n = (secs / dt) as usize;
        for _ in 0..n {
            s.step(dt);
            max = max.max(s.value);
        }
        max
    }

    #[test]
    fn glide_never_overshoots_and_lands() {
        let mut s = Spring::new(0., SpringKind::Glide);
        s.set_target(100.);
        assert!(run(&mut s, 1.0, 1. / 60.) <= 100.0 + 1e-3);
        let mut s = Spring::new(0., SpringKind::Glide);
        s.set_target(100.);
        run(&mut s, 0.33, 1. / 120.);
        assert!((s.value - 100.).abs() < 2.0);
    }

    #[test]
    fn magnet_overshoots_a_little_then_settles() {
        let mut s = Spring::new(0., SpringKind::Magnet);
        s.set_target(100.);
        let max = run(&mut s, 0.6, 1. / 120.);
        assert!(max > 102.0 && max < 107.0, "max {max}");
        assert!(s.settled() || (s.value - 100.).abs() < 0.5);
    }

    #[test]
    fn retarget_keeps_velocity() {
        let mut s = Spring::new(0., SpringKind::Glide);
        s.set_target(100.);
        run(&mut s, 0.05, 1. / 120.);
        let v = s.velocity;
        s.set_target(-50.);
        assert_eq!(s.velocity, v);
    }

    #[test]
    fn frame_rate_independent() {
        let mut a = Spring::new(0., SpringKind::Glide);
        a.set_target(100.);
        run(&mut a, 0.2, 1. / 30.);
        let mut b = Spring::new(0., SpringKind::Glide);
        b.set_target(100.);
        run(&mut b, 0.2, 1. / 144.);
        assert!((a.value - b.value).abs() < 1.0);
    }
}
