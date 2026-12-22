//! Camera flight along the van Wijk & Nuij zoom-pan path (d3 `interpolateZoom`).

use tc_types::{Camera, Vec2};

#[derive(Clone, Copy, Debug)]
pub struct Fly {
    from: Camera,
    to: Camera,
    viewport: Vec2,
    s: f32,
    duration: f32,
}

const RHO: f64 = std::f64::consts::SQRT_2;

impl Fly {
    pub fn new(from: Camera, to: Camera, viewport: Vec2) -> Fly {
        let s = path_length(from, to, viewport) as f32;
        let duration = (0.30 + 0.05 * s.abs()).clamp(0.30, 0.45);
        Fly {
            from,
            to,
            viewport,
            s,
            duration,
        }
    }

    /// Same path, shorter: a flight started while another is running (arrow-walking).
    pub fn chained(from: Camera, to: Camera, viewport: Vec2) -> Fly {
        let mut f = Fly::new(from, to, viewport);
        f.duration = (0.12 + 0.03 * f.s.abs()).clamp(0.12, 0.20);
        f
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    pub fn at(&self, t: f32) -> Camera {
        if t >= self.duration {
            return self.to;
        }
        let s = crate::ease_in_out(t / self.duration) as f64;
        let (f, big_s) = (self.from, self.s as f64);
        let vw = self.viewport.x as f64;
        let (dx, dy) = (
            (self.to.center.x - f.center.x) as f64,
            (self.to.center.y - f.center.y) as f64,
        );
        let d2 = dx * dx + dy * dy;
        let w0 = vw / f.zoom as f64;
        let (u, w) = if d2 < 1e-6 {
            (s, w0 * (RHO * s * big_s).exp())
        } else {
            let d1 = d2.sqrt();
            let r0 = r(w0, vw / self.to.zoom as f64, d2, d1, true);
            let u = w0 / (RHO * RHO * d1) * (r0.cosh() * (RHO * s * big_s + r0).tanh() - r0.sinh());
            (u, w0 * r0.cosh() / (RHO * s * big_s + r0).cosh())
        };
        Camera {
            center: Vec2::new(
                (f.center.x as f64 + u * dx) as f32,
                (f.center.y as f64 + u * dy) as f32,
            ),
            zoom: (vw / w) as f32,
        }
    }
}

/// r0 (start = true) or r1 of the van Wijk & Nuij path.
fn r(w0: f64, w1: f64, d2: f64, d1: f64, start: bool) -> f64 {
    let rho4d2 = RHO.powi(4) * d2;
    let b = if start {
        (w1 * w1 - w0 * w0 + rho4d2) / (2.0 * w0 * RHO * RHO * d1)
    } else {
        (w1 * w1 - w0 * w0 - rho4d2) / (2.0 * w1 * RHO * RHO * d1)
    };
    ((b * b + 1.0).sqrt() - b).ln()
}

/// S: the path length in van Wijk & Nuij units.
fn path_length(from: Camera, to: Camera, viewport: Vec2) -> f64 {
    let vw = viewport.x as f64;
    let (w0, w1) = (vw / from.zoom as f64, vw / to.zoom as f64);
    let (dx, dy) = (
        (to.center.x - from.center.x) as f64,
        (to.center.y - from.center.y) as f64,
    );
    let d2 = dx * dx + dy * dy;
    if d2 < 1e-6 {
        return (w1 / w0).ln() / RHO;
    }
    let d1 = d2.sqrt();
    (r(w0, w1, d2, d1, false) - r(w0, w1, d2, d1, true)) / RHO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fly_hits_endpoints() {
        let vp = Vec2::new(1600., 1000.);
        let a = Camera {
            center: Vec2::new(0., 0.),
            zoom: 1.0,
        };
        let b = Camera {
            center: Vec2::new(4000., -900.),
            zoom: 0.25,
        };
        let f = Fly::new(a, b, vp);
        let s = f.at(0.0);
        assert!((s.center.x).abs() < 1e-2 && (s.zoom - 1.0).abs() < 1e-4);
        let e = f.at(f.duration());
        assert!((e.center.x - 4000.).abs() < 1e-1 && (e.zoom - 0.25).abs() < 1e-4);
    }

    #[test]
    fn far_fly_zooms_out_mid_flight() {
        let vp = Vec2::new(1600., 1000.);
        let a = Camera {
            center: Vec2::new(0., 0.),
            zoom: 1.0,
        };
        let b = Camera {
            center: Vec2::new(20000., 0.),
            zoom: 1.0,
        };
        let f = Fly::new(a, b, vp);
        assert!(f.at(f.duration() / 2.).zoom < 0.5);
        assert!(f.duration() >= 0.30 && f.duration() <= 0.45);
    }

    #[test]
    fn near_fly_is_short() {
        let vp = Vec2::new(1600., 1000.);
        let a = Camera {
            center: Vec2::new(0., 0.),
            zoom: 1.0,
        };
        let b = Camera {
            center: Vec2::new(10., 0.),
            zoom: 1.0,
        };
        assert!((Fly::new(a, b, vp).duration() - 0.30).abs() < 0.01);
    }

    #[test]
    fn chained_flight_is_shorter() {
        let vp = Vec2::new(1600., 1000.);
        let a = Camera {
            center: Vec2::new(0., 0.),
            zoom: 1.0,
        };
        let b = Camera {
            center: Vec2::new(4000., -900.),
            zoom: 0.25,
        };
        let c = Fly::chained(a, b, vp).duration();
        assert!((0.12..=0.20).contains(&c));
        assert!(c < Fly::new(a, b, vp).duration());
    }
}
