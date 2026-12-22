//! Toast queue rules and drawing (spec §2 alerts, §5.7; style of `notifications.png`).

use tc_types::{AgentStatus, DrawCmd, HostId, Rect, Rgba, SessionKey, Shape, ShapeKind, Vec2};

use crate::input::{Hit, Toast, UiInput};
use crate::overlay::{shape, text};

pub const TOAST_W: f32 = 360.0;
pub const MAX_TOASTS: usize = 4;

const MARGIN: f32 = 16.0;
const GAP: f32 = 8.0;

/// Makes a toast only on a live, unfocused transition into Asking; Done shows on the tile's
/// colour. Any other transition clears the session's toast.
#[allow(clippy::too_many_arguments)]
pub fn on_status(
    toasts: &mut Vec<Toast>,
    key: &SessionKey,
    name: &str,
    task: &str,
    old: AgentStatus,
    new: AgentStatus,
    focused: bool,
    first_snapshot: bool,
) {
    use AgentStatus::Asking;
    if first_snapshot || new == old {
        return;
    }
    // A session folded into "+N more" has no toast of its own: leaving Asking takes it out of N.
    if old == Asking && !toasts.iter().any(|t| &t.key == key) {
        unfold_one(toasts);
    }
    if focused {
        return;
    }
    toasts.retain(|t| &t.key != key);
    let (title, deadline) = match new {
        Asking => (format!("{name} needs you"), None),
        _ => return,
    };
    toasts.insert(
        0,
        Toast {
            key: key.clone(),
            kind: new,
            title,
            body: task.to_string(),
            deadline,
            appear: 0.0,
        },
    );
    trim(toasts);
}

const MORE: &str = "!more";

/// N in the `"+N more need you"` summary, 0 without one.
fn more_count(t: &Toast) -> usize {
    t.title
        .strip_prefix('+')
        .and_then(|s| s.split_once(' '))
        .and_then(|(n, _)| n.parse().ok())
        .unwrap_or(0)
}

fn unfold_one(toasts: &mut Vec<Toast>) {
    if let Some(i) = toasts.iter().position(|t| t.key.id == MORE) {
        match more_count(&toasts[i]) {
            0 | 1 => {
                toasts.remove(i);
            }
            n => toasts[i].title = format!("+{} more need you", n - 1),
        }
    }
}

/// `"x failed (×3)"` → `("x failed", 3)`; a title without a count is `(title, 1)`.
fn split_count(title: &str) -> (&str, u32) {
    title
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once(" (×"))
        .and_then(|(base, n)| Some((base, n.parse().ok()?)))
        .unwrap_or((title, 1))
}

/// A sticky error toast (`kind: None`); a repeat on the same host counts up instead of stacking.
pub fn push_error(
    toasts: &mut Vec<Toast>,
    host: HostId,
    title: String,
    n: &mut usize,
    appear: f32,
) {
    let base = split_count(&title).0;
    let same = toasts.iter().position(|t| {
        t.kind == AgentStatus::None && t.key.host == host && split_count(&t.title).0 == base
    });
    let t = match same {
        Some(i) => {
            let mut t = toasts.remove(i);
            t.title = format!("{base} (×{})", split_count(&t.title).1 + 1);
            t
        }
        None => {
            *n += 1;
            Toast {
                key: SessionKey {
                    host,
                    id: format!("!err{n}"),
                },
                kind: AgentStatus::None,
                title,
                body: String::new(),
                deadline: None,
                appear,
            }
        }
    };
    toasts.insert(0, t);
    trim(toasts);
}

/// Drops timed toasts first, then errors; "needs you" toasts are never lost, only folded into
/// one `"+N more need you"` summary at the bottom.
fn trim(toasts: &mut Vec<Toast>) {
    let old = toasts
        .iter()
        .position(|t| t.key.id == MORE)
        .map(|i| toasts.remove(i));
    // N counts sessions folded away; `on_status` takes one out when a folded session stops asking.
    let mut more = old.as_ref().map_or(0, more_count);
    loop {
        let cap = if more > 0 { MAX_TOASTS - 1 } else { MAX_TOASTS };
        if toasts.len() <= cap {
            break;
        }
        // Newest is on top, so the oldest is the last match.
        if let Some(i) = toasts.iter().rposition(|t| t.deadline.is_some()) {
            toasts.remove(i);
        } else if let Some(i) = toasts.iter().rposition(|t| t.kind == AgentStatus::None) {
            toasts.remove(i);
        } else {
            more += toasts.len() - (MAX_TOASTS - 1);
            toasts.truncate(MAX_TOASTS - 1);
        }
    }
    if more > 0 {
        let host = old.as_ref().or(toasts.last()).map_or(0, |t| t.key.host);
        toasts.push(Toast {
            key: SessionKey {
                host,
                id: MORE.into(),
            },
            kind: AgentStatus::Asking,
            title: format!("+{more} more need you"),
            body: String::new(),
            deadline: None,
            appear: old.map_or(0.0, |t| t.appear),
        });
    }
}

pub fn on_focus(toasts: &mut Vec<Toast>, key: &SessionKey) {
    toasts.retain(|t| &t.key != key);
}

/// The hovered toast's deadline moves forward by `dt`, which pauses it.
pub fn expire(toasts: &mut Vec<Toast>, now: f64, hovered: Option<usize>, dt: f64) {
    if let Some(Some(d)) = hovered
        .and_then(|h| toasts.get_mut(h))
        .map(|t| &mut t.deadline)
    {
        *d += dt;
    }
    toasts.retain(|t| t.deadline.is_none_or(|d| d > now));
}

fn height(t: &Toast) -> f32 {
    if t.body.is_empty() { 48.0 } else { 68.0 }
}

fn rects(i: &UiInput) -> Vec<Rect> {
    // Below any login banner that reaches into the toast column, so its button stays usable.
    let left = i.viewport.x - MARGIN - TOAST_W;
    let mut y = crate::login::bottom_right_of(i, left).map_or(MARGIN, |b| b + GAP);
    i.overlays
        .toasts
        .iter()
        .map(|t| {
            let x = i.viewport.x - MARGIN - TOAST_W + (1.0 - t.appear) * 40.0;
            let r = Rect::new(x, y, TOAST_W, height(t));
            y += r.h + GAP;
            r
        })
        .collect()
}

fn close_rect(r: &Rect) -> Rect {
    Rect::new(r.right() - 36.0, r.y + 10.0, 24.0, 24.0)
}

pub(crate) fn build(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let th = i.theme;
    for (t, r) in i.overlays.toasts.iter().zip(rects(i)) {
        let a = t.appear.clamp(0.0, 1.0);
        let color = match t.kind {
            AgentStatus::None => th.error,
            k => th.status(k),
        }
        .alpha(a);
        out.push(shape(r, 12.0, th.surface.alpha(a), th.line.alpha(a), 1.0));
        // Outlined 16 px icon circle with its glyph.
        let icon = Rect::new(r.x + 16.0, r.y + 14.0, 16.0, 16.0);
        out.push(shape(icon, 8.0, Rgba::default(), color, 1.5));
        match t.kind {
            AgentStatus::Done => out.push(DrawCmd::Shape(Shape {
                rect: icon.inflate(-2.0),
                radius: 0.0,
                fill: Rgba::default(),
                border: color,
                border_w: 0.0,
                light: None,
                kind: ShapeKind::Check {
                    progress: 1.0,
                    boxed: false,
                },
            })),
            k => {
                let g = if k == AgentStatus::Exited { "i" } else { "!" };
                let c = icon.center();
                out.push(text(
                    Vec2::new(c.x - 1.5, c.y - 11.0 * 0.6),
                    g,
                    11.0,
                    600,
                    color,
                    None,
                ));
            }
        }
        let max_w = Some(TOAST_W - 44.0 - 44.0);
        let tx = r.x + 44.0;
        out.push(text(
            Vec2::new(tx, r.y + 13.0),
            &t.title,
            14.0,
            600,
            th.text.alpha(a),
            max_w,
        ));
        if !t.body.is_empty() {
            // shortcut: one-line body; wrap to 2 lines later.
            out.push(text(
                Vec2::new(tx, r.y + 37.0),
                &t.body,
                13.0,
                400,
                th.muted.alpha(a),
                max_w,
            ));
        }
        let x = close_rect(&r);
        out.push(text(
            Vec2::new(x.x + 7.0, x.y + 2.0),
            "×",
            16.0,
            400,
            th.muted.alpha(a),
            None,
        ));
    }
}

pub(crate) fn hit(i: &UiInput, p: Vec2) -> Option<Hit> {
    let (n, r) = rects(i)
        .into_iter()
        .enumerate()
        .find(|(_, r)| r.contains(p))?;
    Some(if close_rect(&r).contains(p) {
        Hit::ToastClose(n)
    } else {
        Hit::Toast(n)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::fixture::{Fx, find_text, k, on};
    use crate::overlay::hit_overlays;
    use AgentStatus::*;

    #[test]
    fn no_toasts_on_first_snapshot() {
        let mut t = vec![];
        on_status(&mut t, &k(1), "api", "", None, Asking, false, true);
        assert!(t.is_empty());
    }

    #[test]
    fn working_running_flaps_make_no_toast() {
        let mut t = vec![];
        for i in 0..20 {
            let (a, b) = if i % 2 == 0 {
                (Working, Running)
            } else {
                (Running, Working)
            };
            on_status(&mut t, &k(1), "api", "", a, b, false, false);
        }
        assert!(t.is_empty());
    }

    #[test]
    fn focused_tile_gets_no_toast() {
        let mut t = vec![];
        on_status(&mut t, &k(1), "api", "", Working, Asking, true, false);
        assert!(t.is_empty());
    }

    /// A toast that expires, like a bell's.
    fn timed(key: SessionKey, now: f64) -> Toast {
        Toast {
            key,
            kind: Done,
            title: "bell".into(),
            body: String::new(),
            deadline: Some(now + 6.0),
            appear: 0.0,
        }
    }

    #[test]
    fn asking_sticky_timed_expires_hover_pauses() {
        let mut t = vec![];
        on_status(
            &mut t,
            &k(1),
            "api",
            "Allow Bash?",
            Working,
            Asking,
            false,
            false,
        );
        t.insert(0, timed(k(2), 0.));
        expire(&mut t, 5.0, Some(0), 5.0); // toast 0 is web (newest on top) and hovered → paused
        expire(&mut t, 7.0, Option::None, 2.0);
        assert_eq!(t.len(), 2);
        expire(&mut t, 12.0, Option::None, 5.0);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].title, "api needs you");
        assert_eq!(t[0].body, "Allow Bash?");
    }

    #[test]
    fn new_toast_replaces_same_session_and_focus_clears() {
        let mut t = vec![];
        on_status(&mut t, &k(1), "api", "", Working, Asking, false, false);
        on_status(&mut t, &k(1), "api", "", Asking, Running, false, false);
        on_status(&mut t, &k(1), "api", "", Running, Asking, false, false);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].title, "api needs you");
        on_focus(&mut t, &k(1));
        assert!(t.is_empty());
    }

    #[test]
    fn done_makes_no_toast() {
        let mut t = vec![];
        on_status(&mut t, &k(1), "api", "", Working, Done, false, false);
        assert!(t.is_empty());
    }

    #[test]
    fn leaving_asking_clears_its_toast() {
        let mut t = vec![];
        on_status(&mut t, &k(1), "api", "", Working, Asking, false, false);
        on_status(&mut t, &k(1), "api", "", Asking, Done, false, false);
        assert!(t.is_empty());
    }

    #[test]
    fn asking_toasts_are_never_evicted_by_errors() {
        let mut t = vec![];
        for n in 1..=3 {
            on_status(&mut t, &k(n), "s", "", Working, Asking, false, false);
        }
        let mut e = 0;
        for n in 0..4 {
            push_error(&mut t, 1, format!("host {n} failed"), &mut e, 0.0);
        }
        assert_eq!(t.len(), MAX_TOASTS);
        for n in 1..=3 {
            assert!(t.iter().any(|x| x.key == k(n)), "asking {n} kept");
        }
        assert_eq!(t[0].title, "host 3 failed");
    }

    #[test]
    fn repeated_error_is_counted_not_stacked() {
        let mut t = vec![];
        let mut e = 0;
        push_error(&mut t, 1, "x failed".into(), &mut e, 0.0);
        push_error(&mut t, 1, "y failed".into(), &mut e, 0.0);
        push_error(&mut t, 1, "x failed".into(), &mut e, 0.0);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].title, "x failed (×2)");
        assert_eq!(t[0].key.id, "!err1");
        push_error(&mut t, 1, "x failed".into(), &mut e, 0.0);
        assert_eq!(t[0].title, "x failed (×3)");
        push_error(&mut t, 2, "x failed".into(), &mut e, 0.0);
        assert_eq!(t[0].title, "x failed", "other host is its own toast");
        assert_eq!(t[0].key.id, "!err3");
    }

    #[test]
    fn overflow_shows_more_need_you() {
        let mut t = vec![];
        for n in 1..=6 {
            on_status(&mut t, &k(n), "s", "", Working, Asking, false, false);
        }
        assert_eq!(t.len(), MAX_TOASTS);
        for n in 4..=6 {
            assert!(t.iter().any(|x| x.key == k(n)), "newest asking {n} shown");
        }
        let more = t.iter().find(|x| x.key.id == "!more").expect("summary");
        assert_eq!(more.kind, Asking);
        assert_eq!(more.title, "+3 more need you");
        assert_eq!(more.body, "");
        assert_eq!(more.deadline, Option::None);
    }

    #[test]
    fn folded_sessions_that_stop_asking_leave_the_count() {
        let mut t = vec![];
        for n in 1..=6 {
            on_status(&mut t, &k(n), "s", "", Working, Asking, false, false);
        }
        let more = |t: &Vec<Toast>| {
            t.iter()
                .find(|x| x.key.id == "!more")
                .map(|x| x.title.clone())
        };
        assert_eq!(more(&t).as_deref(), Some("+3 more need you"));
        // Folded 1 is answered (even while focused): it no longer needs you.
        on_status(&mut t, &k(1), "s", "", Asking, Working, true, false);
        assert_eq!(more(&t).as_deref(), Some("+2 more need you"));
        // Folded 2 goes Running then Asking again: counted once, never twice.
        on_status(&mut t, &k(2), "s", "", Asking, Running, false, false);
        on_status(&mut t, &k(2), "s", "", Running, Asking, false, false);
        let shown = t
            .iter()
            .filter(|x| x.kind == Asking && x.key.id != "!more")
            .count();
        let n: usize = more(&t).unwrap()[1..2].parse().unwrap();
        assert_eq!(shown + n, 5, "sessions 2..=6 are asking: {t:?}");
        // Folded ones stop asking: the summary goes away at zero.
        for n in [3, 4, 5, 6] {
            on_status(&mut t, &k(n), "s", "", Asking, Done, false, false);
        }
        assert_eq!(more(&t), Option::None, "only session 2 still asks: {t:?}");
        assert!(t.iter().any(|x| x.key == k(2)));
    }

    #[test]
    fn max_toasts_drops_oldest_non_sticky() {
        let mut t = vec![];
        on_status(&mut t, &k(1), "api", "", Working, Asking, false, false);
        for n in 2..=5 {
            t.insert(0, timed(k(n), n as f64));
            trim(&mut t);
        }
        assert_eq!(t.len(), MAX_TOASTS);
        assert!(t.iter().any(|x| x.key == k(1) && x.deadline.is_none()));
        assert!(!t.iter().any(|x| x.key == k(2)), "oldest timed dropped");
        assert_eq!(t[0].key, k(5));
    }

    #[test]
    fn toast_hit_and_close() {
        let mut fx = Fx::new();
        on_status(
            &mut fx.overlays.toasts,
            &k(1),
            "api",
            "Allow Bash?",
            Working,
            Asking,
            false,
            false,
        );
        fx.overlays.toasts[0].appear = 1.0;
        let cmds = fx.draw();
        let body = find_text(&cmds, "Allow Bash?");
        assert_eq!(hit_overlays(&fx.input(), on(body)), Some(Hit::Toast(0)));
        let x = find_text(&cmds, "×");
        assert_eq!(hit_overlays(&fx.input(), on(x)), Some(Hit::ToastClose(0)));
        find_text(&cmds, "api needs you");
        find_text(&cmds, "!");
    }
}
