//! A session's subagents (wireframe 14): the title bar chip, its popover, the card rows.

use tc_types::{DrawCmd, Rect, SessionInfo, Subagent, TextRun, Vec2};

use crate::chrome;
use crate::fmt::fmt_elapsed;
use crate::input::{Hit, UiInput};
use crate::world::{est_w, mid_y, px, session, shape};

/// Secs a finished subagent stays listed, with ✓.
pub const LINGER_SECS: u64 = 5;

/// (running by start, lingering: ended under `LINGER_SECS` ago).
pub(crate) fn visible(s: &SessionInfo, unix_now: u64) -> (Vec<&Subagent>, Vec<&Subagent>) {
    let mut run: Vec<&Subagent> = s.subs.iter().filter(|a| a.end.is_none()).collect();
    run.sort_by_key(|a| a.start);
    let ling = s
        .subs
        .iter()
        .filter(|a| {
            a.end
                .is_some_and(|e| unix_now.saturating_sub(e) < LINGER_SECS)
        })
        .collect();
    (run, ling)
}

/// The chip's text: `⑂ N` running, `✓` while only lingering ones remain, none without any.
pub(crate) fn chip(s: &SessionInfo, unix_now: u64) -> Option<String> {
    let (run, ling) = visible(s, unix_now);
    match (run.len(), ling.is_empty()) {
        (0, true) => None,
        (0, false) => Some("✓".into()),
        (n, _) => Some(format!("⑂ {n}")),
    }
}

/// The card's and popover's one-line mono text.
pub(crate) fn mono(pos: Vec2, s: &str, size: f32, weight: u16, color: tc_types::Rgba) -> DrawCmd {
    DrawCmd::Text(TextRun {
        pos,
        text: s.to_string(),
        size,
        weight,
        color,
        max_w: None,
        mono: true,
    })
}

/// The chip's popover, when `i.hover` is `Hit::Subs`; drawn after the tiles and focus light.
pub(crate) fn build_popover(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let Hit::Subs(k) = i.hover else { return };
    let (Some(s), Some(r)) = (session(i, k), i.tiles.get(k)) else {
        return;
    };
    let t = i.theme;
    let (run, ling) = visible(s, i.unix_now);
    let rows: Vec<_> = run
        .iter()
        .map(|a| (a.kind.clone(), fmt_elapsed(i.unix_now, a.start), t.text))
        .chain(ling.iter().map(|a| {
            let e = a.end.unwrap_or(a.start);
            (
                format!("✓ {}", a.kind),
                fmt_elapsed(e, a.start),
                t.done.alpha(0.6),
            )
        }))
        .collect();
    if rows.is_empty() {
        return;
    }
    let anchor = chrome::subs_anchor(i, k, *r);
    let (size, pad) = (12.0 * px(i), 8.0 * px(i));
    let row_h = 1.6 * size;
    let w = rows
        .iter()
        .map(|(l, v, _)| est_w(l, size) + est_w(v, size) + 16.0 * px(i))
        .fold(0.0, f32::max)
        + 2.0 * pad;
    let box_r = Rect::new(
        anchor.right() - w,
        anchor.bottom() + 4.0 * px(i),
        w,
        row_h * rows.len() as f32 + 2.0 * pad - (row_h - 1.2 * size),
    );
    out.push(shape(box_r, 6.0 * px(i), t.raised, t.edge, px(i)));
    for (n, (left, right, color)) in rows.iter().enumerate() {
        let y = mid_y(box_r.y + pad + n as f32 * row_h, row_h, size);
        out.push(mono(Vec2::new(box_r.x + pad, y), left, size, 400, *color));
        let x = box_r.right() - pad - est_w(right, size);
        out.push(mono(Vec2::new(x, y), right, size, 400, t.muted));
    }
}

#[cfg(test)]
mod tests {
    use tc_types::AgentStatus;

    use super::*;
    use crate::world::tests::{Fx, key, sess, texts};

    fn sub(kind: &str, start: u64, end: Option<u64>) -> Subagent {
        Subagent {
            id: format!("id-{kind}"),
            kind: kind.into(),
            start,
            end,
        }
    }

    #[test]
    fn visible_splits_running_and_lingering() {
        let mut s = sess(1, "api", AgentStatus::Working);
        s.subs = vec![
            sub("b", 20, None),
            sub("a", 10, None),
            sub("fresh", 1, Some(96)),
            sub("gone", 1, Some(95)),
        ];
        let (run, ling) = visible(&s, 100);
        let kinds = |v: &[&Subagent]| v.iter().map(|a| a.kind.clone()).collect::<Vec<_>>();
        assert_eq!(kinds(&run), ["a", "b"]);
        assert_eq!(kinds(&ling), ["fresh"]);
    }

    #[test]
    fn chip_text() {
        let mut s = sess(1, "api", AgentStatus::Working);
        assert_eq!(chip(&s, 400), None);
        s.subs = vec![sub("a", 1, Some(399))];
        assert_eq!(chip(&s, 400).as_deref(), Some("✓"));
        s.subs.push(sub("b", 1, None));
        assert_eq!(chip(&s, 400).as_deref(), Some("⑂ 1"));
    }

    #[test]
    fn popover_lists_rows_only_while_hovered() {
        let mut fx = Fx::new();
        fx.hosts[0].sessions[1].subs = vec![sub("Explore", 270, None), sub("Plan", 300, Some(398))];
        let mut out = Vec::new();
        build_popover(&fx.input(), &mut out);
        assert!(out.is_empty());
        fx.hover = Hit::Subs(key(2));
        build_popover(&fx.input(), &mut out);
        let t: Vec<&str> = texts(&out).map(|t| t.text.as_str()).collect();
        assert_eq!(t, ["Explore", "2m 10s", "✓ Plan", "1m 38s"]);
    }
}
