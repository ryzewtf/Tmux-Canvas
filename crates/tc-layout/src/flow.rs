//! World-unit constants and the per-frame flow ("neighbors nudge") helper.

use tc_types::{Rect, SessionKey, Vec2};

use crate::{Axis, Gaps, grid_cols};

// world-unit constants  [call]
pub const CELL_W: f32 = 800.0;
pub const CELL_H: f32 = 520.0; // includes the title bar
pub const TITLE_H: f32 = 28.0;
pub const TILE_GAP: f32 = 48.0;
pub const FRAME_PAD: f32 = 24.0;
pub const FRAME_HEADER: f32 = 40.0;
/// One Claude account's usage row under the frame's name line.
pub const USAGE_ROW_H: f32 = 22.0;
pub const FRAME_GAP: f32 = 96.0;

/// One frame's contents in frame-local coordinates (frame top-left = origin).
pub(crate) struct Flow {
    pub size: Vec2,
    pub tiles: Vec<(SessionKey, Rect)>,
    pub slots: Vec<Rect>,
    pub gutters: Vec<(Axis, usize, Rect)>,
}

/// Row-major, `grid_cols(n)` per row; a row is as tall as its tallest tile, so a scaled
/// tile pushes its row-mates right and the rows below down. Gaps come from `gaps`.
pub(crate) fn flow(
    tiles: &[(SessionKey, f32)],
    cell_scale: f32,
    header_extra: f32,
    gaps: &Gaps,
) -> Flow {
    let cols = grid_cols(tiles.len()).max(1);
    let size = |s: f32| (CELL_W * cell_scale * s, CELL_H * cell_scale * s);
    let (mut x, mut y, mut row_h, mut right) =
        (FRAME_PAD, FRAME_HEADER + header_extra, 0.0f32, 0.0f32);
    let mut placed = Vec::with_capacity(tiles.len());
    let mut gutters = Vec::new();
    let mut row_gaps = Vec::new(); // (r, y of the gap, gap) between rows
    let rows = tiles.len().div_ceil(cols);
    for (r, chunk) in tiles.chunks(cols).enumerate() {
        x = FRAME_PAD;
        row_h = chunk.iter().map(|(_, s)| size(*s).1).fold(0.0, f32::max);
        for (k, (key, s)) in chunk.iter().enumerate() {
            let (w, h) = size(*s);
            placed.push((key.clone(), Rect::new(x, y, w, h)));
            right = right.max(x + w);
            x += w + gaps.col(k);
            if k + 1 < chunk.len() {
                gutters.push((
                    Axis::Col,
                    k,
                    Rect::new(x - gaps.col(k), y, gaps.col(k), row_h),
                ));
            }
        }
        if r + 1 < rows {
            row_gaps.push((r, y + row_h, gaps.row(r)));
            y += row_h + gaps.row(r);
        }
    }
    gutters.extend(
        row_gaps
            .into_iter()
            .map(|(r, gy, g)| (Axis::Row, r, Rect::new(FRAME_PAD, gy, right - FRAME_PAD, g))),
    );
    let (w, h) = size(1.0);
    let append = if !tiles.is_empty() && tiles.len().is_multiple_of(cols) {
        Rect::new(FRAME_PAD, y + row_h + gaps.row(rows - 1), w, h)
    } else {
        Rect::new(x, y, w, h)
    };
    let mut slots: Vec<Rect> = placed.iter().map(|(_, r)| *r).collect();
    slots.push(append);
    let size = if tiles.is_empty() {
        Vec2::new(CELL_W, FRAME_HEADER + header_extra + FRAME_PAD) // header-only: offline / too-old notes
    } else {
        Vec2::new(right + FRAME_PAD, y + row_h + FRAME_PAD)
    };
    Flow {
        size,
        tiles: placed,
        slots,
        gutters,
    }
}
