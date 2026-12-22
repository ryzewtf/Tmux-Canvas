//! Login banners: one per host that needs a password or 2FA.

use tc_types::{DrawCmd, HostId, HostState, Rect, Vec2};

use crate::input::{Hit, UiInput};
use crate::world::{est_w, mid_y, shape, text};

/// The login tile's session id (tc-app `core::model::LOGIN`); same as frames.rs.
const LOGIN: &str = "login";
const NOTE: &str = "needs a password or 2FA";
const H: f32 = 44.0;
const STEP: f32 = 52.0;
const BTN_H: f32 = 30.0;
const BTN_PAD: f32 = 14.0;

struct Banner<'a> {
    host: HostId,
    name: &'a str,
    label: &'static str,
    rect: Rect,
    button: Rect,
    /// Text widths available to the name and the note.
    name_w: f32,
    note_w: f32,
}

/// Left margin of the banners.
const X: f32 = 16.0;

fn banners<'a>(i: &UiInput<'a>) -> Vec<Banner<'a>> {
    let right = i.viewport.x - 16.0;
    i.hosts
        .iter()
        .filter(|h| h.state == HostState::NeedsAuth)
        .enumerate()
        .map(|(n, h)| {
            let label = if i.tiles.keys().any(|s| s.host == h.id && s.id == LOGIN) {
                "Check now"
            } else {
                "Connect"
            };
            let (nw, tw) = (est_w(&h.name, 14.0), est_w(NOTE, 13.0));
            let btn_w = est_w(label, 13.0) + 2.0 * BTN_PAD;
            let fixed = 16.0 + 12.0 + 12.0 + btn_w + 8.0;
            let w = (fixed + nw + tw).min(right - X).max(btn_w + 16.0);
            let avail = (w - fixed).max(0.0);
            // Shrink name and note in proportion when the banner is clamped.
            let k = (avail / (nw + tw)).min(1.0);
            let y = 16.0 + n as f32 * STEP;
            Banner {
                host: h.id,
                name: &h.name,
                label,
                rect: Rect::new(X, y, w, H),
                button: Rect::new(X + w - 8.0 - btn_w, y + (H - BTN_H) / 2.0, btn_w, BTN_H),
                name_w: nw * k,
                note_w: tw * k,
            }
        })
        .collect()
}

/// Bottom of the lowest banner reaching past `x`, if any (toasts start below it).
pub fn bottom_right_of(i: &UiInput, x: f32) -> Option<f32> {
    banners(i)
        .iter()
        .filter(|b| b.rect.right() > x)
        .map(|b| b.rect.bottom())
        .reduce(f32::max)
}

pub(crate) fn build(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let t = i.theme;
    for b in banners(i) {
        let r = b.rect;
        out.push(shape(r, 12.0, t.void.alpha(0.7), t.line, 1.0));
        let nx = r.x + 16.0;
        let tx = nx + b.name_w + 12.0;
        // Only the button fits in the narrowest windows.
        if b.name_w >= 1.0 {
            out.push(text(
                Vec2::new(nx, mid_y(r.y, H, 14.0)),
                b.name,
                14.0,
                600,
                t.text,
                // est_w runs short for semibold: the gap before the note takes the rest.
                Some(b.name_w + 8.0),
            ));
            out.push(text(
                Vec2::new(tx, mid_y(r.y, H, 13.0)),
                NOTE,
                13.0,
                400,
                t.muted,
                Some(b.note_w),
            ));
        }
        out.push(shape(b.button, 6.0, t.raised, t.line, 1.0));
        out.push(text(
            Vec2::new(b.button.x + BTN_PAD, mid_y(b.button.y, BTN_H, 13.0)),
            b.label,
            13.0,
            500,
            t.text,
            // Into the right padding: est_w runs a few px short for medium text.
            Some(b.button.w - BTN_PAD - 4.0),
        ));
    }
}

pub(crate) fn hit(i: &UiInput, p: Vec2) -> Option<Hit> {
    banners(i)
        .into_iter()
        .find(|b| b.button.contains(p))
        .map(|b| Hit::FrameAction(b.host))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::fixture::{Fx, find_text};

    fn auth_fx() -> Fx {
        let mut fx = Fx::new();
        fx.hosts[2].state = HostState::NeedsAuth;
        fx.hosts[3].state = HostState::NeedsAuth;
        fx
    }

    fn build_all(fx: &Fx) -> Vec<DrawCmd> {
        let mut out = Vec::new();
        build(&fx.input(), &mut out);
        out
    }

    #[test]
    fn banner_per_needs_auth_host_hits_connect() {
        let fx = auth_fx();
        let i = fx.input();
        let b = banners(&i);
        assert_eq!(b.len(), 2);
        assert!((b[1].rect.y - b[0].rect.y - 52.0).abs() < 0.01);
        assert_eq!(hit(&i, b[0].button.center()), Some(Hit::FrameAction(2)));
        assert_eq!(hit(&i, b[1].button.center()), Some(Hit::FrameAction(3)));
        assert_eq!(
            hit(&i, Vec2::new(b[0].rect.x + 5.0, b[0].rect.y + 5.0)),
            None
        );
        assert_eq!(
            build_all(&fx)
                .iter()
                .filter(|c| matches!(c, DrawCmd::Text(t) if t.text == "Connect"))
                .count(),
            2
        );
    }

    #[test]
    fn banner_says_check_now_with_a_login_tile() {
        let mut fx = auth_fx();
        fx.tiles.insert(
            tc_types::SessionKey {
                host: 2,
                id: LOGIN.into(),
            },
            Rect::new(0.0, 0.0, 100.0, 100.0),
        );
        let out = build_all(&fx);
        find_text(&out, "Check now");
        find_text(&out, "Connect");
    }

    #[test]
    fn banner_text_is_clipped() {
        let mut fx = auth_fx();
        fx.hosts[2].name = "h".repeat(80);
        let mut i = fx.input();
        i.viewport = Vec2::new(500.0, 600.0);
        let mut out = Vec::new();
        build(&i, &mut out);
        for c in &out {
            if let DrawCmd::Text(t) = c {
                let mw = t
                    .max_w
                    .unwrap_or_else(|| panic!("no max_w on {:?}", t.text));
                assert!(t.pos.x + mw <= 484.0 + 0.01, "{:?}", t.text);
            }
        }
    }

    #[test]
    fn a_narrow_window_keeps_the_banner_and_its_button_on_screen() {
        for (w, open) in [(470.0, 1.0), (400.0, 1.0), (300.0, 0.0), (240.0, 1.0)] {
            let mut fx = auth_fx();
            fx.overlays.dock_open = open;
            let mut i = fx.input();
            i.viewport = Vec2::new(w, 600.0);
            for b in banners(&i) {
                assert!(
                    b.rect.x >= 0.0 && b.rect.right() <= w - 16.0 + 0.01,
                    "{w}: {:?}",
                    b.rect
                );
                assert!(
                    b.button.x >= b.rect.x && b.button.right() <= b.rect.right(),
                    "{w}"
                );
            }
            let mut out = Vec::new();
            build(&i, &mut out);
            for c in &out {
                if let DrawCmd::Text(t) = c {
                    assert!(
                        t.pos.x + t.max_w.unwrap() <= w - 16.0 + 0.01,
                        "{w}: {:?}",
                        t.text
                    );
                }
            }
        }
    }

    #[test]
    fn toasts_sit_below_banners_they_would_cover() {
        let mut fx = auth_fx();
        // At 600 px the banners reach under the toast column.
        crate::toasts::on_status(
            &mut fx.overlays.toasts,
            &crate::overlay::fixture::k(1),
            "api",
            "Allow Bash?",
            tc_types::AgentStatus::Working,
            tc_types::AgentStatus::Asking,
            false,
            false,
        );
        fx.overlays.toasts[0].appear = 1.0;
        let mut i = fx.input();
        i.viewport = Vec2::new(600.0, 600.0);
        let low = banners(&i)
            .iter()
            .map(|b| b.rect.bottom())
            .fold(0.0, f32::max);
        let out = fx_draw(&i);
        let t = find_text(&out, "Allow Bash?");
        assert!(
            t.pos.y > low,
            "toast at {} under banners ending {low}",
            t.pos.y
        );
        let b = &banners(&i)[0];
        assert_eq!(
            crate::overlay::hit_overlays(&i, b.button.center()),
            Some(Hit::FrameAction(2))
        );
    }

    fn fx_draw(i: &UiInput) -> Vec<DrawCmd> {
        let mut out = Vec::new();
        crate::overlay::build_overlays(i, &mut out);
        out
    }

    #[test]
    fn unclamped_texts_get_room_beyond_their_estimate() {
        // Inter runs up to ~8% wider than est_w ("Check now" at 13 px: 69.7 vs 64.4).
        let mut fx = auth_fx();
        fx.overlays.dock_open = 1.0;
        let out = build_all(&fx);
        for (s, size) in [("web", 14.0), ("Connect", 13.0)] {
            let t = out
                .iter()
                .find_map(|c| match c {
                    DrawCmd::Text(t) if t.text == s => Some(t),
                    _ => None,
                })
                .unwrap();
            assert!(
                t.max_w.unwrap() >= est_w(s, size) * 1.08,
                "{s}: {:?}",
                t.max_w
            );
        }
    }
}
