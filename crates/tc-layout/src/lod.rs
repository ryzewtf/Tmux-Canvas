//! Content rect, letterbox, cell hit-testing and level-of-detail math.

use tc_types::{Rect, Vec2};

use crate::TITLE_H;

/// Tile minus the TITLE_H strip.
pub fn content_rect(tile: Rect) -> Rect {
    Rect::new(
        tile.x,
        tile.y + TITLE_H,
        tile.w,
        (tile.h - TITLE_H).max(0.0),
    )
}

/// Centered, aspect = cols * cell_aspect / rows.
/// A 0x0 grid has no aspect, so it gets the whole content rect.
pub fn letterbox(content: Rect, cols: u16, rows: u16, cell_aspect: f32) -> Rect {
    if cols == 0 || rows == 0 {
        return content;
    }
    let aspect = cols as f32 * cell_aspect / rows as f32;
    let w = content.w.min(content.h * aspect);
    let h = w / aspect;
    Rect::new(
        content.x + (content.w - w) / 2.0,
        content.y + (content.h - h) / 2.0,
        w,
        h,
    )
}

/// Rows that make a `cols`-wide grid fill a tile's content rect (`fit_to_tile`). Every tile
/// has the CELL_W:CELL_H shape whatever its scale, so this depends only on `cols`.
pub fn fit_rows(cols: u16, cell_aspect: f32) -> u16 {
    let c = content_rect(Rect::new(0.0, 0.0, crate::CELL_W, crate::CELL_H));
    let rows = cols as f32 * cell_aspect * c.h / c.w;
    (rows.round() as u16).max(2)
}

/// (col, row), 0-based.
pub fn cell_at(lb: Rect, cols: u16, rows: u16, world: Vec2) -> Option<(u16, u16)> {
    if cols == 0 || rows == 0 || !lb.contains(world) {
        return None;
    }
    // Clamp: float error at the far edge must not yield an out-of-range cell.
    let col = (((world.x - lb.x) / lb.w * cols as f32) as u16).min(cols - 1);
    let row = (((world.y - lb.y) / lb.h * rows as f32) as u16).min(rows - 1);
    Some((col, row))
}

/// On-screen cell height in logical px.
pub fn text_px(lb: Rect, rows: u16, zoom: f32) -> f32 {
    lb.h / rows.max(1) as f32 * zoom
}

/// 1 - smoothstep(5, 10, px).
pub fn card_alpha(text_px: f32) -> f32 {
    let t = ((text_px - 5.0) / 5.0).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// The card's crossfade alpha for `tile` (world rect) at `zoom`, judged as if it showed
/// `cols` columns (the default tile width): the card follows the camera and the tile's size,
/// never the text size picked for one terminal (Ctrl +/-).
pub fn tile_card_alpha(tile: Rect, zoom: f32, cell_aspect: f32, cols: u16) -> f32 {
    let rows = fit_rows(cols, cell_aspect);
    let lb = letterbox(content_rect(tile), cols, rows, cell_aspect);
    card_alpha(text_px(lb, rows, zoom))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_fades_over_five_pixels() {
        assert_eq!(card_alpha(5.0), 1.0);
        assert_eq!(card_alpha(10.0), 0.0);
        let mid = card_alpha(7.5);
        assert!(0.0 < mid && mid < 1.0, "{mid}");
        assert!(card_alpha(9.0) > 0.0);
    }

    #[test]
    fn fit_rows_fills_the_tile() {
        let c = content_rect(Rect::new(0.0, 0.0, crate::CELL_W, crate::CELL_H));
        for (cols, aspect) in [(169u16, 0.5f32), (80, 0.6), (200, 0.45)] {
            let rows = fit_rows(cols, aspect);
            let lb = letterbox(c, cols, rows, aspect);
            // Off by at most one row of the full content rect: no visible bands.
            assert!(c.h - lb.h <= c.h / rows as f32, "{cols} {aspect}: {lb:?}");
            assert!(c.w - lb.w <= c.w / rows as f32, "{cols} {aspect}: {lb:?}");
        }
        assert_eq!(fit_rows(1, 0.5), 2);
    }

    #[test]
    fn letterbox_and_cell_at() {
        let lb = letterbox(Rect::new(0., 0., 1000., 1000.), 100, 50, 0.5); // aspect 1.0 -> full square
        assert_eq!(lb, Rect::new(0., 0., 1000., 1000.));
        assert_eq!(cell_at(lb, 100, 50, Vec2::new(15., 990.)), Some((1, 49)));
        assert_eq!(cell_at(lb, 100, 50, Vec2::new(-1., 0.)), None);
        assert!((text_px(lb, 50, 0.5) - 10.0).abs() < 1e-4);
    }
}
