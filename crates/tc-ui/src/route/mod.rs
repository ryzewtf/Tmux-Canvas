//! Orthogonal link routing through the gutters between tiles (plan 2026-12-14-gutter-links, Task 2).
mod lanes;
pub use lanes::{LANE, MAX_LANE, assign_lanes};
mod demand;
pub use demand::{gap_for, gutter_demand};
#[cfg(test)]
pub(crate) mod testkit;

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use tc_layout::TILE_GAP;
use tc_types::{Rect, Side, Vec2};

/// Distance from a tile edge to its gutter line.
pub const GUTTER: f32 = TILE_GAP / 2.0;
/// Closest any link segment may come to an obstacle.
pub const CLEAR: f32 = 8.0;
/// Cost of one turn, in length units.
pub const BEND: f32 = 48.0;

const EPS: f32 = 1e-3;

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// Orthogonal polyline: pts[0] is A's port, pts[last] is B's port; no two consecutive
    /// segments are collinear.
    pub pts: Vec<Vec2>,
    /// Side of A it leaves from.
    pub leave: Side,
    /// Side of B it enters (the sweep's `from`).
    pub enter: Side,
}

/// `a`, `b`: the two tiles' outer rects; `obstacles`: every other blocked rect (other
/// tiles' outer rects, frame header bands). a and b must not be in `obstacles`.
/// `bar_h`: title bar height (port height on left/right sides).
pub fn route(a: Rect, b: Rect, obstacles: &[Rect], bar_h: f32) -> Option<Route> {
    solve(a, b, obstacles, bar_h).0
}

/// For tests and debug: the nodes the last search built (port height fixed at bar_h = 0).
#[cfg(test)]
fn grid_size(a: Rect, b: Rect, obstacles: &[Rect]) -> usize {
    solve(a, b, obstacles, 0.0).1
}

/// The route and the node count of the last grid built.
fn solve(a: Rect, b: Rect, obstacles: &[Rect], bar_h: f32) -> (Option<Route>, usize) {
    // At most |Xs|·|Ys| nodes per port pair, |Xs| <= 2·|all| + 2.
    let inf_obs: Vec<Rect> = obstacles.iter().map(|r| r.inflate(CLEAR)).collect();
    let (inf_a, inf_b) = (a.inflate(CLEAR), b.inflate(CLEAR));
    let mut inf_all = inf_obs.clone();
    inf_all.extend([inf_a, inf_b]);
    // A stub may touch only its own tile: free against obstacles and the other tile, end free against all.
    let stub_ok = |port: Vec2, end: Vec2, other: &Rect| {
        free(port, end, &inf_obs) && !hits(port, end, other) && free(end, end, &inf_all)
    };
    let d = b.center() - a.center();
    let (order_a, order_b) = (side_order(d), side_order(Vec2::new(-d.x, -d.y)));

    let (mut xs0, mut ys0) = (Vec::new(), Vec::new());
    for r in obstacles.iter().chain([&a, &b]) {
        xs0.extend([r.x - GUTTER, r.right() + GUTTER]);
        ys0.extend([r.y - GUTTER, r.bottom() + GUTTER]);
    }

    let mut nodes = 0;
    for sum in 0..=6usize {
        for (ra, &sa) in order_a.iter().enumerate() {
            let Some(rb) = sum.checked_sub(ra).filter(|&rb| rb <= 3) else {
                continue;
            };
            let sb = order_b[rb];
            let len = stub_len(a, sa, b, sb);
            let ea = port(a, sa, bar_h) + normal(sa) * len;
            let eb = port(b, sb, bar_h) + normal(sb) * len;
            let (xs, [ia, ib]) = lines(&xs0, [ea.x, eb.x]);
            let (ys, [ja, jb]) = lines(&ys0, [ea.y, eb.y]);
            nodes = xs.len() * ys.len();
            // Stub ends snapped onto the grid (moved <= EPS); ports follow so stubs stay axis-aligned.
            let (ea, eb) = (Vec2::new(xs[ia], ys[ja]), Vec2::new(xs[ib], ys[jb]));
            let (pa, pb) = (port_at(a, sa, ea), port_at(b, sb, eb));
            if !stub_ok(pa, ea, &inf_b) || !stub_ok(pb, eb, &inf_a) {
                continue;
            }
            let mut free_n = Vec::with_capacity(nodes);
            for &x in &xs {
                for &y in &ys {
                    let p = Vec2::new(x, y);
                    free_n.push(free(p, p, &inf_all));
                }
            }
            let g = Grid {
                xs,
                ys,
                free: free_n,
            };
            let Some(path) = search(&g, &inf_all, (ia, ja), heading(sa), (ib, jb), sb) else {
                continue;
            };
            let mut pts = vec![pa];
            pts.extend(path);
            pts.push(pb);
            let pts = simplify(pts);
            if pts.len() >= 2 {
                let r = Route {
                    pts,
                    leave: sa,
                    enter: sb,
                };
                return (Some(r), nodes);
            }
        }
    }
    (None, nodes)
}

/// Sides ordered by how directly they face `d`: primary, secondary, then Right, Left, Bottom, Top.
fn side_order(d: Vec2) -> [Side; 4] {
    let h = if d.x >= 0.0 { Side::Right } else { Side::Left };
    let v = if d.y >= 0.0 { Side::Bottom } else { Side::Top };
    let (p, s) = if d.x.abs() >= d.y.abs() {
        (h, v)
    } else {
        (v, h)
    };
    let mut out = [p, s, p, p];
    let mut k = 2;
    for side in [Side::Right, Side::Left, Side::Bottom, Side::Top] {
        if side != p && side != s {
            out[k] = side;
            k += 1;
        }
    }
    out
}

/// Heading index: L 0, R 1, U 2, D 3; the opposite heading is `h ^ 1`.
fn heading(s: Side) -> usize {
    match s {
        Side::Left => 0,
        Side::Right => 1,
        Side::Top => 2,
        Side::Bottom => 3,
    }
}

fn normal(s: Side) -> Vec2 {
    match s {
        Side::Left => Vec2::new(-1.0, 0.0),
        Side::Right => Vec2::new(1.0, 0.0),
        Side::Top => Vec2::new(0.0, -1.0),
        Side::Bottom => Vec2::new(0.0, 1.0),
    }
}

fn port(r: Rect, s: Side, bar_h: f32) -> Vec2 {
    // Clamped so tiles shorter than half a bar still get a port on their edge.
    let y = r.y + (bar_h / 2.0).clamp(0.0, r.h.max(0.0));
    match s {
        Side::Left => Vec2::new(r.x, y),
        Side::Right => Vec2::new(r.right(), y),
        Side::Top => Vec2::new(r.center().x, r.y),
        Side::Bottom => Vec2::new(r.center().x, r.bottom()),
    }
}

/// GUTTER, or half the gap between facing sides too close for two such stubs: overshooting
/// stubs would need a U-turn, so the path would detour to another gutter and back.
fn stub_len(a: Rect, sa: Side, b: Rect, sb: Side) -> f32 {
    let gap = match (sa, sb) {
        (Side::Right, Side::Left) => b.x - a.right(),
        (Side::Left, Side::Right) => a.x - b.right(),
        (Side::Bottom, Side::Top) => b.y - a.bottom(),
        (Side::Top, Side::Bottom) => a.y - b.bottom(),
        _ => return GUTTER,
    };
    if gap > 0.0 {
        GUTTER.min(gap / 2.0)
    } else {
        GUTTER
    }
}

/// The port on side `s` whose stub ends at `end`.
fn port_at(r: Rect, s: Side, end: Vec2) -> Vec2 {
    match s {
        Side::Left => Vec2::new(r.x, end.y),
        Side::Right => Vec2::new(r.right(), end.y),
        Side::Top => Vec2::new(end.x, r.y),
        Side::Bottom => Vec2::new(end.x, r.bottom()),
    }
}

/// Whether the axis-aligned segment p-q (or point) enters the open interior of `r`.
fn hits(p: Vec2, q: Vec2, r: &Rect) -> bool {
    let (x0, x1) = (p.x.min(q.x), p.x.max(q.x));
    let (y0, y1) = (p.y.min(q.y), p.y.max(q.y));
    x0 < r.right() && r.x < x1 && y0 < r.bottom() && r.y < y1
}

fn free(p: Vec2, q: Vec2, inflated: &[Rect]) -> bool {
    !inflated.iter().any(|r| hits(p, q, r))
}

/// Sorted lines deduped within EPS; the two stub-end values overwrite the line they merged
/// into, so the stub ends are exact grid coordinates. Returns their indices.
fn lines(base: &[f32], s: [f32; 2]) -> (Vec<f32>, [usize; 2]) {
    let mut v: Vec<f32> = base.iter().copied().chain(s).collect();
    v.sort_by(f32::total_cmp);
    let mut out: Vec<f32> = Vec::with_capacity(v.len());
    for x in v {
        if out.last().is_none_or(|&l| x - l > EPS) {
            out.push(x);
        }
    }
    let idx = s.map(|x| out.partition_point(|&k| k <= x).saturating_sub(1));
    for (&i, x) in idx.iter().zip(s) {
        out[i] = x;
    }
    (out, idx)
}

struct Grid {
    xs: Vec<f32>,
    ys: Vec<f32>,
    free: Vec<bool>,
}

/// Min-heap entry: (cost, state).
struct Item(f32, usize);

impl Ord for Item {
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
    }
}

impl PartialOrd for Item {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl PartialEq for Item {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}

impl Eq for Item {}

/// Dijkstra over (node, heading) from `start` heading `h0` to `goal`, entered through `side_b`.
/// Returns the node points from start to goal.
fn search(
    g: &Grid,
    inflated: &[Rect],
    start: (usize, usize),
    h0: usize,
    goal: (usize, usize),
    side_b: Side,
) -> Option<Vec<Vec2>> {
    let (nx, ny) = (g.xs.len(), g.ys.len());
    if !g.free[start.0 * ny + start.1] || !g.free[goal.0 * ny + goal.1] {
        return None;
    }
    // Final stub runs into B, i.e. along -normal(side_b); arriving along +normal would be a U-turn.
    let (h_away, h_in) = (heading(side_b), heading(side_b) ^ 1);
    let state = |i: usize, j: usize, h: usize| (i * ny + j) * 4 + h;
    let mut dist = vec![f32::INFINITY; nx * ny * 4];
    let mut prev = vec![usize::MAX; nx * ny * 4];
    let mut heap = BinaryHeap::new();
    let s0 = state(start.0, start.1, h0);
    dist[s0] = 0.0;
    heap.push(Item(0.0, s0));
    let mut best: Option<(f32, usize)> = None;
    while let Some(Item(c, s)) = heap.pop() {
        if c > dist[s] {
            continue;
        }
        if best.is_some_and(|(bc, _)| c >= bc) {
            break;
        }
        let (node, h) = (s / 4, s % 4);
        let (i, j) = (node / ny, node % ny);
        if (i, j) == goal && h != h_away {
            let total = c + if h == h_in { 0.0 } else { BEND };
            if best.is_none_or(|(bc, _)| total < bc) {
                best = Some((total, s));
            }
        }
        let p = Vec2::new(g.xs[i], g.ys[j]);
        for nh in 0..4 {
            if nh == h ^ 1 {
                continue; // no U-turns
            }
            let next = match nh {
                0 => i.checked_sub(1).map(|ni| (ni, j)),
                1 => Some((i + 1, j)),
                2 => j.checked_sub(1).map(|nj| (i, nj)),
                _ => Some((i, j + 1)),
            };
            let Some((ni, nj)) = next else { continue };
            if ni >= nx || nj >= ny || !g.free[ni * ny + nj] {
                continue;
            }
            let q = Vec2::new(g.xs[ni], g.ys[nj]);
            if !free(p, q, inflated) {
                continue;
            }
            let nc = c + (q - p).len() + if nh == h { 0.0 } else { BEND };
            let ns = state(ni, nj, nh);
            if nc < dist[ns] {
                dist[ns] = nc;
                prev[ns] = s;
                heap.push(Item(nc, ns));
            }
        }
    }
    let (_, mut s) = best?;
    let mut out = Vec::new();
    loop {
        let node = s / 4;
        out.push(Vec2::new(g.xs[node / ny], g.ys[node % ny]));
        if prev[s] == usize::MAX {
            break;
        }
        s = prev[s];
    }
    out.reverse();
    Some(out)
}

/// True iff `r` meets the Guarantee: axis-aligned; pts[0] on a's `leave` edge and the last
/// point on b's `enter` edge; both stubs run outward; every segment keeps CLEAR from `others`,
/// and from a and b except along that tile's own stub.
pub(crate) fn is_clear(r: &Route, a: Rect, b: Rect, others: &[Rect]) -> bool {
    check(r, a, b, others).is_ok()
}

/// `is_clear` with the reason it fails (shared by `is_clear` and the tests' `assert_clear`).
fn check(r: &Route, a: Rect, b: Rect, others: &[Rect]) -> Result<(), String> {
    let p = &r.pts;
    if p.len() < 2 {
        return Err(format!("route has fewer than 2 points: {r:?}"));
    }
    if let Some(w) = p
        .windows(2)
        .find(|w| (w[0].x - w[1].x).abs() >= EPS && (w[0].y - w[1].y).abs() >= EPS)
    {
        let (u, v) = (w[0], w[1]);
        return Err(format!(
            "segment {u:?} -> {v:?} is not axis-aligned in {r:?}"
        ));
    }
    let (first, last) = (p[0], p[p.len() - 1]);
    if !on_side(first, a, r.leave) {
        let s = r.leave;
        return Err(format!(
            "first point {first:?} is not on A's {s:?} edge (A = {a:?}) in {r:?}"
        ));
    }
    if !on_side(last, b, r.enter) {
        let s = r.enter;
        return Err(format!(
            "last point {last:?} is not on B's {s:?} edge (B = {b:?}) in {r:?}"
        ));
    }
    // A's stub may touch A only, B's stub may touch B only; everything else keeps CLEAR.
    let cut_a =
        trim(p, r.leave).ok_or_else(|| format!("A's stub does not run outward in {r:?}"))?;
    let rev: Vec<Vec2> = p.iter().rev().copied().collect();
    let cut_b =
        trim(&rev, r.enter).ok_or_else(|| format!("B's stub does not run outward in {r:?}"))?;
    for o in others {
        keeps_clear(p, *o, "an obstacle", r)?;
    }
    keeps_clear(&cut_a, a, "A (outside A's stub)", r)?;
    keeps_clear(&cut_b, b, "B (outside B's stub)", r)
}

/// On the side's edge segment (ports may slide along the side).
fn on_side(p: Vec2, r: Rect, s: Side) -> bool {
    let along_y = (r.y - EPS..=r.bottom() + EPS).contains(&p.y);
    let along_x = (r.x - EPS..=r.right() + EPS).contains(&p.x);
    match s {
        Side::Left => (p.x - r.x).abs() < EPS && along_y,
        Side::Right => (p.x - r.right()).abs() < EPS && along_y,
        Side::Top => (p.y - r.y).abs() < EPS && along_x,
        Side::Bottom => (p.y - r.bottom()).abs() < EPS && along_x,
    }
}

/// None unless the first segment runs outward along `side`'s normal; else `p` minus its first GUTTER.
fn trim(p: &[Vec2], side: Side) -> Option<Vec<Vec2>> {
    let (n, d) = (normal(side), p[1] - p[0]);
    let len = d.len();
    if len <= EPS || d.x * n.x + d.y * n.y < len - EPS {
        return None;
    }
    let mut out = p.to_vec();
    out[0] = p[0] + n * len.min(GUTTER);
    Some(out)
}

fn keeps_clear(p: &[Vec2], rect: Rect, what: &str, r: &Route) -> Result<(), String> {
    let o = rect.inflate(CLEAR - EPS);
    match p.windows(2).find(|w| hits(w[0], w[1], &o)) {
        Some(w) => {
            let (u, v) = (w[0], w[1]);
            Err(format!(
                "segment {u:?} -> {v:?} comes closer than CLEAR to {what} {rect:?} in {r:?}"
            ))
        }
        None => Ok(()),
    }
}

/// Drops repeated points and middle points of collinear runs.
fn simplify(pts: Vec<Vec2>) -> Vec<Vec2> {
    let mut out: Vec<Vec2> = Vec::with_capacity(pts.len());
    for p in pts {
        while out.len() >= 2 {
            let (u, v) = (out[out.len() - 2], out[out.len() - 1]);
            if (u.x == v.x && v.x == p.x) || (u.y == v.y && v.y == p.y) {
                out.pop();
            } else {
                break;
            }
        }
        if out.last() != Some(&p) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::testkit::{assert_clear, grid};
    use super::*;

    const BAR: f32 = 28.0;

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn range(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (hi - lo) * (self.next() >> 40) as f32 / (1u64 << 24) as f32
        }
    }

    fn others(g: &[Rect], skip: &[usize]) -> Vec<Rect> {
        g.iter()
            .enumerate()
            .filter(|(k, _)| !skip.contains(k))
            .map(|(_, r)| *r)
            .collect()
    }

    #[test]
    fn side_by_side_is_one_straight_piece() {
        let g = grid(1, 2, 400.0, 300.0);
        let (a, b) = (g[0], g[1]);
        let r = route(a, b, &[], BAR).expect("route");
        let y = a.y + BAR / 2.0;
        assert_eq!(r.pts, vec![Vec2::new(a.right(), y), Vec2::new(b.x, y)]);
        assert_eq!((r.leave, r.enter), (Side::Right, Side::Left));
        assert_clear(&r, a, b, &[]);
    }

    #[test]
    fn diagonal_runs_up_the_gutter() {
        let g = grid(2, 2, 400.0, 300.0);
        let (a, b) = (g[2], g[1]);
        let obs = others(&g, &[2, 1]);
        let r = route(a, b, &obs, BAR).expect("route");
        assert_eq!((r.leave, r.enter), (Side::Right, Side::Left));
        assert_eq!(r.pts.len(), 4, "{r:?}");
        let x = a.right() + GUTTER;
        assert_eq!((r.pts[1].x, r.pts[2].x), (x, x), "{r:?}");
        assert_clear(&r, a, b, &obs);
    }

    #[test]
    fn below_goes_through_the_row_gutter() {
        let g = grid(2, 2, 300.0, 520.0);
        let (a, b) = (g[0], g[3]);
        let obs = others(&g, &[0, 3]);
        let r = route(a, b, &obs, BAR).expect("route");
        assert_eq!((r.leave, r.enter), (Side::Bottom, Side::Top));
        assert_eq!(r.pts.len(), 4, "{r:?}");
        let y = a.bottom() + GUTTER;
        assert_eq!((r.pts[1].y, r.pts[2].y), (y, y), "{r:?}");
        assert_clear(&r, a, b, &obs);
    }

    #[test]
    fn blocked_straight_line_detours() {
        let g = grid(1, 3, 400.0, 300.0);
        let (a, x, b) = (g[0], g[1], g[2]);
        let r = route(a, b, &[x], BAR).expect("route");
        assert_clear(&r, a, b, &[x]);
        for p in &r.pts {
            assert!(
                x.distance_to(*p) >= CLEAR - EPS,
                "{p:?} inside inflate(X): {r:?}"
            );
        }
    }

    /// A flow-like layout: 2-5 rows x 2-5 cols of tiles scaled 0.5-1.5 (so columns misalign
    /// between rows), rows TILE_GAP apart, plus free tiles right of it. `tight` packs the free
    /// tiles 0..60 apart (never overlapping) instead of >= TILE_GAP. Half the layouts are zoomed
    /// far out (title bar grown 14 up into the gap). Returns (tiles, frame header band, bar_h).
    fn layout(rng: &mut Rng, tight: bool) -> (Vec<Rect>, Rect, f32) {
        let (rows, cols) = (2 + rng.below(4), 2 + rng.below(4));
        let grow = if rng.below(2) == 0 { 0.0 } else { 14.0 };
        let mut tiles = Vec::new();
        let mut y = 0.0f32;
        for _ in 0..rows {
            let (mut x, mut row_h) = (0.0f32, 0.0f32);
            for _ in 0..cols {
                let s = rng.range(0.5, 1.5);
                let (w, h) = (400.0 * s, 300.0 * s * rng.range(0.8, 1.2));
                tiles.push(Rect::new(x, y, w, h));
                x += w + TILE_GAP;
                row_h = row_h.max(h);
            }
            y += row_h + TILE_GAP;
        }
        let grid_right = tiles.iter().map(|r| r.right()).fold(0.0, f32::max);
        let mut fy = 0.0f32;
        for _ in 0..rng.below(if tight { 4 } else { 3 }) {
            let (w, h) = (rng.range(150.0, 400.0), rng.range(100.0, 300.0));
            let fx = grid_right
                + if tight {
                    rng.range(0.0, 60.0)
                } else {
                    TILE_GAP + rng.range(0.0, 200.0)
                };
            tiles.push(Rect::new(fx, fy, w, h));
            // + grow: the title growth below must not make stacked free tiles overlap.
            fy += h + if tight {
                grow + rng.range(0.0, 60.0)
            } else {
                TILE_GAP + rng.range(0.0, 100.0)
            };
        }
        for r in &mut tiles {
            r.y -= grow;
            r.h += grow;
        }
        let header = Rect::new(0.0, -grow - 6.0 - 28.0, grid_right, 28.0);
        (tiles, header, BAR + grow)
    }

    /// Two distinct tile indices below n.
    fn pair(rng: &mut Rng, n: usize) -> (usize, usize) {
        let i = rng.below(n);
        let mut j = rng.below(n - 1);
        if j >= i {
            j += 1;
        }
        (i, j)
    }

    #[test]
    fn routes_never_enter_a_tile_fuzz() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let (mut some, mut total) = (0usize, 0usize);
        for _ in 0..200 {
            let (tiles, header, bar_h) = layout(&mut rng, false);
            for _ in 0..4 {
                let (i, j) = pair(&mut rng, tiles.len());
                let mut obs = others(&tiles, &[i, j]);
                obs.push(header);
                total += 1;
                if let Some(r) = route(tiles[i], tiles[j], &obs, bar_h) {
                    assert_clear(&r, tiles[i], tiles[j], &obs);
                    some += 1;
                }
            }
        }
        assert!(some * 100 >= total * 99, "only {some}/{total} routed");
    }

    /// Routes all `pairs` of `tiles` (+ `header`), spreads them into lanes, and checks every
    /// route still meets the Guarantee. Returns (routes before lanes, after lanes).
    fn lanes_clear(
        tiles: &[Rect],
        header: Rect,
        bar_h: f32,
        pairs: &[(usize, usize)],
    ) -> (Vec<Route>, Vec<Route>) {
        let mut all = tiles.to_vec();
        all.push(header);
        let (mut rs, mut ends) = (Vec::new(), Vec::new());
        for &(i, j) in pairs {
            let mut obs = others(tiles, &[i, j]);
            obs.push(header);
            if let Some(r) = route(tiles[i], tiles[j], &obs, bar_h) {
                assert_clear(&r, tiles[i], tiles[j], &obs);
                rs.push(r);
                ends.push((tiles[i], tiles[j]));
            }
        }
        let before = rs.clone();
        assign_lanes(&mut rs, &ends, &all);
        for (r, &(a, b)) in rs.iter().zip(&ends) {
            let obs: Vec<Rect> = all.iter().copied().filter(|o| *o != a && *o != b).collect();
            assert_clear(r, a, b, &obs);
        }
        (before, rs)
    }

    #[test]
    fn lanes_never_break_clearance_fuzz() {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let mut moved = 0usize;
        for _ in 0..200 {
            let (tiles, header, bar_h) = layout(&mut rng, true);
            let pairs: Vec<(usize, usize)> = (0..3 + rng.below(4))
                .map(|_| pair(&mut rng, tiles.len()))
                .collect();
            let (before, after) = lanes_clear(&tiles, header, bar_h, &pairs);
            moved += before.iter().zip(&after).filter(|(x, y)| x != y).count();
        }
        assert!(
            moved > 0,
            "no route ever took a lane: the fuzz does not exercise lanes"
        );

        // A and X are 32 apart, so A's gutter line y = 224 runs only CLEAR above X. Both links
        // leave A's bottom and share that line; a lane below it would pass within 4 of X.
        let a = Rect::new(0.0, 0.0, 300.0, 200.0);
        let x = Rect::new(0.0, 232.0, 300.0, 200.0);
        let b1 = Rect::new(348.0, 464.0, 300.0, 200.0);
        let b2 = Rect::new(348.0, 712.0, 300.0, 200.0);
        let tiles = [a, x, b1, b2];
        let far = Rect::new(-2000.0, -2000.0, 10.0, 10.0);
        let (before, after) = lanes_clear(&tiles, far, BAR, &[(0, 2), (0, 3)]);
        assert_eq!(before.len(), 2);
        let corner = Vec2::new(150.0, 224.0);
        assert!(before.iter().all(|r| r.pts.contains(&corner)), "{before:?}");
        assert_ne!(
            after[0].pts[1].y, after[1].pts[1].y,
            "still one lane: {after:?}"
        );
    }

    #[test]
    fn zoomed_out_title_growth_is_respected() {
        let mut g = grid(2, 2, 400.0, 300.0);
        for r in &mut g {
            r.y -= 14.0;
            r.h += 14.0;
        }
        for i in 0..4 {
            for j in (0..4).filter(|&j| j != i) {
                let obs = others(&g, &[i, j]);
                let r =
                    route(g[i], g[j], &obs, 42.0).unwrap_or_else(|| panic!("no route {i} -> {j}"));
                assert_clear(&r, g[i], g[j], &obs);
            }
        }
    }

    /// Title growth leaves less than two GUTTER stubs between facing tiles: the link must still
    /// go straight across, not out to the next gutter and back.
    #[test]
    fn narrowed_gap_has_no_detour() {
        for gap in [16.0, 32.0, 34.0, 44.0, 47.9, 48.0, 80.0] {
            let a = Rect::new(0.0, 0.0, 400.0, 300.0);
            let below = Rect::new(0.0, 300.0 + gap, 400.0, 300.0);
            let right = Rect::new(400.0 + gap, 0.0, 400.0, 300.0);
            for (a, b) in [(a, below), (below, a), (a, right), (right, a)] {
                let r = route(a, b, &[], BAR).expect("route");
                assert_eq!(r.pts.len(), 2, "gap {gap}: {r:?}");
                assert_clear(&r, a, b, &[]);
            }
            // Not aligned: one jog, in the middle of the gap.
            let b = Rect::new(100.0, 300.0 + gap, 400.0, 300.0);
            let r = route(a, b, &[], BAR).expect("route");
            assert_eq!(r.pts.len(), 4, "gap {gap}: {r:?}");
            assert_clear(&r, a, b, &[]);
        }
    }

    #[test]
    fn overlapping_tiles_never_panic() {
        let a = Rect::new(0.0, 0.0, 300.0, 200.0);
        let b = Rect::new(400.0, 0.0, 300.0, 200.0);
        let c = Rect::new(500.0, 100.0, 300.0, 200.0); // overlaps B
        let d = Rect::new(280.0, 0.0, 60.0, 60.0); // holds A's right port
        let z = Rect::new(1000.0, 1000.0, 0.0, 0.0); // zero size
        let cases: [(Rect, Rect, Vec<Rect>); 7] = [
            (a, b, vec![c, d]),
            (b, a, vec![c, d]),
            (a, c, vec![b, d]),
            (c, b, vec![a, d]),
            (a, a, vec![]),
            (a, z, vec![b, c, d]),
            (z, z, vec![a]),
        ];
        for (a, b, obs) in cases {
            if let Some(r) = route(a, b, &obs, 42.0) {
                assert_clear(&r, a, b, &obs);
            }
        }
    }

    #[test]
    fn crowded_canvas_is_bounded() {
        let g = grid(8, 8, 400.0, 300.0);
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        for _ in 0..10 {
            let i = rng.below(64);
            let mut j = rng.below(63);
            if j >= i {
                j += 1;
            }
            let obs = others(&g, &[i, j]);
            let r = route(g[i], g[j], &obs, BAR).unwrap_or_else(|| panic!("no route {i} -> {j}"));
            assert_clear(&r, g[i], g[j], &obs);
            let n = grid_size(g[i], g[j], &obs);
            assert!(n <= (2 * 66 + 4) * (2 * 66 + 4), "grid has {n} nodes");
        }
    }
}
