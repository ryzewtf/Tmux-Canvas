//! Columns-first grid of tiles inside frames, and of frames on the canvas.

use std::collections::HashMap;

use tc_types::{HostId, Rect, SessionKey, Vec2};

use crate::flow::{Flow, flow};
use crate::{CELL_H, CELL_W, FRAME_GAP, TILE_GAP};

/// Per-frame gap overrides: `x[k]` after column k (every row), `y[r]` after row r.
/// Missing entries mean `TILE_GAP`; smaller values clamp up to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gaps {
    pub x: Vec<f32>,
    pub y: Vec<f32>,
}

impl Gaps {
    pub fn col(&self, k: usize) -> f32 {
        self.x.get(k).copied().unwrap_or(TILE_GAP).max(TILE_GAP)
    }
    pub fn row(&self, r: usize) -> f32 {
        self.y.get(r).copied().unwrap_or(TILE_GAP).max(TILE_GAP)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Col,
    Row,
}

/// An empty gap between tiles, world rect.
#[derive(Clone, Debug, PartialEq)]
pub struct Gutter {
    pub host: HostId,
    pub axis: Axis,
    pub index: usize,
    pub rect: Rect,
}

/// Smallest `c >= 1` with `ceil(n / c) <= c` (= ceil(sqrt n)); 0 -> 0. Columns grow first:
/// 2 sessions sit side by side, 5 are 3 + 2.
pub fn grid_cols(n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    (1..).find(|&c| n.div_ceil(c) <= c).unwrap_or(1)
}

/// Grid order, per-tile scale; free tiles excluded.
#[derive(Clone, Debug)]
pub struct FrameInput {
    pub host: HostId,
    pub tiles: Vec<(SessionKey, f32)>,
    /// Extra header height above the tiles (usage rows), world units.
    pub header_extra: f32,
    pub gaps: Gaps,
}

/// `pos` = top-left, world.
#[derive(Clone, Debug)]
pub struct FreeTile {
    pub key: SessionKey,
    pub pos: Vec2,
    pub scale: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutOut {
    pub frames: Vec<(HostId, Rect)>,
    /// Grid + free tiles.
    pub tiles: HashMap<SessionKey, Rect>,
    /// n grid slots + 1 trailing "append" slot.
    pub slots: HashMap<HostId, Vec<Rect>>,
    pub gutters: Vec<Gutter>,
}

pub fn layout(frames: &[FrameInput], free: &[FreeTile], cell_scale: f32) -> LayoutOut {
    let flows: Vec<Flow> = frames
        .iter()
        .map(|f| flow(&f.tiles, cell_scale, f.header_extra, &f.gaps))
        .collect();
    // Frames use the tile rule: columns-first grid, each column as wide as its widest frame,
    // each row as tall as its tallest.
    let cols = grid_cols(flows.len()).max(1);
    let mut col_w = vec![0.0f32; cols];
    let mut row_h = vec![0.0f32; flows.len().div_ceil(cols)];
    for (i, f) in flows.iter().enumerate() {
        col_w[i % cols] = col_w[i % cols].max(f.size.x);
        row_h[i / cols] = row_h[i / cols].max(f.size.y);
    }
    let starts = |sizes: &[f32]| -> Vec<f32> {
        sizes
            .iter()
            .scan(0.0, |acc, s| {
                let at = *acc;
                *acc += s + FRAME_GAP;
                Some(at)
            })
            .collect()
    };
    let (col_x, row_y) = (starts(&col_w), starts(&row_h));

    let mut out = LayoutOut::default();
    for (i, (input, f)) in frames.iter().zip(flows).enumerate() {
        let (ox, oy) = (col_x[i % cols], row_y[i / cols]);
        let at = |r: Rect| Rect::new(r.x + ox, r.y + oy, r.w, r.h);
        out.frames
            .push((input.host, Rect::new(ox, oy, f.size.x, f.size.y)));
        out.tiles
            .extend(f.tiles.into_iter().map(|(k, r)| (k, at(r))));
        out.slots
            .insert(input.host, f.slots.into_iter().map(at).collect());
        out.gutters
            .extend(f.gutters.into_iter().map(|(axis, index, r)| Gutter {
                host: input.host,
                axis,
                index,
                rect: at(r),
            }));
    }
    // A free tile on a frame or an earlier free tile moves straight down until clear; key
    // order keeps this deterministic whatever order the caller's map gives.
    let mut taken: Vec<Rect> = out.frames.iter().map(|f| f.1).collect();
    let mut free: Vec<&FreeTile> = free.iter().collect();
    free.sort_by(|a, b| a.key.cmp(&b.key));
    for t in free {
        let (w, h) = (CELL_W * cell_scale * t.scale, CELL_H * cell_scale * t.scale);
        let mut r = Rect::new(t.pos.x, t.pos.y, w, h);
        while let Some(y) = taken
            .iter()
            .filter(|o| o.intersects(&r))
            .map(|o| o.bottom())
            .max_by(f32::total_cmp)
        {
            r.y = y + TILE_GAP;
        }
        taken.push(r);
        out.tiles.insert(t.key.clone(), r);
    }
    out
}

/// Index of the slot whose center is closest.
/// Empty `slots` gives 0; `layout` always yields at least the append slot.
pub fn nearest_slot(slots: &[Rect], p: Vec2) -> usize {
    let dist = |r: &Rect| (r.center() - p).len();
    (0..slots.len())
        .min_by(|&a, &b| dist(&slots[a]).total_cmp(&dist(&slots[b])))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FRAME_HEADER, FRAME_PAD};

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
    fn grid_grows_columns_first() {
        for (n, c) in [
            (0, 0),
            (1, 1),
            (2, 2),
            (3, 2),
            (4, 2),
            (5, 3),
            (6, 3),
            (9, 3),
            (10, 4),
            (16, 4),
            (17, 5),
        ] {
            assert_eq!(grid_cols(n), c, "n = {n}");
        }
    }

    #[test]
    fn w4_goes_under_w1_when_three_columns() {
        // three columns hold n = 7..12
        let out = layout(&[frame(0, 7)], &[], 1.0);
        let t = |i| out.tiles[&key(0, i)];
        assert_eq!(t(1).y, t(0).y);
        assert_eq!(t(2).y, t(0).y);
        assert_eq!(t(3).x, t(0).x);
        assert!(t(3).y > t(0).bottom());
    }

    #[test]
    fn scaled_tile_nudges_neighbors() {
        let mut f = frame(0, 4);
        f.tiles[0].1 = 1.5;
        let out = layout(&[f], &[], 1.0);
        let t = |i| out.tiles[&key(0, i)];
        assert_eq!(t(1).x, t(0).right() + TILE_GAP);
        assert_eq!(t(2).y, t(0).bottom() + TILE_GAP);
    }

    #[test]
    fn gap_is_wide_enough_for_links() {
        assert_eq!(TILE_GAP, 48.0);
        let out = layout(&[frame(0, 4)], &[], 1.0);
        let t = |i| out.tiles[&key(0, i)];
        assert_eq!(t(1).x - t(0).right(), 48.0);
        assert_eq!(t(2).y - t(0).bottom(), 48.0);
    }

    #[test]
    fn nothing_overlaps_and_tiles_stay_in_frame() {
        let scales = [1.0, 0.5, 2.0, 1.3, 0.8, 1.0, 1.7];
        for n in 1..=12 {
            let mut f = frame(0, n);
            for (i, t) in f.tiles.iter_mut().enumerate() {
                t.1 = scales[i % scales.len()];
            }
            let out = layout(&[f, frame(1, 3)], &[], 1.0);
            let v: Vec<_> = out.tiles.values().collect();
            for (a, ra) in v.iter().enumerate() {
                for rb in v.iter().skip(a + 1) {
                    assert!(!ra.intersects(rb));
                }
            }
            for (h, fr) in &out.frames {
                for (k, r) in &out.tiles {
                    if k.host == *h {
                        assert!(
                            fr.contains(Vec2::new(r.x, r.y))
                                && r.right() <= fr.right()
                                && r.bottom() <= fr.bottom()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn frames_form_their_own_square_grid() {
        let out = layout(&[frame(0, 1), frame(1, 1), frame(2, 1)], &[], 1.0);
        let fr: HashMap<_, _> = out.frames.iter().cloned().collect();
        assert_eq!(fr[&2].x, fr[&0].x);
        assert!(fr[&2].y > fr[&0].bottom());
        assert!(fr[&1].x > fr[&0].right());
    }

    #[test]
    fn header_extra_moves_tiles_down() {
        let mut f = frame(0, 2);
        f.header_extra = 44.0;
        let out = layout(&[f], &[], 1.0);
        let first = out.slots[&0][0];
        assert_eq!(first.y, FRAME_HEADER + 44.0);
        let e = FrameInput {
            host: 1,
            tiles: vec![],
            header_extra: 44.0,
            gaps: Gaps::default(),
        };
        let out = layout(&[e], &[], 1.0);
        assert_eq!(out.frames[0].1.h, FRAME_HEADER + 44.0 + FRAME_PAD);
    }

    #[test]
    fn empty_frame_is_header_only() {
        let out = layout(
            &[FrameInput {
                host: 3,
                tiles: vec![],
                header_extra: 0.0,
                gaps: Gaps::default(),
            }],
            &[],
            1.0,
        );
        assert_eq!(out.frames[0].1.h, FRAME_HEADER + FRAME_PAD);
        assert_eq!(out.slots[&3].len(), 1);
    }

    #[test]
    fn slots_have_trailing_append_slot() {
        let out = layout(&[frame(0, 3)], &[], 1.0);
        assert_eq!(out.slots[&0].len(), 4);
        // 2 cols: slot 3 is row 1, col 1 -> under tile 1
        assert_eq!(out.slots[&0][3].x, out.tiles[&key(0, 1)].x);
    }

    #[test]
    fn free_tiles_keep_their_position() {
        let free = FreeTile {
            key: key(0, 9),
            pos: Vec2::new(-5000., 30.),
            scale: 0.5,
        };
        let out = layout(&[frame(0, 2)], &[free], 1.0);
        assert_eq!(
            out.tiles[&key(0, 9)],
            Rect::new(-5000., 30., CELL_W * 0.5, CELL_H * 0.5)
        );
    }

    #[test]
    fn free_tiles_dropped_on_the_grid_move_down_clear() {
        let t0 = layout(&[frame(0, 2)], &[], 1.0).tiles[&key(0, 0)];
        let pos = Vec2::new(t0.x + 10., t0.y + 10.);
        let free: Vec<_> = (8..10)
            .map(|i| FreeTile {
                key: key(1, i),
                pos,
                scale: 1.0,
            })
            .collect();
        let out = layout(&[frame(0, 2)], &free, 1.0);
        let frames = out.frames.iter().map(|f| (None, f.1));
        let all: Vec<_> = out
            .tiles
            .iter()
            .map(|(k, r)| (Some(k), *r))
            .chain(frames)
            .collect();
        for i in 8..10 {
            let (k, r) = (key(1, i), out.tiles[&key(1, i)]);
            assert_eq!(r.x, pos.x, "x is kept");
            for (o, or) in &all {
                let clear = *o == Some(&k) || !r.intersects(or);
                assert!(clear, "{r:?} overlaps {or:?}");
            }
        }
    }

    fn gapped(n: usize, x: &[f32], y: &[f32]) -> FrameInput {
        let mut f = frame(0, n);
        f.gaps = Gaps {
            x: x.to_vec(),
            y: y.to_vec(),
        };
        f
    }

    #[test]
    fn default_gaps_match_tile_gap() {
        let a = layout(&[frame(0, 5)], &[], 1.0);
        let b = layout(&[gapped(5, &[TILE_GAP, TILE_GAP], &[TILE_GAP])], &[], 1.0);
        assert_eq!(a.tiles, b.tiles);
        assert_eq!(a.frames, b.frames);
        assert_eq!(a.slots, b.slots);
    }

    #[test]
    fn gaps_apply_per_column_index() {
        let mut f = gapped(4, &[80.0], &[]);
        f.tiles[2].1 = 0.5; // scaled row-mate
        let out = layout(&[f], &[], 1.0);
        let t = |i| out.tiles[&key(0, i)];
        assert_eq!(t(1).x - t(0).right(), 80.0);
        assert_eq!(t(3).x - t(2).right(), 80.0);
    }

    #[test]
    fn row_gap_widens() {
        let out = layout(&[gapped(4, &[], &[100.0])], &[], 1.0);
        let t = |i| out.tiles[&key(0, i)];
        assert_eq!(t(2).y - t(0).bottom(), 100.0);
    }

    #[test]
    fn gutters_cover_the_gaps() {
        let out = layout(&[gapped(4, &[80.0], &[100.0])], &[], 1.0);
        let t = |i| out.tiles[&key(0, i)];
        let g = |a| -> Vec<_> { out.gutters.iter().filter(|g| g.axis == a).collect() };
        assert_eq!(g(Axis::Col).len(), 2);
        assert_eq!(g(Axis::Row).len(), 1);
        assert_eq!(
            g(Axis::Col)[0].rect,
            Rect::new(t(0).right(), t(0).y, 80.0, t(0).h)
        );
        assert_eq!(
            g(Axis::Col)[1].rect,
            Rect::new(t(2).right(), t(2).y, 80.0, t(2).h)
        );
        let row = g(Axis::Row)[0];
        assert_eq!(row.rect.y, t(0).bottom());
        assert_eq!(row.rect.h, 100.0);
        assert_eq!(row.rect.x, t(0).x);
        assert_eq!(row.rect.right(), t(1).right());
    }

    #[test]
    fn small_gap_clamps_to_tile_gap() {
        let out = layout(&[gapped(2, &[10.0], &[])], &[], 1.0);
        assert_eq!(
            out.tiles[&key(0, 1)].x - out.tiles[&key(0, 0)].right(),
            48.0
        );
    }
}
