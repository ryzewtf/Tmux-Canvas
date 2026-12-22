//! Lanes for shared gutters (Task 3).
use super::{CLEAR, GUTTER, Route, is_clear};
use tc_types::{Rect, Vec2};

pub const LANE: f32 = 8.0;
pub const MAX_LANE: f32 = GUTTER - CLEAR;
const EPS: f32 = 1e-3;

struct Seg {
    route: usize,
    idx: usize,
    vertical: bool,
    at: f32,
    lo: f32,
    hi: f32,
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn vertical(a: Vec2, b: Vec2) -> bool {
    (a.x - b.x).abs() < EPS
}

fn collinear(a: Vec2, b: Vec2, c: Vec2) -> bool {
    (vertical(a, b) && vertical(b, c)) || ((a.y - b.y).abs() < EPS && (b.y - c.y).abs() < EPS)
}

/// A set of collinear segments of different routes whose spans chain-overlap (one lane group).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    pub vertical: bool,
    /// x of a vertical line, y of a horizontal one.
    pub coord: f32,
    /// Union span along the line.
    pub lo: f32,
    pub hi: f32,
    /// Number of segments in the group.
    pub members: usize,
}

/// The groups `assign_lanes` spreads, singletons included.
pub(crate) fn groups(routes: &[Route]) -> Vec<Group> {
    let (segs, gs) = grouping(routes);
    gs.iter().map(|g| group(&segs, g)).collect()
}

/// Every segment of `routes` and its groups (indices into it, in (route, idx) order):
/// segments of different routes on one line whose spans overlap (touching ends don't).
fn grouping(routes: &[Route]) -> (Vec<Seg>, Vec<Vec<usize>>) {
    let mut segs = Vec::new();
    for (ri, r) in routes.iter().enumerate() {
        for (idx, w) in r.pts.windows(2).enumerate() {
            let (a, b) = (w[0], w[1]);
            let v = vertical(a, b);
            let (at, s, e) = if v { (a.x, a.y, b.y) } else { (a.y, a.x, b.x) };
            segs.push(Seg {
                route: ri,
                idx,
                vertical: v,
                at,
                lo: s.min(e),
                hi: s.max(e),
            });
        }
    }
    let mut parent: Vec<usize> = (0..segs.len()).collect();
    for (i, s) in segs.iter().enumerate() {
        for (j, t) in segs.iter().enumerate().skip(i + 1) {
            if s.route != t.route
                && s.vertical == t.vertical
                && (s.at - t.at).abs() < EPS
                && s.lo < t.hi - EPS
                && t.lo < s.hi - EPS
            {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); segs.len()];
    for i in 0..parent.len() {
        let root = find(&mut parent, i);
        groups[root].push(i); // pushed in (route, idx) order
    }
    groups.retain(|g| !g.is_empty());
    (segs, groups)
}

fn group(segs: &[Seg], g: &[usize]) -> Group {
    Group {
        vertical: segs[g[0]].vertical,
        coord: segs[g[0]].at,
        lo: g.iter().map(|&s| segs[s].lo).fold(f32::INFINITY, f32::min),
        hi: g
            .iter()
            .map(|&s| segs[s].hi)
            .fold(f32::NEG_INFINITY, f32::max),
        members: g.len(),
    }
}

/// The free room across `g`'s line: up to the nearest wall beside its span on each side, a wall
/// being an obstacle inflated by CLEAR or an `[across_lo, across_hi, along_lo, along_hi]` from
/// `lines`; never narrower than coord ± MAX_LANE, so a TILE_GAP gutter keeps its old lanes. A
/// wall across the line itself (the tile a port stub leaves) leaves just coord ± MAX_LANE.
fn room(g: &Group, obstacles: &[Rect], lines: impl Iterator<Item = [f32; 4]>) -> (f32, f32) {
    let rects = obstacles.iter().map(|o| {
        let o = o.inflate(CLEAR);
        if g.vertical {
            [o.x, o.right(), o.y, o.bottom()]
        } else {
            [o.y, o.bottom(), o.x, o.right()]
        }
    });
    let (mut lo, mut hi) = (f32::NEG_INFINITY, f32::INFINITY);
    for [a, b, s, e] in rects.chain(lines) {
        if s >= g.hi - EPS || e <= g.lo + EPS {
            continue;
        }
        if b <= g.coord + EPS {
            lo = lo.max(b);
        } else if a >= g.coord - EPS {
            hi = hi.min(a);
        } else {
            (lo, hi) = (lo.max(g.coord), hi.min(g.coord));
        }
    }
    (lo.min(g.coord - MAX_LANE), hi.max(g.coord + MAX_LANE))
}

/// Spreads collinear, overlapping segments of different routes into lanes LANE apart, centred
/// in the free room across their line (see `room`), else on the line with |offset| <= MAX_LANE;
/// keeps every route connected.
/// `ends[i]` = (a, b) outer rects of routes[i]'s tiles; `obstacles` = every blocked rect (all
/// tile outer rects incl. the ends, and frame header bands). For route i, rects equal to
/// ends[i].0/.1 are its own tiles, the rest are others. A group of lanes is only taken when
/// every route in it still passes `is_clear`; otherwise narrower or one-sided lanes are tried,
/// and a group that fits none stays on its line.
pub fn assign_lanes(routes: &mut [Route], ends: &[(Rect, Rect)], obstacles: &[Rect]) {
    let (segs, groups) = grouping(routes);
    let mut groups: Vec<Vec<usize>> = groups.into_iter().filter(|g| g.len() > 1).collect();
    // Long runs first: short stubs then order themselves around the lanes already taken.
    let span = |g: &Vec<usize>| {
        g.iter()
            .map(|&s| segs[s].hi - segs[s].lo)
            .fold(0.0, f32::max)
    };
    groups.sort_by(|g, h| span(h).total_cmp(&span(g)));
    let others: Vec<Vec<Rect>> = ends
        .iter()
        .map(|&(a, b)| {
            obstacles
                .iter()
                .copied()
                .filter(|o| *o != a && *o != b)
                .collect()
        })
        .collect();
    let mut off: Vec<Vec<f32>> = routes
        .iter()
        .map(|r| vec![0.0; r.pts.len().saturating_sub(1)])
        .collect();
    for g in &groups {
        let runs: Vec<Run> = g
            .iter()
            .map(|&s| {
                let sg = &segs[s];
                run(
                    &shifted(&routes[sg.route].pts, &off[sg.route]),
                    sg.idx,
                    sg.vertical,
                )
            })
            .collect();
        let order = lane_order(&runs);
        let mut members: Vec<usize> = g.iter().map(|&s| segs[s].route).collect();
        members.sort_unstable();
        members.dedup();
        // Other parallel segments (where they are now) are walls LANE off, so a group never
        // centres onto a neighbour's line.
        let gr = group(&segs, g);
        let walls = segs
            .iter()
            .enumerate()
            .filter(|&(s, t)| t.vertical == gr.vertical && !g.contains(&s))
            .map(|(_, t)| {
                let at = t.at + off[t.route][t.idx];
                [at - LANE, at + LANE, t.lo, t.hi]
            });
        let (lo, hi) = room(&gr, obstacles, walls);
        let shift = (lo + hi) / 2.0 - gr.coord;
        let mid = (g.len() - 1) as f32 / 2.0;
        let centred: Vec<f32> = (0..g.len())
            .map(|i| shift + (i as f32 - mid) * LANE)
            .collect();
        // Members whose spans overlap must not share an offset (a clamped candidate would).
        let overlap = |i: usize, j: usize| {
            let (s, t) = (&segs[g[i]], &segs[g[j]]);
            s.lo < t.hi - EPS && t.lo < s.hi - EPS
        };
        for cand in std::iter::once(centred).chain(candidates(g.len())) {
            let shared = (0..order.len()).any(|i| {
                (i + 1..order.len())
                    .any(|j| (cand[i] - cand[j]).abs() < EPS && overlap(order[i], order[j]))
            });
            if shared {
                continue;
            }
            for (&k, &o) in order.iter().zip(&cand) {
                off[segs[g[k]].route][segs[g[k]].idx] = o;
            }
            if members
                .iter()
                .all(|&r| fits(&routes[r], &off[r], ends[r], &others[r]))
            {
                break;
            }
            for &s in g {
                off[segs[s].route][segs[s].idx] = 0.0;
            }
        }
    }
    for (r, o) in routes.iter_mut().zip(&off) {
        if o.iter().any(|&v| v != 0.0) {
            r.pts = cleaned(shifted(&r.pts, o));
        }
    }
}

/// Fallback lane offsets, best first: centred on the line LANE apart (clamped, so a sixth link reuses the
/// outer lane; the caller skips it when the two reusers overlap), all to one side LANE apart, then the same LANE/2 apart; the caller falls back to 0.
fn candidates(n: usize) -> Vec<Vec<f32>> {
    let mut out = Vec::new();
    for sp in [LANE, LANE / 2.0] {
        let lanes = |c: f32| (0..n).map(move |i| (i as f32 - c) * sp);
        out.push(
            lanes((n - 1) as f32 / 2.0)
                .map(|o| o.clamp(-MAX_LANE, MAX_LANE))
                .collect(),
        );
        for c in [(n - 1) as f32, 0.0] {
            let v: Vec<f32> = lanes(c).collect();
            if v.iter().all(|o| o.abs() <= MAX_LANE + EPS) {
                out.push(v);
            }
        }
    }
    out
}

/// Whether route `r` with lane offsets `o` still meets the Guarantee and keeps its shape.
fn fits(r: &Route, o: &[f32], (a, b): (Rect, Rect), others: &[Rect]) -> bool {
    let raw = shifted(&r.pts, o);
    // A lane may stretch or shrink a leg, never flip it back over itself.
    let kept = r.pts.windows(2).zip(raw.windows(2)).all(|(u, v)| {
        let (d, e) = (u[1] - u[0], v[1] - v[0]);
        d.x * e.x + d.y * e.y >= -EPS
    });
    let moved = Route {
        pts: cleaned(raw),
        leave: r.leave,
        enter: r.enter,
    };
    kept && is_clear(&moved, a, b, others)
}

/// Each point moves by its vertical neighbour's offset in x and its horizontal neighbour's in
/// y: corners land on the crossing, end points slide along their side. Same length as `pts`.
fn shifted(pts: &[Vec2], o: &[f32]) -> Vec<Vec2> {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (mut dx, mut dy) = (None, None);
            for s in [i.checked_sub(1), (i + 1 < n).then_some(i)]
                .into_iter()
                .flatten()
            {
                if vertical(pts[s], pts[s + 1]) {
                    dx = dx.or(Some(o[s]));
                } else {
                    dy = dy.or(Some(o[s]));
                }
            }
            pts[i] + Vec2::new(dx.unwrap_or(0.0), dy.unwrap_or(0.0))
        })
        .collect()
}

/// A short jog between two shifted lanes can collapse: drop repeats and collinear points.
fn cleaned(raw: Vec<Vec2>) -> Vec<Vec2> {
    let mut pts: Vec<Vec2> = Vec::with_capacity(raw.len());
    for p in raw {
        if pts
            .last()
            .is_some_and(|q| vertical(*q, p) && (q.y - p.y).abs() < EPS)
        {
            continue;
        }
        while pts.len() >= 2 && collinear(pts[pts.len() - 2], pts[pts.len() - 1], p) {
            pts.pop();
        }
        pts.push(p);
    }
    pts
}

/// A group member's span along its line and, at each end, where the route turns off it and
/// which way across the line (-1/+1; 0 at a port).
struct Run {
    lo: f32,
    hi: f32,
    turns: [(f32, i32); 2],
}

/// Segment `i` of `pts` (already laned by earlier groups).
fn run(pts: &[Vec2], i: usize, vertical: bool) -> Run {
    let split = |p: Vec2| if vertical { (p.y, p.x) } else { (p.x, p.y) };
    let turn = |end: usize, next: Option<usize>| {
        let (along, across) = split(pts[end]);
        let d = next.map_or(0.0, |k| split(pts[k]).1 - across);
        (
            along,
            if d > EPS {
                1
            } else if d < -EPS {
                -1
            } else {
                0
            },
        )
    };
    let turns = [
        turn(i, i.checked_sub(1)),
        turn(i + 1, (i + 2 < pts.len()).then_some(i + 2)),
    ];
    Run {
        lo: turns[0].0.min(turns[1].0),
        hi: turns[0].0.max(turns[1].0),
        turns,
    }
}

/// The side of `t` that `s` wants: a turn off `s` strictly inside `t`'s span crosses `t`
/// unless `s` lies on the side it turns to.
fn want(s: &Run, t: &Run) -> i32 {
    s.turns
        .iter()
        .filter(|(at, _)| *at > t.lo + EPS && *at < t.hi - EPS)
        .map(|(_, d)| d)
        .sum::<i32>()
        .signum()
}

/// Member indices from the most negative lane to the most positive: each run goes before every
/// run it must lie on the negative side of; ties keep route order, and a cycle (a crossing
/// that can't be avoided) takes the first left.
fn lane_order(runs: &[Run]) -> Vec<usize> {
    let before = |i: usize, j: usize| want(&runs[i], &runs[j]) < want(&runs[j], &runs[i]);
    let mut left: Vec<usize> = (0..runs.len()).collect();
    let mut out = Vec::with_capacity(left.len());
    while !left.is_empty() {
        let k = (0..left.len())
            .find(|&k| !left.iter().any(|&j| before(j, left[k])))
            .unwrap_or(0);
        out.push(left.remove(k));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::route;
    use crate::route::testkit::{assert_clear, grid};
    use tc_types::{Rect, Side};

    const BAR_H: f32 = 28.0;

    /// 5 rows x 2 cols of wide tiles: every left→right pair faces Right/Left
    /// (|dx| = 648 >= |dy| <= 592) and runs down the one gutter between the columns.
    fn tiles() -> Vec<Rect> {
        grid(5, 2, 600.0, 100.0)
    }

    fn l(row: usize) -> usize {
        row * 2
    }

    fn r(row: usize) -> usize {
        row * 2 + 1
    }

    fn others(t: &[Rect], a: usize, b: usize) -> Vec<Rect> {
        t.iter()
            .enumerate()
            .filter(|&(i, _)| i != a && i != b)
            .map(|(_, x)| *x)
            .collect()
    }

    fn routed(t: &[Rect], pairs: &[(usize, usize)]) -> Vec<Route> {
        pairs
            .iter()
            .map(|&(a, b)| {
                let rt = route(t[a], t[b], &others(t, a, b), BAR_H).expect("routable");
                assert_clear(&rt, t[a], t[b], &others(t, a, b));
                rt
            })
            .collect()
    }

    /// assign_lanes with every tile as an obstacle.
    fn spread(t: &[Rect], pairs: &[(usize, usize)], rs: &mut [Route]) {
        let ends: Vec<(Rect, Rect)> = pairs.iter().map(|&(a, b)| (t[a], t[b])).collect();
        assign_lanes(rs, &ends, t);
    }

    /// x of the route's vertical run in the gutter around `line`.
    fn gutter_x(rt: &Route, line: f32) -> f32 {
        rt.pts
            .windows(2)
            .find(|w| vertical(w[0], w[1]) && (w[0].x - line).abs() <= MAX_LANE + EPS)
            .unwrap_or_else(|| panic!("no run in the gutter: {:?}", rt.pts))[0]
            .x
    }

    fn five() -> Vec<(usize, usize)> {
        [(0, 2), (1, 3), (2, 4), (3, 0), (4, 1)]
            .iter()
            .map(|&(a, b)| (l(a), r(b)))
            .collect()
    }

    fn on_side(p: Vec2, t: Rect, s: Side) -> bool {
        let in_x = p.x >= t.x - EPS && p.x <= t.right() + EPS;
        let in_y = p.y >= t.y - EPS && p.y <= t.bottom() + EPS;
        match s {
            Side::Left => (p.x - t.x).abs() < EPS && in_y,
            Side::Right => (p.x - t.right()).abs() < EPS && in_y,
            Side::Top => (p.y - t.y).abs() < EPS && in_x,
            Side::Bottom => (p.y - t.bottom()).abs() < EPS && in_x,
        }
    }

    fn assert_connected(rt: &Route, a: Rect, b: Rect) {
        assert!(rt.pts.len() >= 2, "{:?}", rt.pts);
        for w in rt.pts.windows(2) {
            let aligned = vertical(w[0], w[1]) || (w[0].y - w[1].y).abs() < EPS;
            assert!(aligned, "not axis-aligned: {:?}", rt.pts);
        }
        for w in rt.pts.windows(3) {
            assert!(!collinear(w[0], w[1], w[2]), "collinear: {:?}", rt.pts);
        }
        assert!(on_side(rt.pts[0], a, rt.leave), "port A off side: {rt:?}");
        assert!(
            on_side(*rt.pts.last().unwrap(), b, rt.enter),
            "port B off side: {rt:?}"
        );
    }

    #[test]
    fn lanes_spread_and_stay_clear() {
        let t = tiles();
        let line = t[0].right() + GUTTER;
        let pairs = five();
        let mut rs = routed(&t, &pairs);
        for rt in &rs {
            assert!(
                (gutter_x(rt, line) - line).abs() < EPS,
                "shares the line: {rt:?}"
            );
        }
        spread(&t, &pairs, &mut rs);
        for (rt, &(a, b)) in rs.iter().zip(&pairs) {
            assert_clear(rt, t[a], t[b], &others(&t, a, b));
        }
        let mut xs: Vec<f32> = rs.iter().map(|rt| gutter_x(rt, line)).collect();
        xs.sort_by(f32::total_cmp);
        for x in &xs {
            assert!(*x >= line - 16.0 - EPS && *x <= line + 16.0 + EPS, "{xs:?}");
        }
        for w in xs.windows(2) {
            assert!(w[1] - w[0] >= 8.0 - EPS, "lanes too close: {xs:?}");
        }

        // A sixth link (sharing L0's stub and R4's stub too) clamps to the outer lanes.
        let mut pairs6 = pairs.clone();
        pairs6.push((l(0), r(4)));
        let mut rs = routed(&t, &pairs6);
        spread(&t, &pairs6, &mut rs);
        for (rt, &(a, b)) in rs.iter().zip(&pairs6) {
            assert_clear(rt, t[a], t[b], &others(&t, a, b));
        }
        let mut xs: Vec<f32> = rs.iter().map(|rt| gutter_x(rt, line)).collect();
        xs.sort_by(f32::total_cmp);
        assert!((xs[0] - (line - MAX_LANE)).abs() < EPS, "{xs:?}");
        assert!((xs[5] - (line + MAX_LANE)).abs() < EPS, "{xs:?}");
    }

    #[test]
    fn lone_route_is_unchanged() {
        assign_lanes(&mut [], &[], &[]);
        let t = tiles();
        let mut one = routed(&t, &[(l(0), r(4))]);
        let before = one.clone();
        spread(&t, &[(l(0), r(4))], &mut one);
        assert_eq!(one, before);

        // End-to-end runs that only touch at a point are not shared lanes.
        let pairs = [(l(0), r(2)), (l(2), r(4))];
        let mut two = routed(&t, &pairs);
        let before = two.clone();
        spread(&t, &pairs, &mut two);
        assert_eq!(two, before);
    }

    #[test]
    fn lanes_keep_routes_connected() {
        let t = tiles();
        let mut pairs = five();
        pairs.push((l(0), r(4)));
        let mut rs = routed(&t, &pairs);
        spread(&t, &pairs, &mut rs);
        for (rt, &(a, b)) in rs.iter().zip(&pairs) {
            assert_connected(rt, t[a], t[b]);
        }

        // Two identical straight 2-point links: both ports slide, apart by LANE.
        let t = grid(1, 2, 300.0, 200.0);
        let mut rs = routed(&t, &[(0, 1), (0, 1)]);
        assert_eq!(rs[0].pts.len(), 2);
        spread(&t, &[(0, 1), (0, 1)], &mut rs);
        for rt in &rs {
            assert_eq!(rt.pts.len(), 2);
            assert_connected(rt, t[0], t[1]);
        }
        assert!((rs[1].pts[0].y - rs[0].pts[0].y - LANE).abs() < EPS);
    }

    /// K1: five links share L0's right stub; at zoom 1 its port sits bar_h/2 = 14 below the
    /// tile top, so lanes 16 apart from the stub's line would slide a port off the tile.
    #[test]
    fn ports_stay_on_their_side() {
        let t = tiles();
        let pairs: Vec<(usize, usize)> = (0..5).map(|k| (l(0), r(k))).collect();
        let mut rs = routed(&t, &pairs);
        for rt in &rs {
            assert_eq!(
                rt.pts[0],
                Vec2::new(600.0, BAR_H / 2.0),
                "shares L0's stub: {rt:?}"
            );
        }
        spread(&t, &pairs, &mut rs);
        for (rt, &(a, b)) in rs.iter().zip(&pairs) {
            assert_clear(rt, t[a], t[b], &others(&t, a, b));
            assert_connected(rt, t[a], t[b]);
        }
        // Still spread: the five ports take distinct lanes on L0's side.
        let mut ys: Vec<f32> = rs.iter().map(|rt| rt.pts[0].y).collect();
        ys.sort_by(f32::total_cmp);
        for w in ys.windows(2) {
            assert!(
                w[1] - w[0] >= LANE / 2.0 - EPS,
                "ports share a lane: {ys:?}"
            );
        }
    }

    /// A4: six links share L0's right stub (wide tiles keep R5 to its right); after lanes the
    /// six ports are distinct, at least LANE/2 apart, on L0's right side, and clear.
    #[test]
    fn six_stubs_get_own_lanes() {
        let t = grid(6, 2, 800.0, 100.0);
        let pairs: Vec<(usize, usize)> = (0..6).map(|k| (l(0), r(k))).collect();
        let mut rs = routed(&t, &pairs);
        for rt in &rs {
            assert_eq!(rt.leave, Side::Right, "{rt:?}");
            assert_eq!(
                rt.pts[0],
                Vec2::new(800.0, BAR_H / 2.0),
                "shares L0's stub: {rt:?}"
            );
        }
        spread(&t, &pairs, &mut rs);
        for (rt, &(a, b)) in rs.iter().zip(&pairs) {
            assert_clear(rt, t[a], t[b], &others(&t, a, b));
            assert_connected(rt, t[a], t[b]);
            assert_eq!(rt.leave, Side::Right, "{rt:?}");
        }
        let mut ys: Vec<f32> = rs.iter().map(|rt| rt.pts[0].y).collect();
        ys.sort_by(f32::total_cmp);
        for w in ys.windows(2) {
            assert!(
                w[1] - w[0] >= LANE / 2.0 - EPS,
                "ports share a lane: {ys:?}"
            );
        }
    }

    /// Segments of `p` and `q` that cross or touch (perpendicular pairs only).
    fn crossings(p: &[Vec2], q: &[Vec2]) -> Vec<(Vec2, Vec2)> {
        let mut out = Vec::new();
        for u in p.windows(2) {
            for v in q.windows(2) {
                let (h, w) = if vertical(u[0], u[1]) { (v, u) } else { (u, v) };
                if vertical(h[0], h[1]) || !vertical(w[0], w[1]) {
                    continue;
                }
                let (x0, x1) = (h[0].x.min(h[1].x), h[0].x.max(h[1].x));
                let (y0, y1) = (w[0].y.min(w[1].y), w[0].y.max(w[1].y));
                if (x0 - EPS..=x1 + EPS).contains(&w[0].x)
                    && (y0 - EPS..=y1 + EPS).contains(&h[0].y)
                {
                    out.push((h[0], w[0]));
                }
            }
        }
        out
    }

    /// F5: L3 -> R1 runs up the middle gutter and turns right at row 1; R0 -> L2 runs down it
    /// and turns left at row 2. Their runs overlap between rows 1 and 2, so R0 -> L2 must take
    /// the left lane and L3 -> R1 the right one, whatever their order in the list.
    #[test]
    fn lanes_do_not_cross() {
        let t = tiles();
        let line = t[0].right() + GUTTER;
        let pairs = [(l(3), r(1)), (r(0), l(2))];
        let mut rs = routed(&t, &pairs);
        for rt in &rs {
            assert_eq!(rt.pts.len(), 4, "{rt:?}");
            assert!((gutter_x(rt, line) - line).abs() < EPS, "{rt:?}");
        }
        spread(&t, &pairs, &mut rs);
        for (rt, &(a, b)) in rs.iter().zip(&pairs) {
            assert_clear(rt, t[a], t[b], &others(&t, a, b));
        }
        assert!(
            gutter_x(&rs[1], line) < gutter_x(&rs[0], line),
            "left-turning route not on the left lane: {rs:?}"
        );
        let x = crossings(&rs[0].pts, &rs[1].pts);
        assert!(x.is_empty(), "lanes cross at {x:?}: {rs:?}");
    }

    #[test]
    fn groups_match_assign_lanes() {
        let t = tiles();
        let line = t[0].right() + GUTTER;
        let rs = routed(&t, &five());
        let gs = groups(&rs);
        let segs: usize = rs.iter().map(|rt| rt.pts.len() - 1).sum();
        assert_eq!(gs.iter().map(|g| g.members).sum::<usize>(), segs, "{gs:?}");
        let shared: Vec<&Group> = gs.iter().filter(|g| g.members > 1).collect();
        assert_eq!(shared.len(), 1, "{gs:?}");
        let g = shared[0];
        assert!(
            g.vertical && g.members == 5 && (g.coord - line).abs() < EPS,
            "{g:?}"
        );
        let runs: Vec<(f32, f32)> = rs
            .iter()
            .flat_map(|rt| rt.pts.windows(2).map(|w| (w[0], w[1])).collect::<Vec<_>>())
            .filter(|(a, b)| vertical(*a, *b) && (a.x - line).abs() < EPS)
            .map(|(a, b)| (a.y.min(b.y), a.y.max(b.y)))
            .collect();
        let lo = runs.iter().map(|r| r.0).fold(f32::INFINITY, f32::min);
        let hi = runs.iter().map(|r| r.1).fold(f32::NEG_INFINITY, f32::max);
        assert!((g.lo - lo).abs() < EPS && (g.hi - hi).abs() < EPS, "{g:?}");
        // assign_lanes spreads exactly this group into 5 lanes.
        let mut rs = rs;
        spread(&t, &five(), &mut rs);
        let mut xs: Vec<f32> = rs.iter().map(|rt| gutter_x(rt, line)).collect();
        xs.sort_by(f32::total_cmp);
        xs.dedup_by(|a, b| (*a - *b).abs() < EPS);
        assert_eq!(xs.len(), 5, "{xs:?}");
    }

    /// Two columns 80 apart: 7 routes on one line in the gutter take 7 lanes LANE apart,
    /// centred on the gap's midline (wider than ±MAX_LANE), and stay clear.
    #[test]
    fn lanes_centre_in_wide_gap() {
        let t: Vec<Rect> = (0..10)
            .map(|k| {
                let (r, c) = ((k / 2) as f32, (k % 2) as f32);
                Rect::new(c * 680.0, r * 148.0, 600.0, 100.0)
            })
            .collect();
        let mid = 640.0;
        let mut pairs = five();
        pairs.extend([(l(0), r(4)), (l(1), r(4))]);
        let mut rs = routed(&t, &pairs);
        let run_x = |rt: &Route| {
            rt.pts
                .windows(2)
                .find(|w| vertical(w[0], w[1]) && w[0].x > 600.0 && w[0].x < 680.0)
                .unwrap_or_else(|| panic!("no run in the gap: {:?}", rt.pts))[0]
                .x
        };
        let x0 = run_x(&rs[0]);
        assert!(
            rs.iter().all(|rt| (run_x(rt) - x0).abs() < EPS),
            "not one shared line: {rs:?}"
        );
        spread(&t, &pairs, &mut rs);
        for (rt, &(a, b)) in rs.iter().zip(&pairs) {
            assert_clear(rt, t[a], t[b], &others(&t, a, b));
            assert_connected(rt, t[a], t[b]);
        }
        let mut xs: Vec<f32> = rs.iter().map(run_x).collect();
        xs.sort_by(f32::total_cmp);
        for w in xs.windows(2) {
            assert!((w[1] - w[0] - LANE).abs() < EPS, "not LANE apart: {xs:?}");
        }
        assert!(
            ((xs[0] + xs[6]) / 2.0 - mid).abs() < EPS,
            "not centred: {xs:?}"
        );
    }

    /// The real 8-session all-to-all canvas (tc-app all_to_all_gets_own_lanes, zoom 1): seven
    /// members share the x=848 column gutter but its room holds five lanes, and the clamped
    /// candidate put routes 5 and 8 both on x=832 over y 618..660. No two routes may share a line.
    #[test]
    fn all_to_all_overlapping_members_never_share_a_lane() {
        use Side::*;
        type Spec = (&'static [(f32, f32)], Side, Side, (f32, f32), (f32, f32));
        let tile = |(x, y): (f32, f32)| Rect::new(x, y, 800.0, 520.0);
        let specs: &[Spec] = &[
            (
                &[(824.0, 54.0), (936.0, 54.0)],
                Right,
                Left,
                (24.0, 40.0),
                (936.0, 40.0),
            ),
            (
                &[
                    (824.0, 54.0),
                    (912.0, 54.0),
                    (912.0, 584.0),
                    (1808.0, 584.0),
                    (1808.0, 54.0),
                    (1832.0, 54.0),
                ],
                Right,
                Left,
                (24.0, 40.0),
                (1832.0, 40.0),
            ),
            (
                &[(424.0, 560.0), (424.0, 654.0)],
                Bottom,
                Top,
                (24.0, 40.0),
                (24.0, 654.0),
            ),
            (
                &[(824.0, 54.0), (912.0, 54.0), (912.0, 668.0), (936.0, 668.0)],
                Right,
                Left,
                (24.0, 40.0),
                (936.0, 654.0),
            ),
            (
                &[
                    (824.0, 54.0),
                    (912.0, 54.0),
                    (912.0, 630.0),
                    (1808.0, 630.0),
                    (1808.0, 668.0),
                    (1832.0, 668.0),
                ],
                Right,
                Left,
                (24.0, 40.0),
                (1832.0, 654.0),
            ),
            (
                &[
                    (424.0, 560.0),
                    (424.0, 630.0),
                    (848.0, 630.0),
                    (848.0, 1198.0),
                    (424.0, 1198.0),
                    (424.0, 1222.0),
                ],
                Bottom,
                Top,
                (24.0, 40.0),
                (24.0, 1222.0),
            ),
            (
                &[
                    (424.0, 560.0),
                    (424.0, 630.0),
                    (912.0, 630.0),
                    (912.0, 1198.0),
                    (1336.0, 1198.0),
                    (1336.0, 1222.0),
                ],
                Bottom,
                Top,
                (24.0, 40.0),
                (936.0, 1222.0),
            ),
            (
                &[(1736.0, 54.0), (1832.0, 54.0)],
                Right,
                Left,
                (936.0, 40.0),
                (1832.0, 40.0),
            ),
            (
                &[(936.0, 54.0), (848.0, 54.0), (848.0, 668.0), (824.0, 668.0)],
                Left,
                Right,
                (936.0, 40.0),
                (24.0, 654.0),
            ),
            (
                &[(1336.0, 560.0), (1336.0, 654.0)],
                Bottom,
                Top,
                (936.0, 40.0),
                (936.0, 654.0),
            ),
            (
                &[
                    (1736.0, 54.0),
                    (1808.0, 54.0),
                    (1808.0, 668.0),
                    (1832.0, 668.0),
                ],
                Right,
                Left,
                (936.0, 40.0),
                (1832.0, 654.0),
            ),
            (
                &[
                    (1336.0, 560.0),
                    (1336.0, 630.0),
                    (848.0, 630.0),
                    (848.0, 1198.0),
                    (424.0, 1198.0),
                    (424.0, 1222.0),
                ],
                Bottom,
                Top,
                (936.0, 40.0),
                (24.0, 1222.0),
            ),
            (
                &[
                    (1336.0, 560.0),
                    (1336.0, 630.0),
                    (1760.0, 630.0),
                    (1760.0, 1198.0),
                    (1336.0, 1198.0),
                    (1336.0, 1222.0),
                ],
                Bottom,
                Top,
                (936.0, 40.0),
                (936.0, 1222.0),
            ),
            (
                &[
                    (1832.0, 54.0),
                    (1760.0, 54.0),
                    (1760.0, 630.0),
                    (848.0, 630.0),
                    (848.0, 668.0),
                    (824.0, 668.0),
                ],
                Left,
                Right,
                (1832.0, 40.0),
                (24.0, 654.0),
            ),
            (
                &[
                    (1832.0, 54.0),
                    (1760.0, 54.0),
                    (1760.0, 668.0),
                    (1736.0, 668.0),
                ],
                Left,
                Right,
                (1832.0, 40.0),
                (936.0, 654.0),
            ),
            (
                &[(2232.0, 560.0), (2232.0, 654.0)],
                Bottom,
                Top,
                (1832.0, 40.0),
                (1832.0, 654.0),
            ),
            (
                &[
                    (1832.0, 54.0),
                    (1760.0, 54.0),
                    (1760.0, 1198.0),
                    (848.0, 1198.0),
                    (848.0, 1236.0),
                    (824.0, 1236.0),
                ],
                Left,
                Right,
                (1832.0, 40.0),
                (24.0, 1222.0),
            ),
            (
                &[
                    (2232.0, 560.0),
                    (2232.0, 630.0),
                    (1760.0, 630.0),
                    (1760.0, 1198.0),
                    (1336.0, 1198.0),
                    (1336.0, 1222.0),
                ],
                Bottom,
                Top,
                (1832.0, 40.0),
                (936.0, 1222.0),
            ),
            (
                &[(824.0, 668.0), (936.0, 668.0)],
                Right,
                Left,
                (24.0, 654.0),
                (936.0, 654.0),
            ),
            (
                &[
                    (824.0, 668.0),
                    (912.0, 668.0),
                    (912.0, 630.0),
                    (1808.0, 630.0),
                    (1808.0, 668.0),
                    (1832.0, 668.0),
                ],
                Right,
                Left,
                (24.0, 654.0),
                (1832.0, 654.0),
            ),
            (
                &[(424.0, 1174.0), (424.0, 1222.0)],
                Bottom,
                Top,
                (24.0, 654.0),
                (24.0, 1222.0),
            ),
            (
                &[
                    (824.0, 668.0),
                    (912.0, 668.0),
                    (912.0, 1236.0),
                    (936.0, 1236.0),
                ],
                Right,
                Left,
                (24.0, 654.0),
                (936.0, 1222.0),
            ),
            (
                &[(1736.0, 668.0), (1832.0, 668.0)],
                Right,
                Left,
                (936.0, 654.0),
                (1832.0, 654.0),
            ),
            (
                &[
                    (936.0, 668.0),
                    (848.0, 668.0),
                    (848.0, 1236.0),
                    (824.0, 1236.0),
                ],
                Left,
                Right,
                (936.0, 654.0),
                (24.0, 1222.0),
            ),
            (
                &[(1336.0, 1174.0), (1336.0, 1222.0)],
                Bottom,
                Top,
                (936.0, 654.0),
                (936.0, 1222.0),
            ),
            (
                &[
                    (1832.0, 668.0),
                    (1760.0, 668.0),
                    (1760.0, 1198.0),
                    (848.0, 1198.0),
                    (848.0, 1236.0),
                    (824.0, 1236.0),
                ],
                Left,
                Right,
                (1832.0, 654.0),
                (24.0, 1222.0),
            ),
            (
                &[
                    (1832.0, 668.0),
                    (1760.0, 668.0),
                    (1760.0, 1236.0),
                    (1736.0, 1236.0),
                ],
                Left,
                Right,
                (1832.0, 654.0),
                (936.0, 1222.0),
            ),
            (
                &[(824.0, 1236.0), (936.0, 1236.0)],
                Right,
                Left,
                (24.0, 1222.0),
                (936.0, 1222.0),
            ),
        ];
        let mut rs: Vec<Route> = specs
            .iter()
            .map(|&(p, leave, enter, _, _)| Route {
                pts: p.iter().map(|&(x, y)| Vec2::new(x, y)).collect(),
                leave,
                enter,
            })
            .collect();
        let ends: Vec<(Rect, Rect)> = specs.iter().map(|s| (tile(s.3), tile(s.4))).collect();
        let mut obstacles: Vec<Rect> = [
            (24.0, 40.0),
            (936.0, 40.0),
            (1832.0, 40.0),
            (24.0, 654.0),
            (936.0, 654.0),
            (1832.0, 654.0),
            (24.0, 1222.0),
            (936.0, 1222.0),
        ]
        .into_iter()
        .map(tile)
        .collect();
        obstacles.push(Rect::new(0.0, 0.0, 2656.0, 34.0));
        assign_lanes(&mut rs, &ends, &obstacles);
        // After lanes, any group left (overlapping collinear segments of different routes) shares a line.
        let (segs, gs) = grouping(&rs);
        let shared: Vec<Vec<(usize, f32, f32, f32)>> = gs
            .iter()
            .filter(|g| g.len() > 1)
            .map(|g| {
                g.iter()
                    .map(|&s| (segs[s].route, segs[s].at, segs[s].lo, segs[s].hi))
                    .collect()
            })
            .collect();
        assert!(
            shared.is_empty(),
            "routes share a line (route, at, lo, hi): {shared:?}"
        );
        for (rt, &(a, b)) in rs.iter().zip(&ends) {
            let others: Vec<Rect> = obstacles
                .iter()
                .copied()
                .filter(|o| *o != a && *o != b)
                .collect();
            assert_clear(rt, a, b, &others);
        }
    }
}
