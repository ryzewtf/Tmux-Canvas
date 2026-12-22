//! A tile: body, content, title bar, hover buttons, selection check, resize handle.

use std::f64::consts::TAU;

use tc_layout::{TITLE_H, content_rect, letterbox, tile_card_alpha};
use tc_types::{
    AgentStatus, DrawCmd, Rect, Rgba, SessionInfo, SessionKey, Shape, ShapeKind, Vec2, WindowInfo,
};

use crate::card;
use crate::fmt::fmt_since;
use crate::input::{Hit, TileButton, UiInput};
use crate::subs;
use crate::world::{CLEAR, est_w, host, mid_y, px, session, shape, text};

const PAD: f32 = 10.0;
const BTN: f32 = 16.0;
const BTN_GAP: f32 = 4.0;
const CHECK: f32 = 14.0;
const SIZE: f32 = 12.0;
/// Title text never renders below this many screen px (W9.2).
const MIN_TEXT_PX: f32 = 11.0;
/// Corner radius of tiles and their title bars (world).
pub const RADIUS: f32 = 8.0;
/// Screen px.
const CORNER_PX: f32 = 12.0;
/// Status pill (neutral bar), at chrome scale 1: text size, height, side padding, glyph slot,
/// and the gap between glyph and text.
const PILL_TEXT: f32 = 11.0;
const PILL_H: f32 = 18.0;
const PILL_PAD: f32 = 8.0;
const PILL_GLYPH: f32 = 10.0;
const PILL_GAP: f32 = 6.0;
/// The quiet pill's outline.
const PILL_EDGE: Rgba = Rgba::hex(0x3A3A3A);

/// How much the title bar and its buttons grow when zoomed out (user: "the buttons and title
/// bar should slightly scale up when zoomed out"): 1 at zoom ≥ 1, up to 1.5.
pub fn chrome_scale(zoom: f32) -> f32 {
    (1.0 / zoom.max(1e-3)).powf(0.3).clamp(1.0, 1.5)
}

/// The tile plus its title bar's growth: the bar grows upward, out of the tile's top, so the
/// content area (and so the terminal's size) never changes with zoom. The growth (≤ 14 world
/// units) stays inside the 48-unit gap to the tile above.
pub fn outer_rect(i: &UiInput, r: Rect) -> Rect {
    let up = TITLE_H * (chrome_scale(i.camera.zoom) - 1.0);
    Rect::new(r.x, r.y - up, r.w, r.h + up)
}

/// The title bar: the top of the outer rect, `TITLE_H` × scale tall.
fn bar_rect(i: &UiInput, r: Rect) -> Rect {
    let o = outer_rect(i, r);
    Rect::new(o.x, o.y, o.w, TITLE_H * chrome_scale(i.camera.zoom))
}

/// Title-bar geometry, shared by drawing and hit testing (world units).
struct Title<'a> {
    bar: Rect,
    /// chrome_scale: every length below is already multiplied by it.
    f: f32,
    /// Text size: SIZE × f, but never under MIN_TEXT_PX on screen.
    size: f32,
    /// The text fits the bar; below zoom ≈ 0.33 it would spill out (the card shows the name).
    show_text: bool,
    /// The card is showing: the bar is filled with the status (`Theme::solid_bar`) and leads
    /// with a lamp; otherwise it is neutral with a status pill on the right.
    solid: bool,
    /// Only drawn on a solid bar.
    lamp: Rect,
    name: Rect,
    name_max: f32,
    host_x: f32,
    /// The host name fits after the name; dropped (after the tabs) when the bar is too narrow.
    show_host: bool,
    tabs: Vec<(Rect, &'a WindowInfo)>,
    /// The right-hand label, `"{short} {since}"`, and where it starts.
    since_x: f32,
    since: String,
    /// Its text size: `size`, or the pill's own size inside a pill.
    since_size: f32,
    /// Neutral bar with a status: the pill around `since`, and the scale its lengths use.
    pill: Option<(Rect, f32)>,
    /// The subagents chip: its rect and text, left of the status label.
    chip: Option<(Rect, String)>,
    /// The "You should know" badge: its rect and text (the tag, or `!`), left of the status.
    note: Option<(Rect, String)>,
    check: Rect,
    buttons: Vec<(TileButton, Rect)>,
}

fn title<'a>(i: &UiInput, k: &SessionKey, r: Rect, s: Option<&'a SessionInfo>) -> Title<'a> {
    let bar = bar_rect(i, r);
    let f = chrome_scale(i.camera.zoom);
    let (btn, gap, chk) = (BTN * f, BTN_GAP * f, CHECK * f);
    let size = (SIZE * f).max(MIN_TEXT_PX / i.camera.zoom.max(1e-3));
    let show_text = size <= bar.h;
    let cy = bar.center().y;
    let mut buttons = Vec::new();
    if hovered(i, k) {
        let custom = i.anim.get(k).is_some_and(|a| a.custom_size);
        let mut x = r.right() - 8.0 * f - btn;
        for b in [TileButton::Close, TileButton::Reset, TileButton::FullScreen] {
            if b != TileButton::Reset || custom {
                buttons.push((b, Rect::new(x, cy - btn / 2.0, btn, btn)));
                x -= btn + gap;
            }
        }
        buttons.reverse();
    }
    // The check and everything left of it keep their place whether or not buttons show.
    let buttons_w = 3.0 * btn + 2.0 * gap;
    let check = Rect::new(
        r.right() - 8.0 * f - buttons_w - 6.0 * f - chk,
        cy - chk / 2.0,
        chk,
        chk,
    );
    let st = s.map_or(AgentStatus::None, |s| s.status);
    // The same predicate as `hit`'s card test, so a neutral bar never sits over a card.
    let solid = lod(i, k, r, s).1 > 0.5;
    let lamp = Rect::new(r.x + PAD * f, cy - 7.0 * f, 14.0 * f, 14.0 * f);
    let name_x = if solid {
        lamp.right() + 6.0 * f
    } else {
        r.x + PAD * f
    };
    // The name always keeps room for at least its ellipsis: the right label yields first.
    let min_right = name_x + est_w("…", size);
    let mut since = status_line(st, &fmt_since(i.unix_now, s.and_then(|s| s.since)));
    let end = check.x - 8.0 * f;
    let pilled = (!solid && st != AgentStatus::None)
        .then(|| {
            let ps = (PILL_TEXT * f).max(MIN_TEXT_PX / i.camera.zoom.max(1e-3)) / PILL_TEXT;
            let lead = (PILL_PAD + PILL_GLYPH + PILL_GAP) * ps;
            let w = lead + est_w(&since, PILL_TEXT * ps) + PILL_PAD * ps;
            let h = PILL_H * ps;
            let p = Rect::new(end - w, cy - h / 2.0, w, h);
            (p.x + lead, PILL_TEXT * ps, Some((p, ps)), p.x - 8.0 * f)
        })
        .filter(|v| v.3 >= min_right);
    let (since_x, since_size, pill, right) = match pilled {
        Some(v) => v,
        None => {
            let x = end - est_w(&since, size);
            if x - 8.0 * f >= min_right {
                (x, size, None, x - 8.0 * f)
            } else {
                since.clear();
                (end, size, None, end)
            }
        }
    };
    // A label in a rounded rect ending at `right`, if the name keeps its room.
    let fit = |label: &str, right: f32| {
        let (w, h) = (est_w(label, size) + 1.2 * size, 1.5 * size);
        let x = right - w;
        (show_text && x - 8.0 * f >= min_right)
            .then(|| (Rect::new(x, cy - h / 2.0, w, h), label.to_string()))
    };
    // Before the chip, so the chip is the first to go in a narrow bar.
    let note = s
        .and_then(|s| s.note.as_ref())
        .and_then(|n| fit(&n.tag, right).or_else(|| fit("!", right)));
    let right = note.as_ref().map_or(right, |(r, _)| r.x - 8.0 * f);
    let chip = s
        .and_then(|s| subs::chip(s, i.unix_now))
        .and_then(|label| fit(&label, right));
    let right = chip.as_ref().map_or(right, |(r, _)| r.x - 8.0 * f);
    let avail = (right - name_x).max(0.0);
    let name_full = est_w(&name(i, k, s), size);
    let host_w = est_w(host_name(i, k), size);
    let show_host = name_x + name_full.min(avail * 0.45) + 10.0 * f + host_w <= right;
    // Without the host, the name may use the whole bar.
    let name_max = if show_host { avail * 0.45 } else { avail };
    let name_w = name_full.min(name_max);
    let host_x = name_x + name_w + 10.0 * f;
    let mut x = host_x + host_w + 14.0 * f;
    let mut tabs = Vec::new();
    // One window is already named by the title; tabs only help to pick among several, so
    // they show all together or not at all.
    let windows = s.map_or(&[][..], |s| &s.windows);
    for w in windows
        .iter()
        .filter(|_| windows.len() > 1 && show_host && show_text)
    {
        let tw = est_w(&tab_label(w), size);
        if x + tw > right {
            tabs.clear();
            break;
        }
        tabs.push((Rect::new(x, bar.y, tw, bar.h), w));
        x += tw + 10.0 * f;
    }
    Title {
        bar,
        f,
        size,
        show_text,
        solid,
        lamp,
        name: Rect::new(name_x, bar.y, name_w, bar.h),
        name_max,
        host_x,
        show_host,
        tabs,
        since_x,
        since,
        since_size,
        pill,
        chip,
        note,
        check,
        buttons,
    }
}

/// Where the subagents popover hangs: the chip, or the bar's right end when only the card's
/// `+N more` row is hovered and the bar has no room for the chip.
pub(crate) fn subs_anchor(i: &UiInput, k: &SessionKey, r: Rect) -> Rect {
    match title(i, k, r, session(i, k)).chip {
        Some((c, _)) => c,
        None => {
            let bar = bar_rect(i, r);
            Rect::new(bar.right(), bar.bottom(), 0.0, 0.0)
        }
    }
}

/// `"{short} {since}"`, either part possibly empty (no status: just the age).
pub(crate) fn status_line(st: AgentStatus, since: &str) -> String {
    format!("{} {since}", st.short()).trim().to_string()
}

/// Where the title bar draws the session name (world), for the rename field.
pub(crate) fn name_rect(i: &UiInput, k: &SessionKey, r: Rect) -> Rect {
    title(i, k, r, session(i, k)).name
}

fn name(i: &UiInput, k: &SessionKey, s: Option<&SessionInfo>) -> String {
    let siblings = host(i, k.host).map_or(&[][..], |h| &h.sessions);
    s.map_or_else(|| k.id.clone(), |s| card::display_name(s, siblings))
}

fn host_name<'a>(i: &UiInput<'a>, k: &SessionKey) -> &'a str {
    host(i, k.host).map_or("", |h| &h.name)
}

fn tab_label(w: &WindowInfo) -> String {
    format!("{}:{}", w.index, w.name)
}

/// The pointer is over any part of this tile.
fn hovered(i: &UiInput, k: &SessionKey) -> bool {
    matches!(i.hover,
        Hit::Title(h) | Hit::Name(h) | Hit::Tab(h, _) | Hit::Button(h, _) | Hit::Check(h)
        | Hit::Resize(h) | Hit::Terminal(h, _) | Hit::Card(h) | Hit::CardAct(h, _)
        | Hit::Subs(h) if h == k)
}

/// Letterboxed terminal rect and the card's crossfade alpha. The grid is the tile terminal's
/// (it differs from the session's while another client sizes a `fit_to_tile` session).
fn lod(i: &UiInput, k: &SessionKey, r: Rect, s: Option<&SessionInfo>) -> (Rect, f32) {
    let (cols, rows) = i
        .anim
        .get(k)
        .and_then(|a| a.grid)
        .or(s.map(|s| (s.cols, s.rows)))
        .unwrap_or((0, 0));
    let lb = letterbox(content_rect(r), cols, rows, i.cell_aspect);
    (
        lb,
        tile_card_alpha(r, i.camera.zoom, i.cell_aspect, i.tile_cols),
    )
}

/// Status lamp filling `slot`'s center, one glyph per status so color is never the only cue:
/// Asking a dot in a thin ring, Exited a ×, Done a bare check, Working
/// and Running a dot, None a dim dot. `alpha` fades it. `ink`: drawn on a status fill, where
/// the status color would vanish, so any status lamp takes this color instead.
pub(crate) fn lamp(
    i: &UiInput,
    st: AgentStatus,
    status_at: f64,
    slot: Rect,
    alpha: f32,
    ink: Option<Rgba>,
    out: &mut Vec<DrawCmd>,
) {
    let t = i.theme;
    let color = match ink {
        Some(c) if st != AgentStatus::None => c,
        _ => t.status(st),
    };
    if st == AgentStatus::Done {
        let progress = if i.reduce_motion {
            1.0
        } else {
            ((i.now - status_at) / 0.25).clamp(0.0, 1.0) as f32
        };
        out.push(DrawCmd::Shape(Shape {
            rect: slot,
            radius: 0.0,
            fill: CLEAR,
            border: color.alpha(alpha),
            border_w: 0.0,
            light: None,
            kind: ShapeKind::Check {
                progress,
                boxed: false,
            },
        }));
        return;
    }
    let m = slot.center();
    if st == AgentStatus::Exited {
        let gs = slot.h;
        out.push(text(
            Vec2::new(m.x - est_w("×", gs) / 2.0, m.y - gs * 0.6),
            "×",
            gs,
            700,
            color.alpha(alpha),
            None,
        ));
        return;
    }
    let mut c = color.alpha(alpha);
    if st == AgentStatus::Working && !i.reduce_motion {
        c = c.alpha(0.6 + 0.4 * (0.5 + 0.5 * (TAU * i.now / 2.0).sin()) as f32);
    }
    let d = slot.w * 8.0 / 14.0;
    let dot = |d: f32| Rect::new(m.x - d / 2.0, m.y - d / 2.0, d, d);
    out.push(shape(dot(d), d / 2.0, c, CLEAR, 0.0));
    if st == AgentStatus::Asking {
        let r = 1.8 * d;
        out.push(shape(dot(r), r / 2.0, CLEAR, c, px(i)));
    }
}

pub(crate) fn build(i: &UiInput, k: &SessionKey, r: Rect, out: &mut Vec<DrawCmd>) {
    let (t, w) = (i.theme, px(i));
    let s = session(i, k);
    let st = s.map_or(AgentStatus::None, |s| s.status);
    let a = i.anim.get(k).copied().unwrap_or_default();
    let outer = outer_rect(i, r);
    let tl = title(i, k, r, s);
    let tb = tl.bar;
    out.push(shape(outer, RADIUS, t.surface, CLEAR, 0.0));
    // Zoomed out, status fills the title bar. Shapes only round all four corners, so the
    // fill runs one radius past the bar and an opaque surface strip squares off its bottom.
    let (bar_fill, ink) = t.solid_bar(st);
    if tl.solid {
        let bar = Rect::new(tb.x, tb.y, tb.w, tb.h + RADIUS);
        out.push(shape(bar, RADIUS, bar_fill, CLEAR, 0.0));
        let below = Rect::new(tb.x, tb.bottom(), tb.w, RADIUS);
        out.push(shape(below, 0.0, t.surface, CLEAR, 0.0));
    }

    let c = content_rect(r);
    let (lb, ca) = lod(i, k, r, s);
    if ca < 1.0 {
        out.push(DrawCmd::Terminal {
            key: k.clone(),
            rect: lb,
            alpha: 1.0 - ca,
        });
    }
    if ca > 0.0 {
        card::build(i, s, a.status_at, c, ca, out);
    }
    if a.disconnected {
        out.push(shape(c, 0.0, t.void.alpha(0.5), CLEAR, 0.0));
        let msg = "Reconnecting…";
        let m = c.center();
        out.push(text(
            Vec2::new(m.x - est_w(msg, 14.0) / 2.0, m.y - 14.0 * 0.6),
            msg,
            14.0,
            400,
            t.muted,
            None,
        ));
    }
    // Border after the content, so the terminal never covers it.
    out.push(shape(outer, RADIUS, CLEAR, t.line, w));

    let size = tl.size;
    let ty = mid_y(tl.bar.y, tl.bar.h, size);
    // On a solid bar everything is in its ink; muted gray would vanish on a status fill.
    let (fg, muted) = if tl.solid {
        (ink, ink.alpha(0.7))
    } else {
        (t.text, t.muted)
    };
    if tl.solid {
        lamp(i, st, a.status_at, tl.lamp, 1.0, Some(ink), out);
    }
    if tl.show_text {
        out.push(text(
            Vec2::new(tl.name.x, ty),
            &name(i, k, s),
            size,
            600,
            fg,
            Some(tl.name_max),
        ));
        if tl.show_host {
            out.push(text(
                Vec2::new(tl.host_x, ty),
                host_name(i, k),
                size,
                400,
                muted,
                None,
            ));
        }
        for (tr, win) in &tl.tabs {
            let color = if win.active { fg } else { muted };
            out.push(text(
                Vec2::new(tr.x, ty),
                &tab_label(win),
                size,
                400,
                color,
                None,
            ));
            if win.active {
                let bar = Rect::new(tr.x, ty + 1.2 * size + 1.0, tr.w, 1.5);
                out.push(shape(bar, 0.0, fg, CLEAR, 0.0));
            }
        }
        if let Some((cr, label)) = &tl.chip {
            let only_done = label == "✓";
            let (fill, edge, ink) = match (tl.solid, only_done) {
                (true, _) => (CLEAR, fg.alpha(0.5), fg),
                (false, true) => (t.raised, t.edge, t.done),
                (false, false) => (t.raised, t.edge, t.soft),
            };
            out.push(shape(*cr, cr.h / 2.0, fill, edge, w));
            let at = Vec2::new(cr.x + 0.6 * size, mid_y(cr.y, cr.h, size));
            out.push(subs::mono(at, label, size, 500, ink));
        }
        if let Some((nr, label)) = &tl.note {
            let (fill, edge, ink) = match tl.solid {
                true => (CLEAR, fg.alpha(0.5), fg),
                false => (t.raised, t.note, t.note),
            };
            out.push(shape(*nr, nr.h / 2.0, fill, edge, w));
            let at = Vec2::new(nr.x + 0.6 * size, mid_y(nr.y, nr.h, size));
            out.push(text(at, label, size, 600, ink, None));
        }
        let (since_y, since_color, weight) = match tl.pill {
            Some((p, ps)) => {
                // What needs you is filled with its status; the rest is a quiet outline.
                let (fill, border, glyph, label) = if st.needs_you() {
                    (t.status(st), CLEAR, Some(t.ink), t.ink)
                } else {
                    (CLEAR, PILL_EDGE, None, t.text.alpha(0.8))
                };
                out.push(shape(p, p.h / 2.0, fill, border, w));
                let g = PILL_GLYPH * ps;
                let slot = Rect::new(p.x + PILL_PAD * ps, p.center().y - g / 2.0, g, g);
                lamp(i, st, a.status_at, slot, 1.0, glyph, out);
                (mid_y(p.y, p.h, tl.since_size), label, 600)
            }
            None => (ty, muted, if tl.solid { 500 } else { 400 }),
        };
        out.push(text(
            Vec2::new(tl.since_x, since_y),
            &tl.since,
            tl.since_size,
            weight,
            since_color,
            None,
        ));
    }

    if i.selection.contains(k) {
        let progress = match a.selected_at {
            Some(at) if !i.reduce_motion => ((i.now - at) / 0.18).clamp(0.0, 1.0) as f32,
            _ => 1.0,
        };
        out.push(DrawCmd::Shape(Shape {
            rect: tl.check,
            radius: 4.0,
            fill: t.text,
            border: t.surface, // the stroke color
            border_w: 0.0,
            light: None,
            kind: ShapeKind::Check {
                progress,
                boxed: true,
            },
        }));
    }
    let f = tl.f;
    for (b, br) in &tl.buttons {
        out.push(shape(*br, 4.0 * f, t.line, CLEAR, 0.0));
        let m = br.center();
        match b {
            // Inter 4.1 has no ⛶: four corner brackets, the usual "full screen" mark.
            TileButton::FullScreen => {
                for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                    let (cx, cy) = (m.x + sx * 4.5 * f, m.y + sy * 4.5 * f);
                    let (l, th) = (3.5 * f, 1.2 * f);
                    let h = Rect::new(cx.min(cx - sx * l), cy - th / 2.0, l, th);
                    let v = Rect::new(cx - th / 2.0, cy.min(cy - sy * l), th, l);
                    out.push(shape(h, 0.0, t.text, CLEAR, 0.0));
                    out.push(shape(v, 0.0, t.text, CLEAR, 0.0));
                }
            }
            TileButton::Reset | TileButton::Close => {
                let g = if *b == TileButton::Reset { "↺" } else { "×" };
                let gs = 13.0 * f;
                out.push(text(
                    Vec2::new(m.x - est_w(g, gs) / 2.0, m.y - gs * 0.6),
                    g,
                    gs,
                    400,
                    t.text,
                    None,
                ));
            }
        }
    }
    if hovered(i, k) {
        // Resize handle: two short diagonal strokes of pixel dots in the bottom-right corner.
        for (len, n) in [(10.0f32, 5), (6.0, 3)] {
            for j in 0..n {
                let f = j as f32 / (n - 1) as f32 * (len - 3.0);
                let (x, y) = (r.right() + (f - len) * w, r.bottom() - (3.0 + f) * w);
                out.push(shape(
                    Rect::new(x, y, 1.5 * w, 1.5 * w),
                    0.0,
                    t.muted,
                    CLEAR,
                    0.0,
                ));
            }
        }
    }
}

pub(crate) fn hit(i: &UiInput, k: &SessionKey, r: Rect, wp: Vec2) -> Option<Hit> {
    if !outer_rect(i, r).contains(wp) {
        return None;
    }
    let s = session(i, k);
    if wp.y < bar_rect(i, r).bottom() {
        let tl = title(i, k, r, s);
        let k = k.clone();
        return Some(
            if let Some((b, _)) = tl.buttons.iter().find(|(_, br)| br.contains(wp)) {
                Hit::Button(k, *b)
            } else if tl.chip.as_ref().is_some_and(|(c, _)| c.contains(wp)) {
                Hit::Subs(k)
            } else if i.selection.contains(&k) && tl.check.contains(wp) {
                Hit::Check(k)
            } else if let Some((_, w)) = tl.tabs.iter().find(|(tr, _)| tr.contains(wp)) {
                Hit::Tab(k, w.id.clone())
            } else if tl.name.contains(wp) {
                Hit::Name(k)
            } else {
                Hit::Title(k)
            },
        );
    }
    let c = CORNER_PX * px(i);
    if wp.x >= r.right() - c && wp.y >= r.bottom() - c {
        return Some(Hit::Resize(k.clone()));
    }
    Some(if lod(i, k, r, s).1 > 0.5 {
        // Same condition and layout as the filled card drawn by `card::build`.
        let act = s.filter(|s| s.status.needs_you()).and_then(|s| {
            let l = card::layout(i, s, content_rect(r));
            l.buttons
                .into_iter()
                .find(|b| b.0.contains(wp))
                .map(|b| b.2)
        });
        let more = s.is_some_and(|s| {
            card::more_rect(i, s, content_rect(r)).is_some_and(|m| m.contains(wp))
        });
        match act {
            Some(a) => Hit::CardAct(k.clone(), a),
            None if more => Hit::Subs(k.clone()),
            None => Hit::Card(k.clone()),
        }
    } else {
        Hit::Terminal(k.clone(), wp)
    })
}

#[cfg(test)]
mod tests {
    use tc_types::{TITLE_TINT, TextRun};

    use super::*;
    use crate::world::tests::{Fx, key, texts};

    #[test]
    fn card_switch_follows_the_camera_not_the_text_size() {
        // Ctrl+- (more columns) on one tile, Ctrl++ (fewer) on another: at one camera zoom
        // both show the card, or neither does.
        let mut fx = Fx::new();
        let (k, r) = (key(1), fx.tiles[&key(1)]);
        let alpha = |fx: &mut Fx, cols: u16, zoom: f32| {
            let rows = tc_layout::fit_rows(cols, 0.5);
            fx.anim.entry(k.clone()).or_default().grid = Some((cols, rows));
            let mut i = fx.input();
            i.camera.zoom = zoom;
            lod(&i, &k, r, None).1
        };
        for zoom in [0.05, 0.2, 0.35, 0.5, 1.0] {
            let base = alpha(&mut fx, 80, zoom);
            assert_eq!(alpha(&mut fx, 160, zoom), base, "zoomed-out text at {zoom}");
            assert_eq!(alpha(&mut fx, 50, zoom), base, "zoomed-in text at {zoom}");
        }
    }

    /// The title-bar texts tile `n` draws at `zoom`.
    fn title_runs(fx: &Fx, n: u32, zoom: f32) -> Vec<TextRun> {
        let mut i = fx.input();
        i.camera.zoom = zoom;
        let r = fx.tiles[&key(n)];
        let mut out = Vec::new();
        build(&i, &key(n), r, &mut out);
        let bar = bar_rect(&i, r);
        texts(&out)
            .filter(|t| t.pos.y < bar.bottom())
            .cloned()
            .collect()
    }

    #[test]
    fn title_text_never_below_11_screen_px() {
        let fx = Fx::new();
        for z in [0.35, 1.0, 2.0] {
            let runs = title_runs(&fx, 1, z);
            assert!(runs.iter().any(|t| t.text == "api"), "{z}: {runs:?}");
            for t in &runs {
                assert!(t.size * z >= 11.0 - 1e-3, "{z}: {t:?}");
            }
        }
    }

    #[test]
    fn title_text_hidden_when_taller_than_bar() {
        let fx = Fx::new();
        let runs = title_runs(&fx, 1, 0.2);
        assert!(!runs.iter().any(|t| t.text == "api"), "{runs:?}");
    }

    #[test]
    fn narrow_title_drops_tabs_then_host() {
        let mut fx = Fx::new();
        let has = |runs: &[TextRun], s: &str| runs.iter().any(|t| t.text == s);
        let wide = title_runs(&fx, 1, 1.0);
        assert!(has(&wide, "devbox") && has(&wide, "1:zsh"), "{wide:?}");
        let r = fx.tiles.get_mut(&key(1)).unwrap();
        // The status pill takes the right of the bar.
        r.w = 300.0;
        let mid = title_runs(&fx, 1, 1.0);
        assert!(has(&mid, "devbox") && !has(&mid, "1:zsh"), "{mid:?}");
        fx.tiles.get_mut(&key(1)).unwrap().w = 240.0;
        let narrow = title_runs(&fx, 1, 1.0);
        assert!(has(&narrow, "api") && !has(&narrow, "devbox"), "{narrow:?}");
    }

    /// Everything tile `n` draws at `zoom`.
    fn tile_cmds(fx: &Fx, n: u32, zoom: f32) -> Vec<DrawCmd> {
        let mut i = fx.input();
        i.camera.zoom = zoom;
        let mut out = Vec::new();
        build(&i, &key(n), fx.tiles[&key(n)], &mut out);
        out
    }

    fn shapes(out: &[DrawCmd]) -> impl Iterator<Item = &Shape> {
        out.iter().filter_map(|c| match c {
            DrawCmd::Shape(s) => Some(s),
            _ => None,
        })
    }

    /// The status pill: a fully rounded round-rect, wide but well under the tile's width.
    fn pill<'a>(fx: &Fx, n: u32, out: &'a [DrawCmd]) -> Option<&'a Shape> {
        let tw = fx.tiles[&key(n)].w;
        shapes(out).find(|s| {
            matches!(s.kind, ShapeKind::RoundRect)
                && s.rect.w > 2.0 * s.rect.h
                && s.rect.w < tw / 2.0
                && (s.radius - s.rect.h / 2.0).abs() < 1e-3
        })
    }

    /// The largest zoom (0.005 steps from 1) where tile `n`'s card is showing.
    fn card_zoom(fx: &Fx, n: u32) -> f32 {
        (0..200)
            .map(|j| 1.0 - j as f32 * 0.005)
            .find(|&z| {
                let mut i = fx.input();
                i.camera.zoom = z;
                let k = key(n);
                lod(&i, &k, fx.tiles[&k], session(&i, &k)).1 > 0.5
            })
            .unwrap()
    }

    #[test]
    fn solid_bar_text_uses_ink() {
        let fx = Fx::new();
        let z = card_zoom(&fx, 1);
        let ink = fx.theme.solid_bar(AgentStatus::Asking).1;
        let runs = title_runs(&fx, 1, z);
        let find = |s: &str| runs.iter().find(|t| t.text == s).unwrap();
        assert_eq!(find("devbox").color, ink.alpha(0.7));
        assert_eq!((find("api").color, find("api").weight), (ink, 600));
        assert_eq!(find("Asking 5m").color, ink.alpha(0.7));
        // Wireframe 01: the solid bar's right label is medium.
        assert_eq!(find("Asking 5m").weight, 500);
    }

    #[test]
    fn neutral_bar_has_no_tint() {
        let fx = Fx::new();
        let t = &fx.theme;
        let out = tile_cmds(&fx, 1, 1.0);
        assert!(
            !shapes(&out).any(|s| s.fill == t.asking.alpha(TITLE_TINT)),
            "{out:?}"
        );
        assert_eq!(pill(&fx, 1, &out).map(|p| p.fill), Some(t.asking));
        // No lamp at the left: the name starts at the padding.
        let name = title_runs(&fx, 1, 1.0)
            .into_iter()
            .find(|t| t.text == "api")
            .unwrap();
        assert_eq!(name.pos.x, fx.tiles[&key(1)].x + PAD);
        // Wireframe 01: the name is semibold on both bars.
        assert_eq!(name.weight, 600);
    }

    #[test]
    fn pill_text_is_short_word_and_age() {
        let fx = Fx::new();
        let runs = title_runs(&fx, 1, 1.0);
        let label = runs.iter().find(|t| t.text == "Asking 5m").unwrap();
        assert_eq!((label.color, label.weight), (fx.theme.ink, 600));
        assert_eq!(label.size, PILL_TEXT);
        let out = tile_cmds(&fx, 1, 1.0);
        let p = pill(&fx, 1, &out).unwrap();
        assert!(p.rect.x < label.pos.x && label.pos.x < p.rect.right());
    }

    #[test]
    fn quiet_status_pill_is_outlined() {
        let fx = Fx::new();
        let out = tile_cmds(&fx, 2, 1.0);
        let p = pill(&fx, 2, &out).unwrap();
        assert_eq!((p.fill, p.border), (CLEAR, Rgba::hex(0x3A3A3A)));
        assert!(p.border_w > 0.0);
        let label = title_runs(&fx, 2, 1.0)
            .into_iter()
            .find(|t| t.text == "Working 5m")
            .unwrap();
        assert_eq!(label.color, fx.theme.text.alpha(0.8));
    }

    #[test]
    fn bar_turns_solid_with_the_card() {
        let fx = Fx::new();
        for n in 1..=3 {
            let st = fx.hosts[0].sessions[n as usize - 1].status;
            let r = fx.tiles[&key(n)];
            let z = card_zoom(&fx, n);
            let out = tile_cmds(&fx, n, z);
            let fill = fx.theme.solid_bar(st).0;
            assert!(
                shapes(&out).any(|s| s.rect.x == r.x && s.rect.w == r.w && s.fill == fill),
                "{st:?} at {z}"
            );
            assert!(pill(&fx, n, &out).is_none(), "{st:?} at {z}");
            let above = tile_cmds(&fx, n, z + 0.005);
            assert!(pill(&fx, n, &above).is_some(), "{st:?} at {}", z + 0.005);
        }
    }

    #[test]
    fn narrow_tile_drops_the_pill_before_the_name() {
        let mut fx = Fx::new();
        // Half the columns: square cells keep the terminal (not the card) showing at zoom 4.
        fx.hosts[0].sessions[0].cols = 100;
        fx.tiles.get_mut(&key(1)).unwrap().w = 150.0;
        let r = fx.tiles[&key(1)];
        let zoom = 4.0;
        let mut i = fx.input();
        i.camera.zoom = zoom;
        assert!(
            lod(&i, &key(1), r, session(&i, &key(1))).1 <= 0.5,
            "neutral"
        );
        let out = tile_cmds(&fx, 1, zoom);
        assert!(pill(&fx, 1, &out).is_none(), "{out:?}");
        let name = texts(&out).find(|t| t.text == "api").unwrap();
        assert!(name.max_w.unwrap() > 0.0, "{name:?}");
        // World x < tile x is screen x < the tile's screen x.
        assert!(shapes(&out).all(|s| s.rect.x >= r.x - 1e-3), "{out:?}");
        assert!(texts(&out).all(|t| t.pos.x >= r.x - 1e-3), "{out:?}");
    }

    #[test]
    fn pill_never_overlaps_the_name() {
        let mut fx = Fx::new();
        let long = "n".repeat(60);
        fx.hosts[0].sessions[0].name = long.clone();
        let name = title_runs(&fx, 1, 1.0)
            .into_iter()
            .find(|t| t.text == long)
            .unwrap();
        let out = tile_cmds(&fx, 1, 1.0);
        let p = pill(&fx, 1, &out).unwrap();
        let f = chrome_scale(1.0);
        assert!(name.pos.x + name.max_w.unwrap() <= p.rect.x - 4.0 * f + 1e-3);
    }

    fn lamp_of(st: AgentStatus) -> Vec<DrawCmd> {
        let fx = Fx::new();
        let mut out = Vec::new();
        let slot = Rect::new(0.0, 0.0, 14.0, 14.0);
        lamp(&fx.input(), st, 0.0, slot, 1.0, None, &mut out);
        out
    }

    #[test]
    fn exited_lamp_is_a_cross() {
        let t = tc_types::Theme::default();
        let out = lamp_of(AgentStatus::Exited);
        let cross: Vec<&TextRun> = texts(&out).collect();
        assert_eq!(cross.len(), 1, "{out:?}");
        assert_eq!((cross[0].text.as_str(), cross[0].color), ("×", t.error));
    }

    /// Shapes with only a border: rings.
    fn rings(out: &[DrawCmd]) -> usize {
        out.iter()
            .filter(|c| matches!(c, DrawCmd::Shape(s) if s.fill == CLEAR && s.border_w > 0.0))
            .count()
    }

    #[test]
    fn each_status_has_its_own_glyph() {
        let asking = lamp_of(AgentStatus::Asking);
        assert_eq!((asking.len(), rings(&asking)), (2, 1), "dot and ring");
        let working = lamp_of(AgentStatus::Working);
        assert_eq!((working.len(), rings(&working)), (1, 0), "filled");
    }

    fn with_subs(fx: &mut Fx, ends: &[Option<u64>]) {
        fx.hosts[0].sessions[1].subs = ends
            .iter()
            .enumerate()
            .map(|(n, e)| tc_types::Subagent {
                id: format!("i{n}"),
                kind: "Explore".into(),
                start: 270,
                end: *e,
            })
            .collect();
    }

    #[test]
    fn chip_counts_running() {
        let mut fx = Fx::new();
        with_subs(&mut fx, &[None, None, Some(398)]);
        let runs = title_runs(&fx, 2, 1.0);
        assert!(runs.iter().any(|t| t.text == "⑂ 2"), "{runs:?}");
    }

    #[test]
    fn chip_checks_while_only_lingering() {
        let mut fx = Fx::new();
        with_subs(&mut fx, &[Some(398)]);
        let runs = title_runs(&fx, 2, 1.0);
        assert!(runs.iter().any(|t| t.text == "✓"), "{runs:?}");
    }

    #[test]
    fn no_chip_without_subagents() {
        let fx = Fx::new();
        let runs = title_runs(&fx, 2, 1.0);
        assert!(
            !runs
                .iter()
                .any(|t| t.text.starts_with('⑂') || t.text == "✓")
        );
    }

    #[test]
    fn chip_hover_shows_popover() {
        let mut fx = Fx::new();
        with_subs(&mut fx, &[None]);
        fx.hover = Hit::Subs(key(2));
        let mut out = Vec::new();
        crate::world::build_world(&fx.input(), &mut out);
        let t: Vec<&str> = texts(&out).map(|t| t.text.as_str()).collect();
        assert!(t.contains(&"Explore") && t.contains(&"2m 10s"), "{t:?}");
    }

    #[test]
    fn chip_hit_returns_subs() {
        let mut fx = Fx::new();
        with_subs(&mut fx, &[None]);
        let i = fx.input();
        let r = fx.tiles[&key(2)];
        let c = subs_anchor(&i, &key(2), r);
        assert!(c.w > 0.0);
        assert_eq!(hit(&i, &key(2), r, c.center()), Some(Hit::Subs(key(2))));
    }

    fn with_note(fx: &mut Fx, n: usize) {
        fx.hosts[0].sessions[n].note = Some(tc_types::Note {
            tag: "Heads up".into(),
            line: "The project has no version history.".into(),
        });
    }

    #[test]
    fn note_badge_shows_beside_the_status() {
        let mut fx = Fx::new();
        with_note(&mut fx, 0);
        let runs = title_runs(&fx, 1, 1.0);
        let badge = runs.iter().find(|t| t.text == "Heads up").expect("badge");
        let status = runs.iter().find(|t| t.text == "Asking 5m").expect("status");
        assert_eq!((badge.color, badge.weight), (fx.theme.note, 600));
        let out = tile_cmds(&fx, 1, 1.0);
        // The pill-shaped outline around a text.
        let around = |t: &TextRun| {
            shapes(&out)
                .find(|s| (s.radius - s.rect.h / 2.0).abs() < 1e-3 && s.rect.contains(t.pos))
                .unwrap_or_else(|| panic!("{out:?}"))
        };
        let (edge, p) = (around(badge), around(status));
        assert_eq!(edge.border, fx.theme.note);
        assert!(edge.rect.right() < p.rect.x, "{edge:?} {p:?}");
    }

    #[test]
    fn note_badge_shrinks_to_a_mark() {
        let mut fx = Fx::new();
        with_note(&mut fx, 0);
        let has = |fx: &Fx, s: &str| title_runs(fx, 1, 1.0).iter().any(|t| t.text == s);
        assert!(has(&fx, "Heads up"));
        while has(&fx, "Heads up") {
            let r = fx.tiles.get_mut(&key(1)).unwrap();
            assert!(r.w > 0.0, "the badge never shrank");
            r.w -= 1.0;
        }
        let runs = title_runs(&fx, 1, 1.0);
        assert!(runs.iter().any(|t| t.text == "!"), "{runs:?}");
        assert!(runs.iter().any(|t| t.text == "api"), "{runs:?}");
    }

    #[test]
    fn note_badge_uses_ink_on_a_solid_bar() {
        let mut fx = Fx::new();
        with_note(&mut fx, 0);
        let z = card_zoom(&fx, 1);
        let ink = fx.theme.solid_bar(AgentStatus::Asking).1;
        let runs = title_runs(&fx, 1, z);
        let badge = runs
            .iter()
            .find(|t| t.text == "Heads up" || t.text == "!")
            .unwrap_or_else(|| panic!("{runs:?}"));
        assert_eq!(badge.color, ink);
    }

    #[test]
    fn no_badge_without_a_note() {
        let fx = Fx::new();
        let out = tile_cmds(&fx, 1, 1.0);
        assert!(
            texts(&out).all(|t| t.text != "Heads up" && t.text != "!"),
            "{out:?}"
        );
    }
}
