//! Lanes needed per gutter, from routes on the base layout (plan 2026-12-15, Task 2).
use super::lanes::groups;
use super::{CLEAR, LANE, route};
use std::collections::{HashMap, HashSet};
use tc_layout::{Axis, Gutter, TILE_GAP, TITLE_H};
use tc_types::{Rect, SessionKey};

const EPS: f32 = 1e-3;

/// Gap width that fits `lanes` lanes LANE apart with CLEAR on both sides; never below TILE_GAP.
pub fn gap_for(lanes: usize) -> f32 {
    TILE_GAP.max(2.0 * CLEAR + lanes.saturating_sub(1) as f32 * LANE)
}

/// Lanes needed in each gutter (same order as `gutters`): the most members of lane groups in it
/// whose spans (clipped to the gutter) share one point; a widened gutter holds two lines.
/// Routes every link on these (base-layout) rects with bar_h = TITLE_H.
pub fn gutter_demand(
    tiles: &HashMap<SessionKey, Rect>,
    extra_obstacles: &[Rect],
    links: &[(SessionKey, SessionKey)],
    gutters: &[Gutter],
) -> Vec<usize> {
    let mut seen = HashSet::new();
    let mut routes = Vec::new();
    for (a, b) in links {
        if !seen.insert(if a <= b { (a, b) } else { (b, a) }) {
            continue;
        }
        let (Some(&ra), Some(&rb)) = (tiles.get(a), tiles.get(b)) else {
            continue;
        };
        let others: Vec<Rect> = tiles
            .iter()
            .filter(|(k, _)| *k != a && *k != b)
            .map(|(_, r)| *r)
            .chain(extra_obstacles.iter().copied())
            .collect();
        routes.extend(route(ra, rb, &others, TITLE_H));
    }
    let groups = groups(&routes);
    gutters
        .iter()
        .map(|g| {
            let r = g.rect;
            let (along_lo, along_hi) = match g.axis {
                Axis::Col => (r.y, r.bottom()),
                Axis::Row => (r.x, r.right()),
            };
            let mut ev: Vec<(f32, isize)> = Vec::new();
            for s in groups.iter().filter(|s| match g.axis {
                Axis::Col => {
                    s.vertical
                        && s.coord >= r.x - EPS
                        && s.coord <= r.right() + EPS
                        && s.lo < r.bottom()
                        && s.hi > r.y
                }
                Axis::Row => {
                    !s.vertical
                        && s.coord >= r.y - EPS
                        && s.coord <= r.bottom() + EPS
                        && s.lo < r.right()
                        && s.hi > r.x
                }
            }) {
                let m = s.members as isize;
                ev.extend([(s.lo.max(along_lo), m), (s.hi.min(along_hi), -m)]);
            }
            // Ends before starts at one point: spans that only touch share no lane.
            ev.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            ev.iter()
                .scan(0, |n, &(_, m)| {
                    *n += m;
                    Some(*n)
                })
                .max()
                .unwrap_or(0) as usize
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::testkit::grid;
    use super::*;

    fn key(i: usize) -> SessionKey {
        SessionKey {
            host: 0,
            id: format!("${i}"),
        }
    }

    fn tiles_of(rects: &[Rect]) -> HashMap<SessionKey, Rect> {
        rects
            .iter()
            .enumerate()
            .map(|(i, r)| (key(i), *r))
            .collect()
    }

    /// Hand-built gutters of a rows×cols `grid`: per row, one Col gutter after each column
    /// but the last; one Row gutter after each row but the last.
    fn gutters_of(rects: &[Rect], rows: usize, cols: usize) -> Vec<Gutter> {
        let mut out = Vec::new();
        for row in 0..rows {
            for k in 0..cols - 1 {
                let (l, r) = (rects[row * cols + k], rects[row * cols + k + 1]);
                out.push(Gutter {
                    host: 0,
                    axis: Axis::Col,
                    index: k,
                    rect: Rect::new(l.right(), l.y, r.x - l.right(), l.h),
                });
            }
        }
        for row in 0..rows - 1 {
            let (top, last) = (rects[row * cols], rects[row * cols + cols - 1]);
            let below = rects[(row + 1) * cols];
            out.push(Gutter {
                host: 0,
                axis: Axis::Row,
                index: row,
                rect: Rect::new(
                    top.x,
                    top.bottom(),
                    last.right() - top.x,
                    below.y - top.bottom(),
                ),
            });
        }
        out
    }

    #[test]
    fn gap_for_values() {
        assert_eq!(gap_for(0), 48.0);
        assert_eq!(gap_for(1), 48.0);
        assert_eq!(gap_for(5), 48.0);
        assert_eq!(gap_for(6), 56.0);
        assert_eq!(gap_for(8), 72.0);
    }

    #[test]
    fn no_links_no_demand() {
        let rects = grid(2, 2, 300.0, 200.0);
        let gutters = gutters_of(&rects, 2, 2);
        let d = gutter_demand(&tiles_of(&rects), &[], &[], &gutters);
        assert_eq!(d, vec![0; gutters.len()]);
    }

    #[test]
    fn three_links_in_one_gutter_count_three() {
        // 3 rows × 2 wide columns: left tiles 0,2,4; right tiles 1,3,5. Each link leaves a left
        // tile's right side and runs down the column gutter to a lower right tile.
        let rects = grid(3, 2, 400.0, 100.0);
        let gutters = gutters_of(&rects, 3, 2);
        let links = vec![(key(0), key(5)), (key(0), key(3)), (key(2), key(5))];
        let d = gutter_demand(&tiles_of(&rects), &[], &links, &gutters);
        // gutters[1] is the column gutter of the middle row.
        assert_eq!(gutters[1].axis, Axis::Col);
        assert_eq!(d[1], 3, "demand {d:?}");
    }

    #[test]
    fn reversed_duplicate_counts_once() {
        let rects = grid(3, 2, 400.0, 100.0);
        let gutters = gutters_of(&rects, 3, 2);
        let links = vec![(key(0), key(5)), (key(5), key(0))];
        let d = gutter_demand(&tiles_of(&rects), &[], &links, &gutters);
        assert_eq!(d[1], 1, "demand {d:?}");
    }

    #[test]
    fn all_to_all_8_has_a_gutter_over_5() {
        let rects = grid(2, 4, 300.0, 200.0);
        let gutters = gutters_of(&rects, 2, 4);
        let links: Vec<_> = (0..8)
            .flat_map(|i| (i + 1..8).map(move |j| (key(i), key(j))))
            .collect();
        assert_eq!(links.len(), 28);
        let d = gutter_demand(&tiles_of(&rects), &[], &links, &gutters);
        assert!(d.iter().any(|&n| n > 5), "demand {d:?}");
    }

    /// Two columns 96 apart: the router uses both lines of the gap (left tiles' right + GUTTER,
    /// right tiles' x - GUTTER); 4 runs on each, all overlapping between rows 1 and 3, need 8.
    #[test]
    fn two_lines_in_a_wide_gutter_add_up() {
        let rects: Vec<Rect> = (0..10)
            .map(|k| Rect::new((k % 2) as f32 * 696.0, (k / 2) as f32 * 148.0, 600.0, 100.0))
            .collect();
        let (l, r) = (|row: usize| key(row * 2), |row: usize| key(row * 2 + 1));
        let mut links = Vec::new();
        for a in 0..2 {
            for b in 3..5 {
                links.extend([(l(a), r(b)), (r(a), l(b))]);
            }
        }
        let tiles = tiles_of(&rects);
        let mut xs: Vec<f32> = links
            .iter()
            .flat_map(|(a, b)| {
                let others: Vec<Rect> = tiles
                    .iter()
                    .filter(|(k, _)| *k != a && *k != b)
                    .map(|(_, r)| *r)
                    .collect();
                let rt = route(tiles[a], tiles[b], &others, TITLE_H).expect("routable");
                rt.pts
                    .windows(2)
                    .filter(|w| (w[0].x - w[1].x).abs() < EPS)
                    .map(|w| w[0].x)
                    .filter(|x| *x > 600.0 && *x < 696.0)
                    .collect::<Vec<_>>()
            })
            .collect();
        xs.sort_by(f32::total_cmp);
        xs.dedup_by(|a, b| (*a - *b).abs() < EPS);
        assert_eq!(xs, vec![624.0, 672.0], "routes do not use both lines");
        let gutters = vec![Gutter {
            host: 0,
            axis: Axis::Col,
            index: 0,
            rect: Rect::new(600.0, 0.0, 96.0, 692.0),
        }];
        let d = gutter_demand(&tiles, &[], &links, &gutters);
        assert_eq!(d, vec![8]);
    }
}
