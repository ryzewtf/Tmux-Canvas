//! Message links between tiles (wireframe 15, option G): a thin grey link between sessions that
//! have messaged each other; each message pushes bulges through it, then a sweep runs along the
//! receiver's border away from the side the link enters.

use std::cell::RefCell;
use std::rc::Rc;

use tc_layout::TITLE_H;
use tc_types::{DrawCmd, Rect, Rgba, SessionKey, Shape, ShapeKind, Vec2};

use crate::chrome::{chrome_scale, outer_rect};
use crate::frames::header_band;
use crate::input::{Flight, UiInput};
use crate::polyline::{CORNER_R, Path};
use crate::route::{self, Route, assign_lanes};
use crate::world::{CLEAR, px};

pub const BULGES: usize = 3;
/// Secs between bulges.
pub const GAP: f32 = 0.25;
/// Secs one bulge takes from end to end, at constant speed.
pub const TRAVEL: f32 = 1.9;
/// Secs the arrival sweep takes.
pub const SWEEP: f32 = 0.7;
/// Bulge length, as a fraction of the path.
pub const BULGE_LEN: f32 = 0.07;
/// A flight's whole life: the last bulge's start, its travel, its sweep.
pub const FLIGHT_SECS: f32 = GAP * (BULGES - 1) as f32 + TRAVEL + SWEEP;

const LINK: Rgba = Rgba::hex(0x3A3A3A);
/// Base link width, screen px.
const LINK_W: f32 = 1.5;
/// Bulge layers: (width in screen px, alpha), halo, body, core. Half-widths are capped at
/// `route::CLEAR` world units, the room the router keeps from other tiles.
const LAYERS: [(f32, f32); 3] = [(18.0, 0.22), (10.0, 0.55), (3.5, 1.0)];
const TINT: f32 = 0.35;
/// Tint fade in / out, secs.
const TINT_FADE: f32 = 0.3;
/// When the last bulge's travel ends.
const TRAVEL_END: f32 = GAP * (BULGES - 1) as f32 + TRAVEL;

/// Everything `routes()` reads: bar_h, each tile's outer rect (map order), the frame header
/// bands, the sorted linked pairs. Not px: zooming above 1 must not re-route (hops take px).
type Key = (
    f32,
    Vec<(SessionKey, Rect)>,
    Vec<Rect>,
    Vec<(SessionKey, SessionKey)>,
);
/// A hop: (segment index in the route's pts, x of the crossing on that horizontal segment).
type Hop = (usize, f32);
type Routes = Rc<Vec<((SessionKey, SessionKey), Route)>>;

thread_local! {
    /// The last routing and its inputs: build_links and build_arrivals share it each frame,
    /// and it holds while nothing moves.
    static MEMO: RefCell<Option<(Key, Routes)>> = const { RefCell::new(None) };
}

/// One gutter route per linked pair (keys sorted, duplicates dropped), lanes spread across
/// all of them; unroutable pairs and pairs without both tiles are left out. Memoised.
fn routes(i: &UiInput) -> Routes {
    let bar_h = TITLE_H * chrome_scale(i.camera.zoom);
    // Sorted: the map's iteration order is not part of the input, so it must not miss the memo.
    let mut tiles: Vec<(SessionKey, Rect)> = i
        .tiles
        .iter()
        .map(|(k, r)| (k.clone(), outer_rect(i, *r)))
        .collect();
    tiles.sort_by(|a, b| a.0.cmp(&b.0));
    let bands: Vec<Rect> = i
        .frames
        .iter()
        .map(|(h, r)| header_band(i, *h, *r))
        .collect();
    let mut pairs: Vec<(SessionKey, SessionKey)> = i
        .links
        .iter()
        .map(|(a, b)| {
            if a <= b {
                (a.clone(), b.clone())
            } else {
                (b.clone(), a.clone())
            }
        })
        .collect();
    pairs.sort();
    pairs.dedup();
    let key = (bar_h, tiles, bands, pairs);
    MEMO.with_borrow_mut(|m| {
        if let Some((_, v)) = m.as_ref().filter(|(k, _)| *k == key) {
            return v.clone();
        }
        let v = Rc::new(compute_routes(&key));
        *m = Some((key, v.clone()));
        v
    })
}

fn compute_routes((bar_h, tiles, bands, pairs): &Key) -> Vec<((SessionKey, SessionKey), Route)> {
    let obstacles: Vec<Rect> = tiles
        .iter()
        .map(|t| t.1)
        .chain(bands.iter().copied())
        .collect();
    let rect_of = |k: &SessionKey| tiles.iter().find(|t| t.0 == *k).map(|t| t.1);
    let (mut keys, mut rs, mut ends) = (Vec::new(), Vec::new(), Vec::new());
    for (a, b) in pairs {
        let (Some(ra), Some(rb)) = (rect_of(a), rect_of(b)) else {
            continue;
        };
        let others: Vec<Rect> = tiles
            .iter()
            .filter(|(k, _)| k != a && k != b)
            .map(|t| t.1)
            .chain(bands.iter().copied())
            .collect();
        if let Some(r) = route::route(ra, rb, &others, *bar_h) {
            keys.push((a.clone(), b.clone()));
            rs.push(r);
            ends.push((ra, rb));
        }
    }
    assign_lanes(&mut rs, &ends, &obstacles);
    keys.into_iter().zip(rs).collect()
}

/// Per route, its hops at this zoom. Not memoised: O(segments²), cheap next to routing.
fn hops(routes: &[((SessionKey, SessionKey), Route)], px: f32) -> Vec<Vec<Hop>> {
    let pts: Vec<&[Vec2]> = routes.iter().map(|(_, r)| r.pts.as_slice()).collect();
    find_hops(&pts, hop_r(px))
}

/// Half-width in world units of a stroke `w` screen px wide, capped at the router's clearance.
fn half(w: f32, px: f32) -> f32 {
    (w / 2.0 * px).min(route::CLEAR)
}

/// Hop radius, world: 4 screen px, but never reaching a tile (within CLEAR). Far zoomed out
/// it may touch the neighbouring lane; that beats an invisible hop.
fn hop_r(px: f32) -> f32 {
    (4.0 * px).min(route::CLEAR - half(LINK_W, px)).max(0.0)
}

/// Per route, its hops: wherever one of its horizontal segments strictly crosses a vertical
/// segment of another route, the crossing more than 2·hop_r from both segments' ends (so
/// corners, endpoints, T-touches and collinear overlaps never hop).
fn find_hops(routes: &[&[Vec2]], hop_r: f32) -> Vec<Vec<Hop>> {
    const EPS: f32 = 1e-3;
    let m = 2.0 * hop_r;
    let inside = |v: f32, a: f32, b: f32| v > a.min(b) + m && v < a.max(b) - m;
    routes
        .iter()
        .enumerate()
        .map(|(i, ri)| {
            let mut hs: Vec<Hop> = Vec::new();
            if hop_r <= 0.0 {
                return hs;
            }
            for (s, h) in ri.windows(2).enumerate() {
                if (h[0].y - h[1].y).abs() > EPS {
                    continue;
                }
                let verticals = routes
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != i)
                    .flat_map(|(_, rj)| rj.windows(2))
                    .filter(|v| (v[0].x - v[1].x).abs() <= EPS);
                for v in verticals {
                    let x = v[0].x;
                    if inside(x, h[0].x, h[1].x)
                        && inside(h[0].y, v[0].y, v[1].y)
                        && !hs.contains(&(s, x))
                    {
                        hs.push((s, x));
                    }
                }
            }
            hs
        })
        .collect()
}

/// The flight's route and hops, oriented from → to, or None if its pair has no route. `hops`
/// is parallel to `routes`, or empty for no hops.
fn flight_route(
    routes: &[((SessionKey, SessionKey), Route)],
    hops: &[Vec<Hop>],
    f: &Flight,
) -> Option<(Route, Vec<Hop>)> {
    routes.iter().enumerate().find_map(|(n, ((a, b), r))| {
        let h = hops.get(n).map_or(&[][..], Vec::as_slice);
        if (a, b) == (&f.from, &f.to) {
            Some((r.clone(), h.to_vec()))
        } else if (a, b) == (&f.to, &f.from) {
            let mut pts = r.pts.clone();
            pts.reverse();
            // Segment s becomes segment n−1−s; the hop's x and its −y bulge don't change.
            let n = pts.len() - 1;
            let hops = h.iter().map(|&(s, x)| (n - 1 - s, x)).collect();
            Some((
                Route {
                    pts,
                    leave: r.enter,
                    enter: r.leave,
                },
                hops,
            ))
        } else {
            None
        }
    })
}

fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// The base links and the bulges in flight, along the gutters; drawn after the tiles.
pub(crate) fn build_links(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let px = px(i);
    let hw = |w: f32| half(w, px);
    let hr = hop_r(px);
    let routes = routes(i);
    let hops = hops(&routes, px);
    for ((_, r), h) in routes.iter().zip(&hops) {
        Path::from_polyline_hops(&r.pts, CORNER_R, h, hr).draw(hw(LINK_W), LINK, out);
    }
    if i.reduce_motion {
        return;
    }
    for f in i.flights {
        let Some((r, h)) = flight_route(&routes, &hops, f) else {
            continue;
        };
        let p = Path::from_polyline_hops(&r.pts, CORNER_R, &h, hr);
        let fade = (f.age / TINT_FADE).min((TRAVEL_END - f.age) / TINT_FADE);
        if fade > 0.0 {
            p.draw(hw(LINK_W), i.theme.message.alpha(TINT * fade.min(1.0)), out);
        }
        for k in 0..BULGES {
            let head = (f.age - k as f32 * GAP) / TRAVEL;
            if head <= 0.0 || head > 1.0 {
                continue;
            }
            for (w, al) in LAYERS {
                p.draw_span(
                    head - BULGE_LEN,
                    head,
                    hw(w),
                    i.theme.message.alpha(al),
                    out,
                );
            }
        }
    }
}

/// The arrival sweeps on receivers' borders, from the side the route enters; drawn after the
/// focus light.
pub(crate) fn build_arrivals(i: &UiInput, out: &mut Vec<DrawCmd>) {
    if i.reduce_motion || i.flights.is_empty() {
        return;
    }
    let routes = routes(i);
    for f in i.flights {
        let (Some((r, _)), Some(to)) = (flight_route(&routes, &[], f), i.tiles.get(&f.to)) else {
            continue;
        };
        let rb = outer_rect(i, *to);
        for k in 0..BULGES {
            let e = f.age - (k as f32 * GAP + TRAVEL);
            if (0.0..SWEEP).contains(&e) {
                out.push(DrawCmd::Shape(Shape {
                    rect: rb,
                    radius: crate::chrome::RADIUS,
                    fill: CLEAR,
                    border: i.theme.message,
                    border_w: 2.0 * px(i),
                    light: None,
                    kind: ShapeKind::Sweep {
                        from: r.enter,
                        t: ease_in_out(e / SWEEP),
                    },
                }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use tc_types::{Side, Vec2};

    use super::*;
    use crate::world::tests::{Fx, key};

    fn fx_pair(from: u32, to: u32, age: f32) -> Fx {
        let mut fx = Fx::new();
        fx.links = vec![(key(from), key(to))];
        fx.flights = vec![Flight {
            from: key(from),
            to: key(to),
            age,
        }];
        fx
    }

    fn fx(age: f32) -> Fx {
        fx_pair(1, 2, age)
    }

    fn draw(i: &UiInput) -> Vec<Shape> {
        let mut out = Vec::new();
        build_links(i, &mut out);
        build_arrivals(i, &mut out);
        out.into_iter()
            .filter_map(|c| match c {
                DrawCmd::Shape(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    fn capsules(v: &[Shape]) -> Vec<&Shape> {
        v.iter()
            .filter(|s| matches!(s.kind, ShapeKind::Capsule { .. }))
            .collect()
    }

    fn sweeps(v: &[Shape]) -> usize {
        v.iter()
            .filter(|s| matches!(s.kind, ShapeKind::Sweep { .. }))
            .count()
    }

    fn rgb(c: Rgba) -> [f32; 3] {
        [c.0[0], c.0[1], c.0[2]]
    }

    /// The drawn (hopped) path of a route.
    fn path_of(i: &UiInput, r: &Route, h: &[Hop]) -> Path {
        Path::from_polyline_hops(&r.pts, CORNER_R, h, hop_r(px(i)))
    }

    /// Every route with its hops at this zoom.
    fn hopped(i: &UiInput) -> Vec<((SessionKey, SessionKey), Route, Vec<Hop>)> {
        let r = routes(i);
        let h = hops(&r, px(i));
        r.iter()
            .cloned()
            .zip(h)
            .map(|((k, r), h)| (k, r, h))
            .collect()
    }

    /// Chords of every routed base link: one capsule each.
    fn chords(i: &UiInput) -> usize {
        hopped(i)
            .iter()
            .map(|(_, r, h)| path_of(i, r, h).pts.len() - 1)
            .sum()
    }

    /// Only the grey base capsules.
    fn only_base(i: &UiInput, v: &[Shape]) -> bool {
        let (c, n) = (capsules(v), chords(i));
        n > 0 && c.len() == n && c.iter().all(|s| s.fill == LINK) && sweeps(v) == 0
    }

    /// The route for the sorted pair (a, b).
    fn route_of(i: &UiInput, a: u32, b: u32) -> Route {
        routes(i)
            .iter()
            .find(|(k, _)| *k == (key(a), key(b)))
            .expect("routed")
            .1
            .clone()
    }

    /// A capsule's centre line, in world units.
    fn centre_line(s: &Shape) -> (Vec2, Vec2) {
        let ShapeKind::Capsule { a, b } = s.kind else {
            unreachable!()
        };
        let r = s.rect;
        let w = |p: Vec2| Vec2::new(r.x + p.x * r.w, r.y + p.y * r.h);
        (w(a), w(b))
    }

    /// Signed distance from `p` to `r`: negative inside.
    fn sd(r: Rect, p: Vec2) -> f32 {
        let depth = (p.x - r.x)
            .min(r.right() - p.x)
            .min(p.y - r.y)
            .min(r.bottom() - p.y);
        if depth > 0.0 {
            -depth
        } else {
            r.distance_to(p)
        }
    }

    /// The least signed distance from segment a→b to `r` (it is convex along the segment).
    fn seg_sd(r: Rect, a: Vec2, b: Vec2) -> f32 {
        let f = |t: f32| sd(r, a + (b - a) * t);
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..60 {
            let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if f(m1) <= f(m2) {
                hi = m2;
            } else {
                lo = m1;
            }
        }
        f(lo).min(f(0.0)).min(f(1.0))
    }

    #[test]
    fn route_enters_facing_side() {
        let mut f = Fx::new();
        f.links = vec![(key(1), key(2)), (key(1), key(3))];
        let i = f.input();
        // Tile 2 sits right of tile 1, tile 3 below it.
        let r = route_of(&i, 1, 2);
        assert_eq!((r.leave, r.enter), (Side::Right, Side::Left));
        let r = route_of(&i, 1, 3);
        assert_eq!((r.leave, r.enter), (Side::Bottom, Side::Top));
    }

    /// Distance from `p` to segment a→b.
    fn seg_dist(p: Vec2, a: Vec2, b: Vec2) -> f32 {
        let (d, w) = (b - a, p - a);
        let l2 = d.x * d.x + d.y * d.y;
        let t = if l2 > 0.0 {
            ((w.x * d.x + w.y * d.y) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (a + d * t - p).len()
    }

    /// Every capsule drawn (each base link, then flight a→b's tint and bulges) stays out of
    /// every tile: the centre line only touches its own link's tiles' edges (the stubs), and
    /// neither it nor its stroke reaches another tile.
    fn assert_clear_of_tiles(f: &Fx, a: u32, b: u32) {
        let i = f.input();
        let v = draw(&i);
        let caps = capsules(&v);
        assert!(!caps.is_empty(), "{a}->{b}");
        // Base capsules come first, route by route; the rest are the flight's.
        let owners: Vec<(SessionKey, SessionKey)> = hopped(&i)
            .iter()
            .flat_map(|(k, r, h)| std::iter::repeat_n(k.clone(), path_of(&i, r, h).pts.len() - 1))
            .collect();
        for (n, s) in caps.into_iter().enumerate() {
            let (ea, eb) = owners.get(n).cloned().unwrap_or((key(a), key(b)));
            let (p, q) = centre_line(s);
            for (k, t) in &f.tiles {
                let d = seg_sd(outer_rect(&i, *t), p, q);
                if *k == ea || *k == eb {
                    assert!(d >= -1e-3, "{a}->{b}: {p:?}-{q:?} is {d} from {k:?}");
                } else {
                    assert!(
                        d >= route::CLEAR - 1e-3 && d - s.radius >= -1e-3,
                        "{a}->{b} at zoom {}, age {}: {p:?}-{q:?} (hw {}) is {d} from {k:?}",
                        i.camera.zoom,
                        f.flights[0].age,
                        s.radius
                    );
                }
            }
        }
    }

    #[test]
    fn links_never_cross_a_tile() {
        for zoom in [1.0, 0.25] {
            for (a, b) in [(1, 2), (2, 1), (1, 3), (3, 2)] {
                let mut f = fx_pair(a, b, 1.0);
                f.camera.zoom = zoom;
                assert_clear_of_tiles(&f, a, b);
            }
        }
    }

    #[test]
    fn bulges_stay_clear_when_zoomed_out() {
        for (a, b) in [(1, 2), (2, 1), (1, 3), (3, 1), (2, 3), (3, 2)] {
            for n in 1..40 {
                let mut f = fx_pair(a, b, n as f32 * TRAVEL_END / 40.0);
                f.camera.zoom = 0.25;
                assert_clear_of_tiles(&f, a, b);
            }
        }
    }

    #[test]
    fn bulge_follows_the_corner() {
        // A pair whose route turns, and the arc position of its first corner.
        let (a, b, s_c) = [(1, 2), (1, 3), (2, 3)]
            .into_iter()
            .find_map(|(a, b)| {
                let mut f = Fx::new();
                f.links = vec![(key(a), key(b))];
                let p = Path::from_polyline(&route_of(&f.input(), a, b).pts, CORNER_R);
                let j = (1..p.pts.len()).find(|&j| {
                    let d = p.pts[j] - p.pts[j - 1];
                    d.x.abs() > 1e-3 && d.y.abs() > 1e-3
                })?;
                Some((a, b, p.cum[j] / p.cum[p.cum.len() - 1]))
            })
            .expect("a route with a corner");
        // The first bulge's head sits half a bulge past the corner, its tail half a bulge before.
        let head = s_c + BULGE_LEN / 2.0;
        assert!(head < 1.0);
        let f = fx_pair(a, b, head * TRAVEL);
        let i = f.input();
        let p = Path::from_polyline(&route_of(&i, a, b).pts, CORNER_R);
        let msg = rgb(f.theme.message);
        let v = draw(&i);
        let bulges: Vec<_> = capsules(&v)
            .into_iter()
            .filter(|s| rgb(s.fill) == msg)
            .collect();
        assert!(!bulges.is_empty());
        for s in bulges {
            let (u, w) = centre_line(s);
            for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let q = u + (w - u) * t;
                let d = p
                    .pts
                    .windows(2)
                    .map(|c| seg_dist(q, c[0], c[1]))
                    .fold(f32::INFINITY, f32::min);
                assert!(d < 1e-2, "{u:?}-{w:?} leaves the path by {d} at {t}");
            }
        }
    }

    #[test]
    fn routes_are_memoised() {
        let f = fx(1.0);
        let (r1, r2) = (routes(&f.input()), routes(&f.input()));
        assert!(Rc::ptr_eq(&r1, &r2));
        let mut g = fx(1.0);
        g.tiles.get_mut(&key(2)).unwrap().x += 10.0;
        let r3 = routes(&g.input());
        assert!(!Rc::ptr_eq(&r1, &r3));
        assert_ne!(r1, r3);
    }

    #[test]
    fn zoom_does_not_reroute() {
        // Above zoom 1 bar_h is fixed, so only px changes: same routing, hops recomputed.
        let (f, g) = (fx_cross(1, 2, 1.0, 1.5), fx_cross(1, 2, 1.0, 3.0));
        assert!(Rc::ptr_eq(&routes(&f.input()), &routes(&g.input())));
        assert_ne!(hop_r(px(&f.input())), hop_r(px(&g.input())));
    }

    #[test]
    fn mid_travel_draws_three_bulge_layers_each() {
        let f = fx(1.0);
        let i = f.input();
        let v = draw(&i);
        let msg = rgb(f.theme.message);
        let n = |w: f32| {
            let hw = (w / 2.0).min(route::CLEAR);
            capsules(&v)
                .into_iter()
                .filter(|s| rgb(s.fill) == msg && s.radius == hw)
                .count()
        };
        let (halo, body, core) = (n(LAYERS[0].0), n(LAYERS[1].0), n(LAYERS[2].0));
        // At 1.0 s all three bulges are under way; each layer is one capsule per chord it spans.
        assert!(
            halo >= BULGES && halo == body && body == core,
            "{halo} {body} {core}"
        );
        // The base link plus its tint, one capsule per chord each.
        assert_eq!(capsules(&v).len(), 2 * chords(&i) + 3 * halo);
    }

    #[test]
    fn sweep_starts_at_arrival() {
        assert_eq!(sweeps(&draw(&fx(TRAVEL - 0.01).input())), 0);
        let f = fx(TRAVEL + 0.1);
        let i = f.input();
        let v = draw(&i);
        assert_eq!(sweeps(&v), 1);
        let s = v
            .iter()
            .find(|s| matches!(s.kind, ShapeKind::Sweep { .. }))
            .unwrap();
        assert_eq!(s.border, f.theme.message);
        // The ripple starts where the route enters tile 2: its left edge, in the fixture.
        let enter = route_of(&i, 1, 2).enter;
        assert_eq!(enter, Side::Left);
        assert!(
            matches!(s.kind, ShapeKind::Sweep { from, .. } if from == enter),
            "{:?}",
            s.kind
        );
        assert_eq!(s.rect, outer_rect(&i, f.tiles[&key(2)]));
        // Flying the other way, it enters tile 1 from the side the route leaves it.
        let f = fx_pair(2, 1, TRAVEL + 0.1);
        let v = draw(&f.input());
        let s = v
            .iter()
            .find(|s| matches!(s.kind, ShapeKind::Sweep { .. }))
            .unwrap();
        assert!(
            matches!(
                s.kind,
                ShapeKind::Sweep {
                    from: Side::Right,
                    ..
                }
            ),
            "{:?}",
            s.kind
        );
    }

    #[test]
    fn nothing_after_flight_ends() {
        let f = fx(FLIGHT_SECS + 0.01);
        let i = f.input();
        assert!(only_base(&i, &draw(&i)));
    }

    #[test]
    fn reduce_motion_draws_only_link() {
        for age in [0.5, 1.0, TRAVEL + 0.1] {
            let f = fx(age);
            let mut i = f.input();
            i.reduce_motion = true;
            assert!(only_base(&i, &draw(&i)), "age {age}");
        }
    }

    #[test]
    fn unroutable_pair_draws_nothing() {
        // Tile 2 sits inside tile 1: no side of it has a free stub.
        let mut f = fx(1.0);
        let c = f.tiles[&key(1)].center();
        f.tiles
            .insert(key(2), Rect::new(c.x - 25.0, c.y - 25.0, 50.0, 50.0));
        for age in [1.0, TRAVEL + 0.1] {
            f.flights[0].age = age;
            let i = f.input();
            assert!(routes(&i).is_empty());
            let v = draw(&i);
            assert!(capsules(&v).is_empty() && sweeps(&v) == 0, "age {age}");
        }
    }

    /// Tiles 1 | 2 side by side (a straight link across the gutter between them), 3 above and
    /// 4 below that gutter (a straight vertical link down it): the two links cross at x = 424.
    /// No frames, so no header bands.
    fn fx_cross(from: u32, to: u32, age: f32, zoom: f32) -> Fx {
        let mut f = Fx::new();
        f.frames = Vec::new();
        f.tiles = HashMap::from([
            (key(1), Rect::new(0.0, 0.0, 400.0, 300.0)),
            (key(2), Rect::new(448.0, 0.0, 400.0, 300.0)),
            (key(3), Rect::new(224.0, -348.0, 400.0, 300.0)),
            (key(4), Rect::new(224.0, 348.0, 400.0, 300.0)),
        ]);
        f.links = vec![(key(1), key(2)), (key(3), key(4))];
        f.flights = vec![Flight {
            from: key(from),
            to: key(to),
            age,
        }];
        f.camera.zoom = zoom;
        f
    }

    const CROSS_X: f32 = 424.0;

    /// fx_cross's horizontal link: its y and its hops.
    fn cross_line(i: &UiInput) -> (f32, Vec<Hop>) {
        let r = hopped(i);
        let (_, h, hops) = r.iter().find(|(k, _, _)| *k == (key(1), key(2))).unwrap();
        assert_eq!(h.pts.len(), 2, "{h:?}");
        (h.pts[0].y, hops.clone())
    }

    #[test]
    fn hop_drawn_at_crossing() {
        let f = fx_cross(1, 2, FLIGHT_SECS + 1.0, 1.0);
        let i = f.input();
        let (y, hops) = cross_line(&i);
        assert_eq!(hops, vec![(0, CROSS_X)]);
        // The vertical link really passes through the crossing, and carries no hop itself.
        let v = route_of(&i, 3, 4);
        assert_eq!(v.pts.len(), 2, "{v:?}");
        assert!((v.pts[0].x - CROSS_X).abs() < 1e-3);
        assert!(v.pts[0].y < y && y < v.pts[1].y);
        let r = hopped(&i);
        assert!(r[1].0 == (key(3), key(4)) && r[1].2.is_empty());
        // The horizontal one's base link (drawn first: (1, 2) sorts first) rises by hop_r at
        // the crossing x, and no higher.
        let hr = hop_r(px(&i));
        assert!(hr > 0.0);
        let n = path_of(&i, &r[0].1, &r[0].2).pts.len() - 1;
        let v = draw(&i);
        let caps = capsules(&v);
        assert!(caps.iter().all(|s| s.fill == LINK));
        let ends: Vec<Vec2> = caps
            .into_iter()
            .take(n)
            .flat_map(|s| {
                let (a, b) = centre_line(s);
                [a, b]
            })
            .collect();
        assert!(
            ends.iter()
                .any(|q| (q.x - CROSS_X).abs() < 1e-3 && (q.y - (y - hr)).abs() < 1e-3),
            "{ends:?}"
        );
        assert!(ends.iter().all(|q| q.y >= y - hr - 1e-3), "{ends:?}");
    }

    #[test]
    fn hops_only_at_true_crossings() {
        let hr = 3.0;
        let h: &[Vec2] = &[Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0)];
        let cases: [(&[Vec2], &[Hop]); 7] = [
            // A strict crossing.
            (
                &[Vec2::new(50.0, -50.0), Vec2::new(50.0, 50.0)],
                &[(0, 50.0)],
            ),
            // Corner touch: the other route turns on the line's end.
            (&[Vec2::new(100.0, 0.0), Vec2::new(100.0, 50.0)], &[]),
            // T-touch: the other route ends on the line.
            (&[Vec2::new(50.0, 0.0), Vec2::new(50.0, 50.0)], &[]),
            // Shared endpoint.
            (&[Vec2::new(0.0, 0.0), Vec2::new(0.0, 50.0)], &[]),
            // Collinear overlap.
            (&[Vec2::new(50.0, 0.0), Vec2::new(150.0, 0.0)], &[]),
            // Within 2·hop_r of the line's end (its corner).
            (&[Vec2::new(95.0, -50.0), Vec2::new(95.0, 50.0)], &[]),
            // Within 2·hop_r of the other segment's end.
            (&[Vec2::new(50.0, -50.0), Vec2::new(50.0, 5.0)], &[]),
        ];
        for (other, want) in cases {
            let got = find_hops(&[h, other], hr);
            assert_eq!(got, vec![want.to_vec(), vec![]], "{other:?}");
        }
        // Only horizontal segments hop, on their own index; a route never hops over itself.
        let zig: &[Vec2] = &[
            Vec2::new(-10.0, 20.0),
            Vec2::new(30.0, 20.0),
            Vec2::new(30.0, -20.0),
            Vec2::new(70.0, -20.0),
        ];
        let v: &[Vec2] = &[Vec2::new(10.0, -40.0), Vec2::new(10.0, 40.0)];
        assert_eq!(find_hops(&[zig, v], hr), vec![vec![(0, 10.0)], vec![]]);
        let self_cross: &[Vec2] = &[
            Vec2::new(0.0, 0.0),
            Vec2::new(100.0, 0.0),
            Vec2::new(100.0, 50.0),
            Vec2::new(50.0, 50.0),
            Vec2::new(50.0, -50.0),
        ];
        assert_eq!(find_hops(&[self_cross], hr), vec![vec![]]);
        // No room for a hop: none at all.
        assert_eq!(find_hops(&[h, cases[0].0], 0.0), vec![vec![], vec![]]);
        // End to end: tile 4 moved above tile 3, so the vertical link no longer reaches the line.
        let mut f = fx_cross(1, 2, 1.0, 1.0);
        f.tiles
            .insert(key(4), Rect::new(224.0, -1048.0, 400.0, 300.0));
        let i = f.input();
        assert!(hopped(&i).iter().all(|(_, _, h)| h.is_empty()));
    }

    #[test]
    fn hop_visible_when_zoomed_out() {
        let px = px(&fx_cross(1, 2, 1.0, 0.4).input());
        assert!(hop_r(px) / px >= 2.0, "{}", hop_r(px) / px);
    }

    #[test]
    fn hop_stays_clear() {
        for zoom in [1.0, 0.25] {
            assert!(!cross_line(&fx_cross(1, 2, 1.0, zoom).input()).1.is_empty());
            for (a, b) in [(1, 2), (2, 1), (3, 4), (4, 3)] {
                for n in 1..20 {
                    let f = fx_cross(a, b, n as f32 * TRAVEL_END / 20.0, zoom);
                    assert_clear_of_tiles(&f, a, b);
                }
            }
        }
    }

    #[test]
    fn bulges_ride_over_hops() {
        for (from, to) in [(1, 2), (2, 1)] {
            let f0 = fx_cross(from, to, 0.0, 1.0);
            let i0 = f0.input();
            let (y, _) = cross_line(&i0);
            let hr = hop_r(px(&i0));
            let r0 = routes(&i0);
            let (r, h) = flight_route(&r0, &hops(&r0, px(&i0)), &f0.flights[0]).unwrap();
            let p = path_of(&i0, &r, &h);
            // The apex, as a fraction of the path.
            let j = (0..p.pts.len())
                .min_by(|&a, &b| p.pts[a].y.total_cmp(&p.pts[b].y))
                .unwrap();
            assert!((p.pts[j].x - CROSS_X).abs() < 1e-3 && (p.pts[j].y - (y - hr)).abs() < 1e-3);
            let head = p.cum[j] / p.cum[p.cum.len() - 1] + BULGE_LEN / 2.0;
            let f = fx_cross(from, to, head * TRAVEL, 1.0);
            let i = f.input();
            let msg = rgb(f.theme.message);
            let v = draw(&i);
            let bulges: Vec<_> = capsules(&v)
                .into_iter()
                .filter(|s| rgb(s.fill) == msg && s.radius > half(LINK_W, px(&i)) + 1e-6)
                .collect();
            assert!(!bulges.is_empty());
            let mut over = false;
            for s in bulges {
                let (u, w) = centre_line(s);
                for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let q = u + (w - u) * t;
                    let d = p
                        .pts
                        .windows(2)
                        .map(|c| seg_dist(q, c[0], c[1]))
                        .fold(f32::INFINITY, f32::min);
                    assert!(d < 1e-2, "{u:?}-{w:?} leaves the path by {d} at {t}");
                    over |= (q.x - CROSS_X).abs() <= hr && q.y < y - hr / 2.0;
                }
            }
            assert!(over, "{from}->{to}: no bulge above the line at the hop");
        }
    }
}
