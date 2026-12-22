//! Polyline path with rounded corners for message links.

use tc_types::{DrawCmd, Rect, Rgba, Shape, ShapeKind, Vec2};

use crate::world::CLEAR;

pub(crate) const CORNER_R: f32 = 8.0;

/// Chords per corner arc.
const ARC_CHORDS: usize = 4;
/// Chords per crossing hop.
const HOP_CHORDS: usize = 6;

/// A sampled path with cumulative arc lengths (`cum[j]` = length up to `pts[j]`).
pub(crate) struct Path {
    pub(crate) pts: Vec<Vec2>,
    pub(crate) cum: Vec<f32>,
}

impl Path {
    /// Orthogonal polyline → path whose interior corners are quarter-arcs of radius
    /// min(r, half of each neighbouring segment), 4 chords per arc; straight runs are one chord.
    #[cfg(test)]
    pub(crate) fn from_polyline(pts: &[Vec2], r: f32) -> Path {
        Path::from_polyline_hops(pts, r, &[], 0.0)
    }

    /// As `from_polyline`, plus a hop per `(i, c)`: a semicircle of radius `hop_r` centred at
    /// coordinate `c` along segment `i` of `pts` (x on horizontal segments, y on vertical),
    /// bulging toward −y (−x on vertical ones), 6 chords. Hops that would overlap a corner arc,
    /// a segment end or an earlier hop are left out.
    pub(crate) fn from_polyline_hops(
        pts: &[Vec2],
        r: f32,
        hops: &[(usize, f32)],
        hop_r: f32,
    ) -> Path {
        // Drop consecutive duplicates so every segment has a direction; seg[i] = index in `p`
        // of the segment pts[i]→pts[i+1], None if it had zero length.
        let mut p: Vec<Vec2> = Vec::with_capacity(pts.len());
        let mut seg: Vec<Option<usize>> = Vec::with_capacity(pts.len());
        for (k, &q) in pts.iter().enumerate() {
            let fresh = p.last().is_none_or(|&l| (q - l).len() > 1e-6);
            if fresh {
                p.push(q);
            }
            if k > 0 {
                seg.push(fresh.then(|| p.len() - 2));
            }
        }
        // Corner radius at each vertex; 0 at the two ends.
        let rr: Vec<f32> = (0..p.len())
            .map(|j| {
                if j == 0 || j + 1 == p.len() {
                    return 0.0;
                }
                let (la, lc) = ((p[j] - p[j - 1]).len(), (p[j + 1] - p[j]).len());
                r.min(la / 2.0).min(lc / 2.0).max(0.0)
            })
            .collect();
        let mut out: Vec<Vec2> = Vec::with_capacity(p.len() + 4 * p.len().saturating_sub(2));
        if let Some(&first) = p.first() {
            out.push(first);
        }
        for s in 0..p.len().saturating_sub(1) {
            let (a, b) = (p[s], p[s + 1]);
            let len = (b - a).len();
            let d = (b - a) * (1.0 / len);
            if hop_r > 0.0 {
                let horiz = d.y.abs() < 1e-6;
                // Distance along the segment of each hop on it, in travel order.
                let mut ts: Vec<f32> = hops
                    .iter()
                    .filter(|h| seg.get(h.0) == Some(&Some(s)))
                    .map(|&(_, c)| {
                        if horiz {
                            (c - a.x) * d.x
                        } else {
                            (c - a.y) * d.y
                        }
                    })
                    .collect();
                ts.sort_by(f32::total_cmp);
                let n = if horiz {
                    Vec2::new(0.0, -1.0)
                } else {
                    Vec2::new(-1.0, 0.0)
                };
                let (mut free_from, end) = (rr[s], len - rr[s + 1]);
                for t in ts {
                    if t - hop_r < free_from || t + hop_r > end {
                        continue;
                    }
                    free_from = t + hop_r;
                    let c = a + d * t;
                    for k in 0..=HOP_CHORDS {
                        let th = std::f32::consts::PI * k as f32 / HOP_CHORDS as f32;
                        out.push(c + d * (-hop_r * th.cos()) + n * (hop_r * th.sin()));
                    }
                }
            }
            if s + 2 < p.len() {
                let c = p[s + 2];
                let (la, lc) = (len, (c - b).len());
                let d1 = (a - b) * (1.0 / la);
                let d2 = (c - b) * (1.0 / lc);
                let rr = rr[s + 1];
                // For a right angle the arc centre is the corner pushed rr along both legs.
                let centre = b + d1 * rr + d2 * rr;
                for k in 0..=ARC_CHORDS {
                    let th = std::f32::consts::FRAC_PI_2 * k as f32 / ARC_CHORDS as f32;
                    out.push(centre + d2 * (-rr * th.cos()) + d1 * (-rr * th.sin()));
                }
            } else {
                out.push(b);
            }
        }
        let mut cum = Vec::with_capacity(out.len());
        let mut acc = 0.0;
        for (j, q) in out.iter().enumerate() {
            if j > 0 {
                acc += (*q - out[j - 1]).len();
            }
            cum.push(acc);
        }
        Path { pts: out, cum }
    }

    /// Point at fraction `s`∈[0,1] of total arc length (clamped), constant speed.
    pub(crate) fn at(&self, s: f32) -> Vec2 {
        let Some(&last) = self.pts.last() else {
            return Vec2::new(0.0, 0.0);
        };
        if self.pts.len() < 2 {
            return last;
        }
        let segs = self.pts.len() - 1;
        let want = s.clamp(0.0, 1.0) * self.cum[segs];
        let j = self.cum[1..].partition_point(|&c| c < want).min(segs - 1);
        let seg = self.cum[j + 1] - self.cum[j];
        let f = if seg > 0.0 {
            (want - self.cum[j]) / seg
        } else {
            0.0
        };
        self.pts[j] + (self.pts[j + 1] - self.pts[j]) * f
    }

    /// One capsule per chord.
    pub(crate) fn draw(&self, hw: f32, fill: Rgba, out: &mut Vec<DrawCmd>) {
        for w in self.pts.windows(2) {
            out.push(capsule(w[0], w[1], hw, fill));
        }
    }

    /// Capsules along the sub-path between fractions `s0` ≤ `s1` (clamped): the chords
    /// between them plus the two partial ends, so a span round a corner follows the arc.
    pub(crate) fn draw_span(&self, s0: f32, s1: f32, hw: f32, fill: Rgba, out: &mut Vec<DrawCmd>) {
        let total = self.cum.last().copied().unwrap_or(0.0);
        let (l0, l1) = (s0.clamp(0.0, 1.0) * total, s1.clamp(0.0, 1.0) * total);
        let mut prev = self.at(s0);
        for (&q, &c) in self.pts.iter().zip(&self.cum) {
            if c > l0 && c < l1 {
                out.push(capsule(prev, q, hw, fill));
                prev = q;
            }
        }
        out.push(capsule(prev, self.at(s1), hw, fill));
    }
}

/// A capsule a→b (world) of half-width `hw`.
pub(crate) fn capsule(a: Vec2, b: Vec2, hw: f32, fill: Rgba) -> DrawCmd {
    let r = Rect::new(
        a.x.min(b.x) - hw,
        a.y.min(b.y) - hw,
        (a.x - b.x).abs() + 2.0 * hw,
        (a.y - b.y).abs() + 2.0 * hw,
    );
    let n = |p: Vec2| Vec2::new((p.x - r.x) / r.w, (p.y - r.y) / r.h);
    DrawCmd::Shape(Shape {
        rect: r,
        radius: hw,
        fill,
        border: CLEAR,
        border_w: 0.0,
        light: None,
        kind: ShapeKind::Capsule { a: n(a), b: n(b) },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    #[test]
    fn polyline_arc_length_is_exact_for_straight() {
        let p = Path::from_polyline(&[v(0.0, 0.0), v(100.0, 0.0)], CORNER_R);
        assert_eq!(*p.cum.last().unwrap(), 100.0);
        let q = p.at(0.25);
        assert!((q.x - 25.0).abs() < 1e-4 && q.y.abs() < 1e-4);
    }

    #[test]
    fn corner_is_rounded_and_stays_inside() {
        let p = Path::from_polyline(&[v(0.0, 0.0), v(100.0, 0.0), v(100.0, 100.0)], 8.0);
        let want = 200.0 - 16.0 + std::f32::consts::TAU * 8.0 / 4.0;
        assert!((p.cum.last().unwrap() - want).abs() < 0.5);
        for q in &p.pts {
            assert!(q.x <= 100.0 + 1e-4 && q.y >= -1e-4, "{q:?}");
        }
        for k in 0..=100 {
            let q = p.at(k as f32 / 100.0);
            assert!(q.x <= 100.0 + 1e-4 && q.y >= -1e-4, "{q:?}");
        }
    }

    #[test]
    fn short_segment_shrinks_the_radius() {
        let p = Path::from_polyline(
            &[v(0.0, 0.0), v(100.0, 0.0), v(100.0, 6.0), v(200.0, 6.0)],
            8.0,
        );
        // Radius 3: the first arc ends at (100, 3), the second starts there.
        assert!(
            p.pts
                .iter()
                .any(|q| (q.x - 100.0).abs() < 1e-4 && (q.y - 3.0).abs() < 1e-4)
        );
        assert!(p.pts.iter().all(|q| q.x >= 97.0 - 1e-4 || q.y.abs() < 1e-4));
        // Continuous: only the two straight runs and the end legs are long; arcs are small steps.
        let long = p
            .pts
            .windows(2)
            .filter(|w| (w[1] - w[0]).len() > 3.0)
            .count();
        assert_eq!(long, 2);
        let want = 97.0 * 2.0 + 2.0 * (std::f32::consts::TAU * 3.0 / 4.0);
        assert!((p.cum.last().unwrap() - want).abs() < 0.2);
    }

    #[test]
    fn degenerate_input_is_safe() {
        for pts in [
            vec![],
            vec![v(5.0, 5.0)],
            vec![v(5.0, 5.0), v(5.0, 5.0)],
            vec![v(0.0, 0.0), v(0.0, 0.0), v(10.0, 0.0), v(10.0, 0.0)],
        ] {
            let p = Path::from_polyline(&pts, CORNER_R);
            for s in [-1.0, 0.0, 0.5, 1.0, 2.0] {
                let q = p.at(s);
                assert!(q.x.is_finite() && q.y.is_finite());
            }
            let mut out = Vec::new();
            p.draw(1.0, Rgba([1.0; 4]), &mut out);
            if pts.len() < 2 {
                assert!(out.is_empty());
            }
            let mut out = Vec::new();
            p.draw_span(0.2, 0.7, 1.0, Rgba([1.0; 4]), &mut out);
            assert!(!out.is_empty());
        }
    }

    #[test]
    fn hop_is_a_semicircle_toward_neg_y() {
        let line = [v(0.0, 0.0), v(100.0, 0.0), v(100.0, 100.0)];
        let back = [v(100.0, 0.0), v(0.0, 0.0)];
        for (pts, hops) in [(&line[..], [(0, 50.0)]), (&back[..], [(0, 50.0)])] {
            let p = Path::from_polyline_hops(pts, 8.0, &hops, 3.0);
            // The apex sits hop_r above the crossing, nothing goes higher, the line stays put.
            assert!(
                p.pts
                    .iter()
                    .any(|q| (q.x - 50.0).abs() < 1e-4 && (q.y + 3.0).abs() < 1e-4)
            );
            assert!(p.pts.iter().all(|q| q.y >= -3.0 - 1e-4 && q.y <= 100.0));
            assert!(p.pts.iter().all(|q| q.y.abs() < 1e-4
                || (q.x - 50.0).abs() <= 3.0 + 1e-4
                || q.x >= 92.0 - 1e-4));
        }
        let base = Path::from_polyline(&line, 8.0);
        let hop = Path::from_polyline_hops(&line, 8.0, &[(0, 50.0)], 3.0);
        assert_eq!(hop.pts.len(), base.pts.len() + 7);
        let extra = std::f32::consts::PI * 3.0 - 6.0;
        assert!((hop.cum.last().unwrap() - base.cum.last().unwrap() - extra).abs() < 0.2);
        // A hop that would overlap the corner arc, the start, or an earlier hop is left out.
        for hops in [&[(0, 95.0)][..], &[(0, 1.0)], &[(0, 50.0), (0, 53.0)]] {
            let p = Path::from_polyline_hops(&line, 8.0, hops, 3.0);
            assert_eq!(
                p.pts.len(),
                base.pts.len() + 7 * (hops.len() - 1),
                "{hops:?}"
            );
        }
    }
}
