//! Neighbor navigation and fit-to-bounds.

use std::collections::HashMap;

use tc_types::{Camera, Dir, Rect, SessionKey, Vec2};

/// Closest tile whose center lies strictly on the `dir` side of `from`'s center. Tiles whose
/// rect overlaps `from`'s on the orthogonal axis win, scored by `primary` distance; only when
/// none exist is the score `primary + 2 * orthogonal`. Ties go to the lower `SessionKey`.
pub fn neighbor(
    tiles: &HashMap<SessionKey, Rect>,
    from: &SessionKey,
    dir: Dir,
) -> Option<SessionKey> {
    let f = *tiles.get(from)?;
    let c = f.center();
    tiles
        .iter()
        .filter_map(|(k, r)| {
            let d = r.center() - c;
            let rows = r.y < f.bottom() && f.y < r.bottom();
            let cols = r.x < f.right() && f.x < r.right();
            let (primary, orth, overlaps) = match dir {
                Dir::Right => (d.x, d.y, rows),
                Dir::Left => (-d.x, d.y, rows),
                Dir::Down => (d.y, d.x, cols),
                Dir::Up => (-d.y, d.x, cols),
            };
            let score = if overlaps {
                primary
            } else {
                primary + 2.0 * orth.abs()
            };
            (primary > 0.0).then_some((!overlaps, score, k))
        })
        .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(b.2)))
        .map(|(_, _, k)| k.clone())
}

/// Camera centered on `bounds`, zoomed so they fit inside `viewport` minus `margin` per side.
pub fn fit(bounds: Rect, viewport: Vec2, margin: f32) -> Camera {
    if bounds.w <= 0.0 || bounds.h <= 0.0 {
        return Camera::default();
    }
    let zoom = ((viewport.x - 2.0 * margin) / bounds.w).min((viewport.y - 2.0 * margin) / bounds.h);
    Camera {
        center: bounds.center(),
        zoom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FrameInput, Gaps, layout};
    use tc_types::HostId;

    fn key(h: HostId, i: usize) -> SessionKey {
        SessionKey {
            host: h,
            id: format!("${i}"),
        }
    }

    fn frame(h: HostId, n: usize) -> FrameInput {
        FrameInput {
            host: h,
            tiles: (0..n).map(|i| (key(h, i), 1.0)).collect(),
            header_extra: 0.0,
            gaps: Gaps::default(),
        }
    }

    #[test]
    fn neighbor_prefers_same_row() {
        let out = layout(&[frame(0, 4)], &[], 1.0);
        assert_eq!(
            neighbor(&out.tiles, &key(0, 0), Dir::Right),
            Some(key(0, 1))
        );
        assert_eq!(neighbor(&out.tiles, &key(0, 0), Dir::Down), Some(key(0, 2)));
        assert_eq!(neighbor(&out.tiles, &key(0, 0), Dir::Left), None);
    }

    #[test]
    fn right_from_frame_edge_lands_in_the_next_frame() {
        // Frame A: a0 over a1, plus c off a0's row; frame B: one tile b level with a1.
        // c is closer by the old `primary + 2*orth` score (280 vs 340); b overlaps a1's rows.
        let tiles: HashMap<SessionKey, Rect> = [
            (key(0, 0), Rect::new(0., 0., 100., 60.)),
            (key(0, 1), Rect::new(0., 70., 100., 60.)),
            (key(0, 2), Rect::new(150., 0., 40., 40.)),
            (key(1, 0), Rect::new(300., 90., 100., 60.)),
        ]
        .into_iter()
        .collect();
        assert_eq!(neighbor(&tiles, &key(0, 1), Dir::Right), Some(key(1, 0)));
        assert_eq!(neighbor(&tiles, &key(0, 0), Dir::Down), Some(key(0, 1)));
        // Nothing above b overlaps its columns: fall back to the scored nearest (c).
        assert_eq!(neighbor(&tiles, &key(1, 0), Dir::Up), Some(key(0, 2)));
    }

    #[test]
    fn fit_contains_bounds() {
        let c = fit(
            Rect::new(0., 0., 2000., 1000.),
            Vec2::new(1000., 1000.),
            20.,
        );
        assert!((c.zoom - 0.48).abs() < 1e-4);
        assert_eq!(c.center, Vec2::new(1000., 500.));
    }
}
