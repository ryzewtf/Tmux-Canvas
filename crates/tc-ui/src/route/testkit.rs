//! Test helpers shared by route and lanes tests (Task 2).
use super::{Route, check};
use tc_layout::TILE_GAP;
use tc_types::Rect;

/// rows×cols tiles of w×h, row-major, first at (0,0), spaced tc_layout::TILE_GAP.
pub(crate) fn grid(rows: usize, cols: usize, w: f32, h: f32) -> Vec<Rect> {
    (0..rows * cols)
        .map(|k| {
            let (r, c) = ((k / cols) as f32, (k % cols) as f32);
            Rect::new(c * (w + TILE_GAP), r * (h + TILE_GAP), w, h)
        })
        .collect()
}

/// Panics with a clear message unless `r` meets the plan's Guarantee for tiles a, b and other obstacles.
pub(crate) fn assert_clear(r: &Route, a: Rect, b: Rect, obstacles: &[Rect]) {
    if let Err(e) = check(r, a, b, obstacles) {
        panic!("{e}");
    }
}
