//! The bottom docks: one panel per host, its sessions laid out as on the canvas.

use std::cmp::Reverse;

use tc_layout::grid_cols;
use tc_types::{AgentStatus, DrawCmd, HostView, Rect, Rgba, SessionInfo, Vec2};

use crate::chrome::lamp;
use crate::input::{Hit, UiInput};
use crate::overlay::text_mid;
use crate::world::{est_w, shape};

/// Panels to the window edges; also the height of the edge strip that calls a closed dock.
const MARGIN: f32 = 16.0;
const PANEL_GAP: f32 = 12.0;
const PAD: f32 = 10.0;
const GAP: f32 = 4.0;
const CELL_W: f32 = 96.0;
const MIN_CELL_W: f32 = 26.0;
const CELL_H: f32 = 26.0;
/// Below this cell width only the lamp is drawn.
const NAME_MIN_W: f32 = 56.0;
/// Host name line under the cells.
const HOST_H: f32 = 20.0;
const MIN_INNER_W: f32 = 48.0;
/// Extra width between the grid and the dragged-out or hidden tiles: a 1 px line and a gap.
const SPLIT_W: f32 = 1.0 + GAP;
const LAMP: f32 = 14.0;
/// Cell edge to lamp, lamp to name, name to cell edge.
const INSET: f32 = 6.0;
const HIDDEN_ALPHA: f32 = 0.45;
/// The "+n" pill for the sessions of dropped hosts.
const MORE_W: f32 = 36.0;
/// How far an asking cell's glow reaches past it.
const GLOW: f32 = 4.0;
const TAB_W: f32 = 44.0;
const TAB_H: f32 = 16.0;

/// One host's sessions, not placed yet.
struct Group<'a> {
    host: &'a HostView,
    grid: Vec<&'a SessionInfo>,
    /// Dragged-out tiles, then hidden ones.
    extras: Vec<&'a SessionInfo>,
    rows: usize,
}

impl<'a> Group<'a> {
    fn new(i: &UiInput<'a>, host: &'a HostView) -> Group<'a> {
        let order = i.order.get(&host.id);
        let mut all: Vec<&'a SessionInfo> = host.sessions.iter().collect();
        // Stable: sessions missing from the order keep the host's, at the end.
        all.sort_by_cached_key(|s| {
            order
                .and_then(|o| o.iter().position(|id| *id == s.key.id))
                .unwrap_or(usize::MAX)
        });
        let (mut extras, grid): (Vec<_>, Vec<_>) = all
            .into_iter()
            .partition(|s| i.hidden.contains(&s.key) || i.free.contains_key(&s.key));
        extras.sort_by_key(|s| (i.hidden.contains(&s.key), name(host, s)));
        let rows = |n: usize| n.div_ceil(grid_cols(n).max(1));
        Group {
            host,
            rows: rows(grid.len()).max(rows(extras.len())),
            grid,
            extras,
        }
    }

    fn split_w(&self) -> f32 {
        if self.grid.is_empty() || self.extras.is_empty() {
            0.0
        } else {
            SPLIT_W
        }
    }

    fn width(&self, cell_w: f32) -> f32 {
        let cols = grid_cols(self.grid.len()) + self.extras.len().div_ceil(self.rows);
        let inner = cols as f32 * (cell_w + GAP) - GAP + self.split_w();
        2.0 * PAD + inner.max(MIN_INNER_W)
    }

    fn height(&self) -> f32 {
        2.0 * PAD + self.rows as f32 * (CELL_H + GAP) - GAP + HOST_H
    }
}

struct Cell<'a> {
    s: &'a SessionInfo,
    rect: Rect,
}

struct Panel<'a> {
    host: &'a HostView,
    rect: Rect,
    cells: Vec<Cell<'a>>,
    /// Between the grid and the extras.
    line: Option<Rect>,
}

struct Lay<'a> {
    panels: Vec<Panel<'a>>,
    /// Sessions of dropped hosts, and the pill that counts them.
    more: Option<(usize, Rect)>,
}

/// A cell holds the folder, not "claude — folder": twins show the folder.
fn name<'a>(host: &'a HostView, s: &'a SessionInfo) -> &'a str {
    crate::card::twin_dir(s, &host.sessions).unwrap_or(s.label())
}

fn open(i: &UiInput) -> f32 {
    i.overlays.dock_open.clamp(0.0, 1.0)
}

fn has_sessions(i: &UiInput) -> bool {
    i.hosts.iter().any(|h| !h.sessions.is_empty())
}

/// The top edge of the fully open panels, however far they have slid.
pub fn open_top(i: &UiInput) -> Option<f32> {
    let tallest = i
        .hosts
        .iter()
        .filter(|h| !h.sessions.is_empty())
        .map(|h| Group::new(i, h).height())
        .reduce(f32::max)?;
    Some(i.viewport.y - MARGIN - tallest)
}

/// The bounds of all panels on screen, when they are (partly) open.
pub fn dock_rect(i: &UiInput) -> Option<Rect> {
    let panels = layout(i)?.panels;
    panels.iter().map(|p| p.rect).reduce(|a, b| a.union(&b))
}

/// The pointer is where the docks should show: the window's bottom edge, or an open panel.
pub fn near(i: &UiInput, p: Vec2) -> bool {
    let edge = Rect::new(0.0, i.viewport.y - MARGIN, i.viewport.x, MARGIN);
    has_sessions(i) && (edge.contains(p) || hit(i, p).is_some())
}

// shortcut: a lone host too wide at the smallest cells, or a panel taller than the window,
// runs off screen; scroll the panel if someone keeps hundreds of sessions on one host.
fn layout<'a>(i: &UiInput<'a>) -> Option<Lay<'a>> {
    let o = open(i);
    if o <= 0.0 || !has_sessions(i) {
        return None;
    }
    let hosts: &'a [HostView] = i.hosts;
    let mut groups: Vec<Group<'a>> = hosts
        .iter()
        .filter(|h| !h.sessions.is_empty())
        .map(|h| Group::new(i, h))
        .collect();
    let width = |gs: &[Group], cell_w: f32| {
        gs.iter().map(|g| g.width(cell_w) + PANEL_GAP).sum::<f32>() - PANEL_GAP
    };
    let mut room = i.viewport.x - 2.0 * MARGIN;
    let mut dropped = 0;
    if width(&groups, MIN_CELL_W) > room {
        let mut rank: Vec<&Group> = groups.iter().collect();
        rank.sort_by_key(|g| Reverse(g.host.sessions.iter().map(|s| s.status).max()));
        let mut left = room - MORE_W;
        let mut kept = Vec::new();
        for g in rank {
            let w = g.width(MIN_CELL_W) + PANEL_GAP;
            if kept.is_empty() || w <= left {
                left -= w;
                kept.push(g.host.id);
            } else {
                dropped += g.host.sessions.len();
            }
        }
        groups.retain(|g| kept.contains(&g.host.id));
    }
    let more_w = if dropped > 0 { PANEL_GAP + MORE_W } else { 0.0 };
    room -= more_w;
    let mut cell_w = CELL_W;
    while cell_w > MIN_CELL_W && width(&groups, cell_w) > room {
        cell_w -= 1.0;
    }

    let mut x = (i.viewport.x - width(&groups, cell_w) - more_w) / 2.0;
    let tallest = groups.iter().map(Group::height).fold(0.0, f32::max);
    let bottom = i.viewport.y - MARGIN + (1.0 - o) * (tallest + MARGIN);
    let mut panels = Vec::new();
    for g in &groups {
        let h = g.height();
        let rect = Rect::new(x, bottom - h, g.width(cell_w), h);
        x += rect.w + PANEL_GAP;
        let cols = grid_cols(g.grid.len());
        let (left, top) = (rect.x + PAD, rect.y + PAD);
        let cell = |s: &'a SessionInfo, col: usize, row: usize| {
            let split = if col >= cols { g.split_w() } else { 0.0 };
            let x = left + col as f32 * (cell_w + GAP) + split;
            let y = top + row as f32 * (CELL_H + GAP);
            Cell {
                s,
                rect: Rect::new(x, y, cell_w, CELL_H),
            }
        };
        let grid = g.grid.iter().enumerate();
        let extras = g.extras.iter().enumerate();
        panels.push(Panel {
            host: g.host,
            rect,
            cells: grid
                .map(|(n, s)| cell(s, n % cols, n / cols))
                .chain(extras.map(|(n, s)| cell(s, cols + n / g.rows, n % g.rows)))
                .collect(),
            line: (g.split_w() > 0.0).then(|| {
                let x = left + cols as f32 * (cell_w + GAP);
                Rect::new(x, top, 1.0, h - 2.0 * PAD - HOST_H)
            }),
        });
    }
    let more = (dropped > 0).then(|| (dropped, Rect::new(x, bottom - CELL_H, MORE_W, CELL_H)));
    Some(Lay { panels, more })
}

/// The tab at the bottom edge that reopens a closed dock (sessions to show).
pub fn tab_rect(i: &UiInput) -> Option<Rect> {
    (open(i) <= 0.0 && has_sessions(i)).then(|| {
        Rect::new(
            (i.viewport.x - TAB_W) / 2.0,
            i.viewport.y - TAB_H,
            TAB_W,
            TAB_H,
        )
    })
}

pub(crate) fn build(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let t = i.theme;
    if let Some(r) = tab_rect(i) {
        // Tucked below the screen edge so only the top corners look round.
        let body = Rect::new(r.x, r.y, r.w, r.h + 8.0);
        out.push(shape(body, 6.0, t.surface, t.line, 1.0));
        let lit = *i.hover == Hit::DockToggle;
        let c = if lit { t.text } else { t.muted };
        let x = r.x + (r.w - est_w("⌃", 14.0)) / 2.0;
        out.push(text_mid(x, r.center().y + 2.0, "⌃", 14.0, 500, c, None));
    }
    let Some(lay) = layout(i) else { return };
    for p in &lay.panels {
        let r = p.rect;
        out.push(shape(r, 16.0, t.surface, t.line, 1.0));
        if let Some(l) = p.line {
            out.push(shape(l, 0.0, t.line, Rgba::default(), 0.0));
        }
        for c in &p.cells {
            build_cell(i, c, name(p.host, c.s), out);
        }
        out.push(text_mid(
            r.x + PAD,
            r.bottom() - PAD - HOST_H / 2.0,
            &p.host.name,
            11.0,
            600,
            t.faint,
            Some(r.w - 2.0 * PAD),
        ));
    }
    if let Some((n, r)) = lay.more {
        out.push(shape(r, r.h / 2.0, t.surface, t.line, 1.0));
        let s = format!("+{n}");
        let x = r.center().x - est_w(&s, 12.0) / 2.0;
        out.push(text_mid(x, r.center().y, &s, 12.0, 500, t.muted, None));
    }
}

fn build_cell(i: &UiInput, cell: &Cell, name: &str, out: &mut Vec<DrawCmd>) {
    let (t, r, key, st) = (i.theme, cell.rect, &cell.s.key, cell.s.status);
    let a = if i.hidden.contains(key) {
        HIDDEN_ALPHA
    } else {
        1.0
    };
    let (fill, border, ink, text) = match st {
        AgentStatus::Asking => (t.status(st), t.status(st), Some(t.ink), t.ink),
        AgentStatus::Exited => (t.surface, Rgba::hex(0x5A2427), None, t.text),
        AgentStatus::Running => (t.raised, t.edge, None, t.muted),
        AgentStatus::Working => (t.raised, t.edge, Some(t.text), t.muted),
        AgentStatus::Done => (t.raised, t.edge, None, t.faint),
        AgentStatus::None => (t.surface, t.line, Some(Rgba::hex(0x3A3A3A)), t.faint),
    };
    if st == AgentStatus::Asking {
        let glow = fill.alpha(0.22 * a);
        out.push(shape(r.inflate(GLOW), 12.0, glow, Rgba::default(), 0.0));
    }
    let (border, border_w) = if i.focus == Some(key) {
        (t.text, 1.5)
    } else {
        (border, 1.0)
    };
    out.push(shape(r, 8.0, fill.alpha(a), border.alpha(a), border_w));
    let named = r.w >= NAME_MIN_W;
    let lamp_x = if named {
        r.x + INSET
    } else {
        r.center().x - LAMP / 2.0
    };
    let slot = Rect::new(lamp_x, r.center().y - LAMP / 2.0, LAMP, LAMP);
    let since = i.anim.get(key).map_or(0.0, |an| an.status_at);
    // lamp ignores `ink` for None, so a Running dot in dim grey stands in.
    let lamp_st = match st {
        AgentStatus::None => AgentStatus::Running,
        s => s,
    };
    lamp(i, lamp_st, since, slot, a, ink, out);
    if named {
        let x = slot.right() + INSET;
        let max_w = Some(r.right() - INSET - x);
        let c = text.alpha(a);
        out.push(text_mid(x, r.center().y, name, 11.0, 400, c, max_w));
    }
}

pub(crate) fn hit(i: &UiInput, p: Vec2) -> Option<Hit> {
    if tab_rect(i).is_some_and(|r| r.contains(p)) {
        return Some(Hit::DockToggle);
    }
    let lay = layout(i)?;
    if lay.more.is_some_and(|(_, r)| r.contains(p)) {
        return Some(Hit::DockBlank);
    }
    let panel = lay.panels.iter().find(|x| x.rect.contains(p))?;
    if let Some(c) = panel.cells.iter().find(|c| c.rect.contains(p)) {
        return Some(Hit::DockSession(c.s.key.clone()));
    }
    Some(if p.y >= panel.rect.bottom() - PAD - HOST_H {
        Hit::DockHost(panel.host.id)
    } else {
        Hit::DockBlank
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::fixture::{Fx, find_text, k, on};
    use tc_types::SessionKey;

    fn fx_open() -> Fx {
        let mut fx = Fx::new();
        fx.overlays.dock_open = 1.0;
        fx
    }

    fn cmds(i: &UiInput) -> Vec<DrawCmd> {
        let mut out = Vec::new();
        build(i, &mut out);
        out
    }

    /// Adds session `$id`, named `s<id>`, to a host.
    fn add(fx: &mut Fx, host: usize, id: u32, status: AgentStatus) -> SessionKey {
        let mut s = fx.hosts[1].sessions[0].clone();
        s.key = SessionKey {
            host,
            id: format!("${id}"),
        };
        s.name = format!("s{id}");
        s.status = status;
        let key = s.key.clone();
        fx.hosts[host].sessions.push(s);
        key
    }

    fn cell(i: &UiInput, key: &SessionKey) -> Rect {
        let lay = layout(i).expect("open dock");
        let mut cells = lay.panels.iter().flat_map(|p| &p.cells);
        cells.find(|c| c.s.key == *key).expect("cell").rect
    }

    /// Fill of the shape drawn exactly at `r`.
    fn fill_at(out: &[DrawCmd], r: Rect) -> Option<Rgba> {
        out.iter().find_map(|c| match c {
            DrawCmd::Shape(s) if s.rect == r => Some(s.fill),
            _ => None,
        })
    }

    #[test]
    fn cells_follow_the_canvas_grid() {
        let mut fx = fx_open();
        add(&mut fx, 1, 10, AgentStatus::Done);
        add(&mut fx, 1, 11, AgentStatus::Done);
        // $3 is missing from the order, so it comes last.
        let order = ["$11", "$2", "$1", "$10"].map(String::from);
        fx.order.insert(1, order.to_vec());
        let i = fx.input();
        let o = cell(&i, &k(11));
        for (n, id) in [11, 2, 1, 10, 3].into_iter().enumerate() {
            let want = Rect::new(
                o.x + (n % 3) as f32 * (CELL_W + GAP),
                o.y + (n / 3) as f32 * (CELL_H + GAP),
                CELL_W,
                CELL_H,
            );
            assert_eq!(cell(&i, &k(id)), want, "${id}");
        }
    }

    #[test]
    fn each_host_has_its_own_panel() {
        let fx = fx_open();
        let i = fx.input();
        let out = cmds(&i);
        let lay = layout(&i).unwrap();
        let [a, b] = &lay.panels[..] else {
            panic!("only hosts with sessions get a panel")
        };
        assert_eq!(b.rect.x - a.rect.right(), PANEL_GAP);
        for p in [a, b] {
            assert_eq!(p.rect.bottom(), i.viewport.y - MARGIN);
            assert!(p.rect.contains(on(find_text(&out, &p.host.name))));
        }
        let between = Vec2::new(a.rect.right() + PANEL_GAP / 2.0, a.rect.center().y);
        assert_eq!(hit(&i, between), None);
        assert_eq!(dock_rect(&i), Some(a.rect.union(&b.rect)));
    }

    #[test]
    fn asking_cell_glows_in_place() {
        let mut fx = fx_open();
        let before = cell(&fx.input(), &k(2));
        assert_eq!(fill_at(&cmds(&fx.input()), before.inflate(GLOW)), None);
        fx.hosts[1].sessions[1].status = AgentStatus::Asking;
        let i = fx.input();
        assert_eq!(cell(&i, &k(2)), before);
        let out = cmds(&i);
        assert_eq!(fill_at(&out, before), Some(i.theme.asking));
        assert!(fill_at(&out, before.inflate(GLOW)).is_some());
    }

    #[test]
    fn free_and_hidden_sit_after_the_grid() {
        let mut fx = fx_open();
        for n in [10, 11] {
            let key = add(&mut fx, 1, n, AgentStatus::Done);
            fx.hidden.insert(key);
        }
        fx.hidden.insert(k(1)); // api
        fx.free.insert(k(3), Vec2::default()); // web-ui
        let i = fx.input();
        let out = cmds(&i);
        let line = layout(&i).unwrap().panels[1].line.expect("line");
        assert_eq!(fill_at(&out, line), Some(i.theme.line));
        // Column by column: the free web-ui, then hidden api, s10, s11.
        let [grid, web, api, s10, s11] = [2, 3, 1, 10, 11].map(|n| cell(&i, &k(n)));
        assert!(grid.right() < line.x && line.right() < web.x);
        assert!(web.x == api.x && web.bottom() < api.y);
        assert!(api.right() < s10.x && s10.y == web.y);
        assert!(s10.x == s11.x && s11.y == api.y);
        assert_eq!(fill_at(&out, web), Some(i.theme.raised));
        assert_eq!(fill_at(&out, api), Some(i.theme.asking.alpha(HIDDEN_ALPHA)));
        assert_eq!(hit(&i, api.center()), Some(Hit::DockSession(k(1))));
    }

    #[test]
    fn a_gone_grid_tile_closes_the_gap() {
        let mut fx = fx_open();
        let order = ["$1", "$2", "$3"].map(String::from);
        fx.order.insert(1, order.to_vec());
        let seat = cell(&fx.input(), &k(2));
        fx.hosts[1].sessions.remove(1); // $2, still listed in the order
        let i = fx.input();
        let moved = cell(&i, &k(3));
        assert_eq!((moved.x, moved.y), (seat.x, cell(&i, &k(1)).y));
    }

    #[test]
    fn docks_squeeze_then_drop_quiet_hosts() {
        fn wide(fx: &Fx) -> UiInput<'_> {
            let mut i = fx.input();
            i.viewport = Vec2::new(800.0, 600.0);
            i
        }
        let mut fx = fx_open();
        // 36 sessions each on devbox and web.
        for n in 10..43 {
            add(&mut fx, 1, n, AgentStatus::Done);
        }
        for n in 0..36 {
            add(&mut fx, 2, n, AgentStatus::Done);
        }
        let i = wide(&fx);
        let lay = layout(&i).unwrap();
        assert!(lay.panels.len() == 3 && lay.more.is_none());
        let w = cell(&i, &k(1)).w;
        assert!((MIN_CELL_W..NAME_MIN_W).contains(&w), "{w}");
        let names = |c: &DrawCmd| matches!(c, DrawCmd::Text(t) if t.text == "api");
        assert!(!cmds(&i).iter().any(names), "no room for names");
        let r = dock_rect(&i).unwrap();
        assert!(r.x >= 16.0 && r.right() <= 784.0, "{r:?}");

        // 100 on devbox and 144 on web, then one asking on the last host.
        for n in 43..107 {
            add(&mut fx, 1, n, AgentStatus::Done);
        }
        for n in 36..144 {
            add(&mut fx, 2, n, AgentStatus::Done);
        }
        let urgent = add(&mut fx, 3, 1, AgentStatus::Asking);
        let i = wide(&fx);
        let lay = layout(&i).unwrap();
        let hosts: Vec<_> = lay.panels.iter().map(|p| p.host.id).collect();
        assert_eq!(hosts, [0, 1, 3], "web is dropped");
        let c = cell(&i, &urgent);
        assert_eq!(hit(&i, c.center()), Some(Hit::DockSession(urgent)));
        find_text(&cmds(&i), "+144");
        let (_, more) = lay.more.unwrap();
        let r = dock_rect(&i).unwrap();
        assert!(r.x >= 16.0 && r.right() < more.x && more.right() <= 784.0);
        assert!(r.y >= 0.0 && r.bottom() <= 600.0);
    }

    #[test]
    fn near_covers_the_edge_and_open_panels() {
        let mut fx = fx_open();
        let (a, b) = {
            let lay = layout(&fx.input()).unwrap();
            (lay.panels[0].rect, lay.panels[1].rect)
        };
        let gap = Vec2::new(a.right() + PANEL_GAP / 2.0, a.center().y);
        assert!(near(&fx.input(), b.center()));
        assert!(!near(&fx.input(), gap), "between panels");

        fx.overlays.dock_open = 0.0;
        let i = fx.input();
        assert!(!near(&i, b.center()), "closed");
        for (x, y, want) in [
            (0.0, 784.0, true),
            (1279.0, 799.0, true),
            (640.0, 783.0, false),
            (640.0, 800.0, false),
            (-1.0, 790.0, false),
        ] {
            assert_eq!(near(&i, Vec2::new(x, y)), want, "{x}, {y}");
        }
    }

    #[test]
    fn clicking_cells_and_names() {
        let mut fx = fx_open();
        let i = fx.input();
        let out = cmds(&i);
        let api = find_text(&out, "api");
        let c = cell(&i, &k(1));
        assert_eq!(hit(&i, on(api)), Some(Hit::DockSession(k(1))));
        assert!(api.pos.x + api.max_w.unwrap() <= c.right());
        assert_eq!(
            hit(&i, on(find_text(&out, "devbox"))),
            Some(Hit::DockHost(1))
        );
        let padding = Vec2::new(c.x - 1.0, c.y);
        assert_eq!(hit(&i, padding), Some(Hit::DockBlank));

        // Half open, the cell is hit where it's drawn, not where it will end up.
        fx.overlays.dock_open = 0.5;
        let i = fx.input();
        assert_eq!(hit(&i, c.center()), None);
        let now = cell(&i, &k(1)).center();
        assert_eq!(hit(&i, now), Some(Hit::DockSession(k(1))));
    }

    #[test]
    fn closed_or_empty_dock_has_no_panel() {
        let mut fx = Fx::new();
        let i = fx.input();
        assert!(dock_rect(&i).is_none());
        assert_eq!(hit(&i, Vec2::new(640.0, 760.0)), None);

        fx.overlays.dock_open = 1.0;
        for h in &mut fx.hosts {
            h.sessions.clear();
        }
        let i = fx.input();
        assert!(dock_rect(&i).is_none() && cmds(&i).is_empty());
        assert!(!near(&i, Vec2::new(640.0, 790.0)), "nothing to show");
    }

    #[test]
    fn none_cell_glyph_is_dim_grey() {
        let fx = fx_open();
        let i = fx.input();
        let c = cell(&i, &fx.hosts[0].sessions[0].key);
        let grey = Rgba::hex(0x3A3A3A);
        assert!(cmds(&i).iter().any(
            |d| matches!(d, DrawCmd::Shape(s) if s.fill == grey && c.contains(s.rect.center()))
        ));
    }

    #[test]
    fn a_closed_dock_shows_a_tab_that_reopens_it() {
        let mut fx = Fx::new();
        fx.overlays.dock_open = 0.0;
        let i = fx.input();
        let r = tab_rect(&i).expect("tab");
        assert!(r.bottom() <= i.viewport.y && r.bottom() > i.viewport.y - 30.0);
        assert!((r.center().x - i.viewport.x / 2.0).abs() < 0.5);
        assert_eq!(hit(&i, r.center()), Some(Hit::DockToggle));
        assert!(!cmds(&i).is_empty(), "the tab is drawn");
        let fo = fx_open();
        let open = fo.input();
        assert!(tab_rect(&open).is_none(), "no tab while open");
    }

    #[test]
    fn twin_sessions_show_their_folder() {
        let mut fx = fx_open();
        for (n, dir) in [(1, "/w/alpha"), (2, "/w/beta")] {
            let s = &mut fx.hosts[1].sessions[n - 1];
            s.name = "claude".into();
            s.path = dir.into();
        }
        let i = fx.input();
        let out = cmds(&i);
        find_text(&out, "alpha");
        find_text(&out, "beta");
    }
}
