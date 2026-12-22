//! The jump-to-session picker (mod+P) and the "typing into" badge.

use std::cmp::Reverse;

use tc_types::{AgentStatus, DrawCmd, Rect, Rgba, SessionInfo, SessionKey, Vec2};

use crate::card::display_name;
use crate::fmt::fmt_since;
use crate::input::{Hit, UiInput};
use crate::overlay::{est_w, shape, text_mid};
use crate::world::{host, session};

const JUMP_W: f32 = 520.0;
const JUMP_Y: f32 = 150.0;
const JUMP_HEAD: f32 = 53.0; // 52 search row + 1 border
const JUMP_PAD: f32 = 6.0;
const JUMP_FOOT: f32 = 36.0; // 1 border + 35
const JUMP_MAX: usize = 12;
const JUMP_ROW: f32 = 36.0;

fn jump_row(card: &Rect, n: usize) -> Rect {
    Rect::new(
        card.x + JUMP_PAD,
        card.y + JUMP_HEAD + JUMP_PAD + n as f32 * JUMP_ROW,
        card.w - 2.0 * JUMP_PAD,
        JUMP_ROW,
    )
}

/// Sessions whose shown name or host name contains `query` (any case), most urgent first, then
/// by name; at most JUMP_MAX.
pub fn jump_matches(i: &UiInput, query: &str) -> Vec<SessionKey> {
    let q = query.to_lowercase();
    let mut v: Vec<(Reverse<AgentStatus>, String, SessionKey)> = i
        .hosts
        .iter()
        .flat_map(|h| {
            let q = &q;
            h.sessions.iter().filter_map(move |s| {
                let name = display_name(s, &h.sessions);
                let hit = name.to_lowercase().contains(q) || h.name.to_lowercase().contains(q);
                hit.then(|| (Reverse(s.status), name, s.key.clone()))
            })
        })
        .collect();
    v.sort();
    v.into_iter().take(JUMP_MAX).map(|e| e.2).collect()
}

/// y = 150, pulled up so the card ends 16 px above the bottom edge in a small window.
fn jump_card(i: &UiInput, n: usize) -> Rect {
    let h = JUMP_HEAD + 2.0 * JUMP_PAD + n.max(1) as f32 * JUMP_ROW + JUMP_FOOT;
    let y = JUMP_Y.min(i.viewport.y - h - 16.0).max(0.0);
    Rect::new((i.viewport.x - JUMP_W) * 0.5, y, JUMP_W, h)
}

/// "Asking · 4m"; the age alone for no status, no age when unknown.
fn jump_state(i: &UiInput, s: &SessionInfo) -> String {
    let age = fmt_since(i.unix_now, s.since);
    let parts: Vec<&str> = [s.status.short(), age.as_str()]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect();
    parts.join(" · ")
}

fn hline(r: Rect, c: Rgba) -> DrawCmd {
    shape(r, 0.0, c, Rgba::default(), 0.0)
}

fn magnifier(x: f32, y: f32, c: Rgba, out: &mut Vec<DrawCmd>) {
    out.push(shape(
        Rect::new(x + 2.0, y + 2.0, 10.0, 10.0),
        5.0,
        Rgba::default(),
        c,
        1.5,
    ));
    for d in [11.0, 12.5, 14.0] {
        out.push(hline(Rect::new(x + d - 0.75, y + d - 0.75, 1.5, 1.5), c));
    }
}

pub(crate) fn build_picker(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let Some(j) = &i.overlays.jump else { return };
    let t = i.theme;
    let vp = i.viewport;
    out.push(hline(Rect::new(0.0, 0.0, vp.x, vp.y), t.void.alpha(0.6)));
    let card = jump_card(i, j.matches.len());
    out.push(shape(card, 8.0, t.surface, t.line, 1.0));
    // Search row.
    let cy = card.y + 26.0;
    magnifier(card.x + 16.0, cy - 8.0, t.muted, out);
    out.push(hline(
        Rect::new(card.x, card.y + JUMP_HEAD - 1.0, card.w, 1.0),
        t.line,
    ));
    let total: usize = i.hosts.iter().map(|h| h.sessions.len()).sum();
    let count = format!("{total} sessions");
    let count_x = card.right() - 16.0 - est_w(&count, 12.0);
    out.push(text_mid(count_x, cy, &count, 12.0, 400, t.muted, None));
    let qx = card.x + 42.0;
    let (q, qc) = if j.query.is_empty() {
        ("Jump to a session or host", t.muted)
    } else {
        (j.query.as_str(), t.text)
    };
    let qw = Some((count_x - 10.0 - qx).max(0.0));
    out.push(text_mid(qx, cy, q, 16.0, 400, qc, qw));
    if i.reduce_motion || i.now.rem_euclid(1.0) < 0.5 {
        let x = (qx + est_w(&j.query, 16.0)).min(count_x - 10.0);
        out.push(hline(Rect::new(x, cy - 9.0, 1.0, 18.0), t.text));
    }
    if j.matches.is_empty() {
        let row = jump_row(&card, 0);
        let (x, cy) = (row.x + 10.0, row.center().y);
        let none = "No sessions match";
        out.push(text_mid(x, cy, none, 13.0, 400, t.muted, None));
    }
    for (n, k) in j.matches.iter().enumerate() {
        // A session that vanished while the picker is open keeps its row, empty.
        let (Some(h), Some(s)) = (host(i, k.host), session(i, k)) else {
            continue;
        };
        let row = jump_row(&card, n);
        if n == j.selected {
            out.push(shape(row, 6.0, t.hover, Rgba::default(), 0.0));
        }
        let cy = row.center().y;
        let (dot, ink) = match s.status {
            AgentStatus::None => (t.faint, t.muted),
            AgentStatus::Working => (Rgba::hex(0xE6E6E6), t.text.alpha(0.8)),
            st => (t.status(st), t.status(st)),
        };
        let d = Rect::new(row.x + 10.0, cy - 4.0, 8.0, 8.0);
        out.push(shape(d, 4.0, dot, Rgba::default(), 0.0));
        let state = jump_state(i, s);
        let sw = est_w(&state, 13.0);
        let sx = row.right() - 10.0 - sw;
        out.push(text_mid(sx, cy, &state, 13.0, 400, ink, None));
        let name = display_name(s, &h.sessions);
        out.push(text_mid(
            row.x + 28.0,
            cy,
            &name,
            13.0,
            500,
            t.text,
            Some(120.0),
        ));
        let hx = row.x + 158.0;
        let hw = Some(90.0_f32.min((sx - 10.0 - hx).max(0.0)));
        out.push(text_mid(hx, cy, &h.name, 13.0, 400, t.muted, hw));
    }
    // Footer.
    let fy = card.bottom() - JUMP_FOOT;
    out.push(hline(Rect::new(card.x, fy, card.w, 1.0), t.line));
    let cy = fy + 1.0 + 17.5;
    let urgent = "Most urgent first";
    let ux = card.right() - 16.0 - est_w(urgent, 12.0);
    let hints = "↑ ↓ to move    Enter to fly there    Esc to close";
    let room = (ux - 16.0 - card.x - 16.0).max(0.0);
    out.push(text_mid(
        card.x + 16.0,
        cy,
        hints,
        12.0,
        400,
        t.muted,
        Some(room),
    ));
    out.push(text_mid(ux, cy, urgent, 12.0, 400, t.muted, None));
}

/// Modal: any point -> Some(_).
pub(crate) fn hit_picker(i: &UiInput, p: Vec2) -> Option<Hit> {
    let j = i.overlays.jump.as_ref()?;
    let card = jump_card(i, j.matches.len());
    let n = (0..j.matches.len()).find(|&n| jump_row(&card, n).contains(p));
    Some(n.map_or(Hit::DialogBlank, Hit::JumpItem))
}

fn badge_label(name: &str) -> String {
    format!("Typing into {name}")
}

/// The "Typing into" pill, bottom-centre, 28 px above the edge.
pub(crate) fn badge_rect(i: &UiInput) -> Option<Rect> {
    let name = i.typing_into?;
    let w = (16.0 + 16.0 + 8.0 + est_w(&badge_label(name), 13.0) + 16.0).min(i.viewport.x - 32.0);
    // Above an open dock, which shares the bottom centre; never lower while it slides out.
    let edge = i.viewport.y - 28.0;
    let bottom = crate::dock::dock_rect(i).map_or(edge, |d| edge.min(d.y - 12.0));
    Some(Rect::new((i.viewport.x - w) / 2.0, bottom - 34.0, w, 34.0))
}

/// Keys go to a focused tile that is mostly off screen; say so. Decorative.
pub(crate) fn build_badge(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let (Some(r), Some(name)) = (badge_rect(i), i.typing_into) else {
        return;
    };
    let t = i.theme;
    out.push(shape(r, 17.0, t.surface, t.line, 1.0));
    // 16x12 keyboard: outline, three key dots, a space bar.
    let (kx, ky) = (r.x + 16.0, r.center().y - 6.0);
    out.push(shape(
        Rect::new(kx, ky, 16.0, 12.0),
        2.0,
        Rgba::default(),
        t.text,
        1.2,
    ));
    for dx in [3.5, 6.5, 9.5] {
        out.push(hline(Rect::new(kx + dx, ky + 3.4, 1.0, 1.2), t.text));
    }
    out.push(hline(Rect::new(kx + 4.0, ky + 7.9, 8.0, 1.2), t.text));
    let tx = kx + 16.0 + 8.0;
    let label = badge_label(name);
    let w = Some((r.right() - 16.0 - tx).max(0.0));
    out.push(text_mid(tx, r.center().y, &label, 13.0, 400, t.text, w));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::JumpPicker;
    use crate::overlay::fixture::{Fx, find_text, k, on};
    use crate::overlay::{build_overlays, hit_overlays};

    fn picker(fx: &mut Fx, query: &str, matches: Vec<SessionKey>) {
        fx.overlays.jump = Some(JumpPicker {
            query: query.into(),
            matches,
            selected: 0,
        });
    }

    #[test]
    fn jump_rows_hit() {
        let mut fx = Fx::new();
        // Most urgent first, then by name; the host name matches too.
        let all = jump_matches(&fx.input(), "");
        let local = all[3].clone();
        assert_eq!(all[..3], [k(1), k(2), k(3)]);
        assert_eq!(local.host, 0);
        assert_eq!(jump_matches(&fx.input(), "WEB"), vec![k(3)]);
        assert_eq!(jump_matches(&fx.input(), "dev").len(), 3);
        picker(&mut fx, "a", vec![k(1), k(3)]);
        let cmds = fx.draw();
        assert_eq!(
            find_text(&cmds, "Asking · 5m").color,
            fx.input().theme.asking
        );
        let i = fx.input();
        assert_eq!(
            hit_overlays(&i, on(find_text(&cmds, "web-ui"))),
            Some(Hit::JumpItem(1))
        );
        assert_eq!(
            hit_overlays(&i, on(find_text(&cmds, "api"))),
            Some(Hit::JumpItem(0))
        );
        assert_eq!(
            hit_overlays(&i, Vec2::new(1.0, 1.0)),
            Some(Hit::DialogBlank)
        );
    }

    #[test]
    fn jump_header_counts_all_sessions() {
        let mut fx = Fx::new();
        picker(&mut fx, "web", vec![k(3)]);
        let cmds = fx.draw();
        find_text(&cmds, "4 sessions");
    }

    #[test]
    fn jump_footer_hints() {
        let mut fx = Fx::new();
        picker(&mut fx, "", vec![k(1)]);
        let cmds = fx.draw();
        // One run: the font spaces the hints evenly, an estimated width would not.
        find_text(&cmds, "↑ ↓ to move    Enter to fly there    Esc to close");
        find_text(&cmds, "Most urgent first");
    }

    #[test]
    fn jump_card_fits_a_small_window() {
        let mut fx = Fx::new();
        picker(&mut fx, "", vec![k(1); 12]);
        let mut i = fx.input();
        i.viewport = Vec2::new(800.0, 600.0);
        let card = jump_card(&i, 12);
        assert!(card.bottom() <= 584.0, "{card:?}");
        assert!(card.y >= 0.0);
    }

    #[test]
    fn typing_badge_copy_and_place() {
        let fx = Fx::new();
        let mut i = fx.input();
        i.typing_into = Some("api");
        let mut out = Vec::new();
        build_overlays(&i, &mut out);
        find_text(&out, "Typing into api");
        let r = badge_rect(&i).unwrap();
        assert_eq!(r.bottom(), i.viewport.y - 28.0);
        assert!(matches!(hit_overlays(&i, r.center()), Some(Hit::None)));
    }

    #[test]
    fn typing_badge_sits_above_an_open_dock() {
        let mut fx = Fx::new();
        fx.overlays.dock_open = 1.0;
        let mut i = fx.input();
        i.typing_into = Some("api");
        let dock = crate::dock::dock_rect(&i).expect("open dock");
        let r = badge_rect(&i).unwrap();
        assert!(r.bottom() <= dock.y - 8.0, "badge {r:?} over dock {dock:?}");
    }
}
