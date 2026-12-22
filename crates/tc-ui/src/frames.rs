//! Host frames: outline, divider, header label, state notes and their button, status counts.

use tc_layout::{FRAME_GAP, FRAME_HEADER, TITLE_H, USAGE_ROW_H};
use tc_types::{
    AgentStatus, DrawCmd, HookState, HostId, HostState, HostView, Rect, Rgba, UsageWindow, Vec2,
};

use crate::fmt::{fmt_eta, fmt_since, session_count};
use crate::input::{Hit, UiInput};
use crate::world::{est_w, host, mid_y, px, shape, text};

const SIZE: f32 = 14.0;
const COUNT_SIZE: f32 = 12.0;
const BTN_SIZE: f32 = 13.0;
/// The smallest header text on screen, in px.
const MIN_SCREEN: f32 = 11.0;
/// Padding around the name's line box once the header band grows.
const BAND_PAD: f32 = 4.0;
/// Largest name size: its band, above fully grown title bars (TITLE_H / 2), reaches no
/// closer than 8 px to the frame row above.
const MAX_SIZE: f32 =
    (FRAME_HEADER - TITLE_H / 2.0 + FRAME_GAP - 8.0 - BAND_PAD - DIVIDER_GAP_MAX) / 1.2;
/// A usage row older than this many seconds is stale.
const STALE_SECS: u64 = 60;
/// The login tile's session id (tc-app `core::model::LOGIN`).
const LOGIN: &str = "login";

/// The frame header's height: the name line plus one row per usage account.
pub fn frame_header(hv: &HostView) -> f32 {
    FRAME_HEADER + USAGE_ROW_H * hv.usage.len() as f32
}

/// `unix` as local HH:MM, `offset` seconds east of UTC.
fn fmt_clock(unix: u64, offset: i32) -> String {
    let m = (unix as i64 + offset as i64).rem_euclid(86_400) / 60;
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// Text of `base` px that grows with zoom-out so it stays MIN_SCREEN px on screen, up to
/// MAX_SIZE.
fn grow(i: &UiInput, base: f32) -> f32 {
    (MIN_SCREEN / i.camera.zoom).max(base).min(MAX_SIZE)
}

/// Screen px between the header's divider and the first row of tiles, at most DIVIDER_GAP_MAX
/// world units (far zoomed out, more would push the header into the frame row above).
const DIVIDER_GAP: f32 = 6.0;
const DIVIDER_GAP_MAX: f32 = 8.0;

/// The header band: from the frame top down to the first tile row's title bars, which grow
/// up out of the tiles when zoomed out; it grows up, above the frame, when the zoomed-out
/// text needs more room. `hdr` is the frame's `frame_header`.
fn band(i: &UiInput, r: Rect, hdr: f32) -> Rect {
    // DIVIDER_GAP screen px above the title bars, so the divider never runs under them.
    let bottom = r.y + hdr
        - TITLE_H * (crate::chrome::chrome_scale(i.camera.zoom) - 1.0)
        - (DIVIDER_GAP * px(i)).min(DIVIDER_GAP_MAX);
    let h = (grow(i, SIZE) * 1.2 + BAND_PAD).max(bottom - r.y);
    Rect::new(r.x, bottom - h, r.w, h)
}

/// Frame `h`'s header at `r`, top down to its first tile row: an obstacle for message links.
/// Zoom-independent (unlike `band`) so link routes stay memoised across zoom frames.
pub(crate) fn header_band(i: &UiInput, h: HostId, r: Rect) -> Rect {
    Rect::new(r.x, r.y, r.w, host(i, h).map_or(FRAME_HEADER, frame_header))
}

/// The header's draw commands and its button rect, shared by drawing and hit testing.
fn header(i: &UiInput, hv: &HostView, r: Rect) -> (Vec<DrawCmd>, Option<Rect>) {
    let t = i.theme;
    let mut v = Vec::new();
    let (size, btn_size) = (grow(i, SIZE), grow(i, BTN_SIZE));
    let k = size / SIZE;
    let extra = USAGE_ROW_H * hv.usage.len() as f32;
    let full = band(i, r, frame_header(hv));
    // The name line sits in the band above the usage rows.
    let bd = Rect::new(full.x, full.y, full.w, full.h - extra);
    let y = mid_y(bd.y, bd.h, size);
    let mut x = r.x + 24.0;
    let login = i.tiles.keys().any(|s| s.host == hv.id && s.id == LOGIN);
    let connect = if login { "Check now" } else { "Connect" };
    let (note, button, detail) = match &hv.state {
        HostState::Offline { error } => {
            let since = i.host_since.get(&hv.id);
            let note = since.map_or("— offline".to_string(), |u| {
                format!("— offline since {}", fmt_clock(*u, i.utc_offset))
            });
            (
                Some((note, t.error)),
                Some("Retry"),
                Some(format!("· {error}")),
            )
        }
        HostState::TooOld { found } => (
            Some((
                format!("tmux 3.2 or newer is needed on {} (found {found})", hv.name),
                t.error,
            )),
            Some("Retry"),
            None,
        ),
        HostState::NeedsAuth => (
            Some(("— needs you to log in".into(), t.muted)),
            Some(connect),
            None,
        ),
        HostState::HostKeyChanged => (
            Some((
                "— host key changed: check ~/.ssh/known_hosts".into(),
                t.error,
            )),
            Some(connect),
            None,
        ),
        // §5.3: the status hook is offered where it's missing or older than this app's.
        HostState::Online => {
            let label = match i.hooks.get(&hv.id) {
                Some(HookState::Missing) => Some("Install status hook"),
                Some(HookState::Outdated) => Some("Update status hook"),
                Some(HookState::Current) | None => None,
            };
            (None, label, None)
        }
        _ => (None, None, None),
    };
    let mut lead = vec![(hv.name.clone(), 600, t.text)];
    let has_note = note.is_some();
    lead.extend(note.map(|(s, c)| (s, 600, c)));
    let btn_w = button.map_or(0.0, |l| est_w(l, btn_size) + 16.0 * k + 12.0 * k);
    for (s, weight, color) in lead {
        // The name and note leave room for the button inside the frame.
        let room = (r.right() - 24.0 - btn_w - x).max(0.0);
        v.push(text(Vec2::new(x, y), &s, size, weight, color, Some(room)));
        x += est_w(&s, size).min(room) + 12.0 * k;
    }
    let mut rect = None;
    if let Some(label) = button {
        let h = (22.0 * k).min(bd.h - 2.0);
        let b = Rect::new(
            x,
            bd.y + (bd.h - h) / 2.0,
            est_w(label, btn_size) + 16.0 * k,
            h,
        );
        v.push(shape(b, 6.0 * k, t.surface, t.line, px(i)));
        let ty = mid_y(b.y, b.h, btn_size);
        v.push(text(
            Vec2::new(b.x + 8.0 * k, ty),
            label,
            btn_size,
            400,
            t.text,
            None,
        ));
        x = b.right() + 12.0 * k;
        rect = Some(b);
    }
    // §5.7: the ssh error in muted text after the offline note.
    if let Some(e) = detail.filter(|_| r.right() - 24.0 > x) {
        v.push(text(
            Vec2::new(x, y),
            &e,
            size,
            400,
            t.muted,
            Some(r.right() - 24.0 - x),
        ));
    }
    if !has_note {
        v.extend(counts(i, hv, r, bd, x));
    }
    v.extend(usage_rows(i, hv, r, bd.bottom()));
    (v, rect)
}

/// Mono text, for the usage rows.
fn mono(pos: Vec2, s: &str, size: f32, color: Rgba, max_w: Option<f32>) -> DrawCmd {
    let mut c = text(pos, s, size, 400, color, max_w);
    if let DrawCmd::Text(t) = &mut c {
        t.mono = true;
    }
    c
}

const ROW_SIZE: f32 = 12.0;
const NAME_W: f32 = 64.0;
const BAR_W: f32 = 64.0;
const BAR_H: f32 = 7.0;

fn bar_colour(t: &tc_types::Theme, pct: f32) -> Rgba {
    if pct < 50.0 {
        t.done
    } else if pct < 80.0 {
        t.asking
    } else {
        t.error
    }
}

/// One account's row per `hv.usage`, from `top` down.
// shortcut: rows are fixed world size and unreadable far zoomed out; grow them with grow() if that's wanted.
fn usage_rows(i: &UiInput, hv: &HostView, r: Rect, top: f32) -> Vec<DrawCmd> {
    let t = i.theme;
    let mut v = Vec::new();
    for (n, a) in hv.usage.iter().enumerate() {
        let y0 = top + USAGE_ROW_H * n as f32;
        let stale = i.unix_now.saturating_sub(a.seen) > STALE_SECS;
        let dim = |c: Rgba| if stale { c.alpha(0.45) } else { c };
        let ty = mid_y(y0, USAGE_ROW_H, ROW_SIZE);
        let mut x = r.x + 24.0;
        let put = |v: &mut Vec<DrawCmd>, x: &mut f32, s: &str, c: Rgba| {
            v.push(mono(Vec2::new(*x, ty), s, ROW_SIZE, dim(c), None));
            *x += est_w(s, ROW_SIZE) + 8.0;
        };
        v.push(mono(
            Vec2::new(x, ty),
            &a.name,
            ROW_SIZE,
            dim(t.text),
            Some(NAME_W),
        ));
        x += NAME_W + 8.0;
        for (k, (label, w)) in [("5H", &a.five), ("Weekly", &a.week)]
            .into_iter()
            .enumerate()
        {
            let Some(&UsageWindow { pct, resets }) = w.as_ref() else {
                continue;
            };
            if k == 1 && a.five.is_some() {
                put(&mut v, &mut x, "|", t.edge);
            }
            // A passed reset reads 0%: the old figure is for a window that's over.
            let live = resets > i.unix_now;
            let pct = if live { pct.clamp(0.0, 100.0) } else { 0.0 };
            put(&mut v, &mut x, label, t.muted);
            let by = y0 + (USAGE_ROW_H - BAR_H) / 2.0;
            v.push(shape(
                Rect::new(x, by, BAR_W, BAR_H),
                BAR_H / 2.0,
                dim(t.line),
                dim(t.line),
                0.0,
            ));
            if pct > 0.0 {
                let c = dim(bar_colour(t, pct));
                v.push(shape(
                    Rect::new(x, by, BAR_W * pct / 100.0, BAR_H),
                    BAR_H / 2.0,
                    c,
                    c,
                    0.0,
                ));
            }
            x += BAR_W + 8.0;
            put(&mut v, &mut x, &format!("{}%", pct.round()), t.text);
            let eta = fmt_eta(i.unix_now, resets, i.utc_offset);
            put(&mut v, &mut x, &format!("({eta})"), t.muted);
            x += 8.0;
        }
        if stale {
            let ago = format!("· {} ago", fmt_since(i.unix_now, Some(a.seen)));
            v.push(mono(Vec2::new(x, ty), &ago, ROW_SIZE, t.faint, None));
        }
    }
    v
}

/// Right-aligned per-status counts in urgency order, or the session count when none apply.
fn counts(i: &UiInput, hv: &HostView, r: Rect, bd: Rect, left_end: f32) -> Vec<DrawCmd> {
    let t = i.theme;
    let size = grow(i, COUNT_SIZE);
    let k = size / COUNT_SIZE;
    let y = mid_y(bd.y, bd.h, size);
    let parts: Vec<(String, u16, Rgba)> = [
        (AgentStatus::Asking, "asking"),
        (AgentStatus::Exited, "exited"),
        (AgentStatus::Running, "running"),
        (AgentStatus::Working, "working"),
    ]
    .into_iter()
    .filter_map(|(st, word)| {
        let n = hv.sessions.iter().filter(|s| s.status == st).count();
        let (w, c) = if st.needs_you() {
            (600, t.status(st))
        } else {
            (500, t.muted)
        };
        (n > 0).then(|| (format!("{n} {word}"), w, c))
    })
    .collect();
    let gap = 10.0 * k;
    let width = |p: &[(String, u16, Rgba)]| {
        p.iter().map(|p| est_w(&p.0, size)).sum::<f32>() + gap * p.len().saturating_sub(1) as f32
    };
    let right = r.right() - 13.0;
    let quiet = vec![(session_count(hv.sessions.len()), 400, t.muted)];
    // Too narrow for the counts: the plain session count, then nothing.
    let parts = [parts, quiet]
        .into_iter()
        .find(|p| !p.is_empty() && right - width(p) >= left_end + gap);
    let Some(parts) = parts else {
        return Vec::new();
    };
    let mut x = right - width(&parts);
    parts
        .into_iter()
        .map(|(s, weight, color)| {
            let c = text(Vec2::new(x, y), &s, size, weight, color, None);
            x += est_w(&s, size) + gap;
            c
        })
        .collect()
}

pub(crate) fn build(i: &UiInput, h: HostId, r: Rect, out: &mut Vec<DrawCmd>) {
    let t = i.theme;
    // The outline takes in a header band grown above the frame.
    let hv = host(i, h);
    let hdr = hv.map_or(FRAME_HEADER, frame_header);
    let top = band(i, r, hdr).y;
    let outline = Rect::new(r.x, top, r.w, r.bottom() - top);
    out.push(shape(outline, 12.0, t.void.alpha(0.72), t.edge, px(i)));
    let b = band(i, r, hdr).bottom();
    let div = Rect::new(r.x, b - px(i), r.w, px(i));
    out.push(shape(div, 0.0, t.line, t.line, 0.0));
    if let Some(hv) = hv {
        out.extend(header(i, hv, r).0);
    }
}

/// FrameAction over the header button, FrameHeader over the rest of the header.
pub(crate) fn hit(i: &UiInput, h: HostId, r: Rect, wp: Vec2) -> Option<Hit> {
    let hv = host(i, h)?;
    if header(i, hv, r).1.is_some_and(|b| b.contains(wp)) {
        return Some(Hit::FrameAction(h));
    }
    band(i, r, frame_header(hv))
        .contains(wp)
        .then_some(Hit::FrameHeader(h))
}

#[cfg(test)]
mod tests {
    use tc_types::{AccountUsage, Camera, SessionKey, TextRun};

    use super::*;
    use crate::world::tests::{Fx, texts};

    const DEV: HostId = 0;
    const WEB: HostId = 1;

    fn frame(fx: &Fx, h: HostId) -> Rect {
        fx.frames.iter().find(|(id, _)| *id == h).unwrap().1
    }

    fn draw(fx: &Fx, h: HostId) -> Vec<DrawCmd> {
        let mut out = Vec::new();
        build(&fx.input(), h, frame(fx, h), &mut out);
        out
    }

    fn run<'a>(out: &'a [DrawCmd], s: &str) -> Option<&'a TextRun> {
        texts(out).find(|t| t.text == s)
    }

    /// The header button's rect and the hit at its center.
    fn button(fx: &Fx, h: HostId) -> (Rect, Option<Hit>) {
        let i = fx.input();
        let r = frame(fx, h);
        let b = header(&i, host(&i, h).unwrap(), r).1.unwrap();
        (b, hit(&i, h, r, b.center()))
    }

    fn shapes(out: &[DrawCmd]) -> impl Iterator<Item = &tc_types::Shape> {
        out.iter().filter_map(|c| match c {
            DrawCmd::Shape(s) => Some(s),
            _ => None,
        })
    }

    fn acct(five: Option<(f32, u64)>, week: Option<(f32, u64)>, seen: u64) -> AccountUsage {
        let w = |(pct, resets)| UsageWindow { pct, resets };
        AccountUsage {
            name: "claude".into(),
            five: five.map(w),
            week: week.map(w),
            seen,
        }
    }

    /// Texts of the usage row, with `unix_now` = 400.
    fn usage_draw(a: AccountUsage) -> (Fx, Vec<DrawCmd>) {
        let mut fx = Fx::new();
        fx.hosts[0].usage = vec![a];
        let out = draw(&fx, DEV);
        (fx, out)
    }

    #[test]
    fn usage_row_text() {
        let (_, out) = usage_draw(acct(
            Some((42.5, 400 + 8040)),
            Some((67.0, 400 + 9000)),
            400,
        ));
        for s in ["claude", "5H", "43%", "(2h14m)", "Weekly", "67%"] {
            assert!(run(&out, s).is_some(), "{s}");
        }
        assert_eq!(frame_header(&Fx::new().hosts[0]), FRAME_HEADER);
    }

    #[test]
    fn stale_row_dims_with_age() {
        // The fixture's clock is 400: draw at 2800 so the entry seen at 400 is 40m old.
        let mut fx = Fx::new();
        fx.hosts[0].usage = vec![acct(Some((10.0, 5000)), None, 400)];
        let mut i = fx.input();
        i.unix_now = 2800;
        let mut out = Vec::new();
        build(&i, DEV, frame(&fx, DEV), &mut out);
        assert!(run(&out, "· 40m ago").is_some());
        assert!((run(&out, "5H").unwrap().color.0[3] - 0.45 * fx.theme.muted.0[3]).abs() < 1e-4);
        let (_, fresh) = usage_draw(acct(Some((10.0, 5000)), None, 400));
        assert!(texts(&fresh).all(|t| !t.text.contains("ago")));
    }

    #[test]
    fn passed_reset_shows_zero() {
        let (_, out) = usage_draw(acct(Some((90.0, 300)), None, 400));
        assert!(run(&out, "0%").is_some() && run(&out, "(reset)").is_some());
        assert!(run(&out, "90%").is_none());
    }

    #[test]
    fn missing_week_shows_five_only() {
        let (_, out) = usage_draw(acct(Some((10.0, 5000)), None, 400));
        assert!(run(&out, "5H").is_some());
        assert!(run(&out, "Weekly").is_none() && run(&out, "|").is_none());
    }

    #[test]
    fn bar_colour_by_pct() {
        let t = Fx::new().theme;
        assert_eq!(bar_colour(&t, 42.0), t.done);
        assert_eq!(bar_colour(&t, 67.0), t.asking);
        assert_eq!(bar_colour(&t, 88.0), t.error);
        let (fx, out) = usage_draw(acct(Some((88.0, 5000)), None, 400));
        assert!(shapes(&out).any(|s| s.fill == fx.theme.error));
    }

    #[test]
    fn header_counts_what_needs_you() {
        let mut fx = Fx::new();
        fx.hosts[0]
            .sessions
            .push(crate::world::tests::sess(4, "x", AgentStatus::None));
        let out = draw(&fx, DEV);
        let t = fx.theme;
        let a = run(&out, "1 asking").unwrap();
        assert_eq!((a.color, a.weight), (t.asking, 600));
        let w = run(&out, "1 working").unwrap();
        assert_eq!((w.color, w.weight), (t.muted, 500));
        assert!(a.pos.x < w.pos.x);
        assert!(!texts(&out).any(|t| t.text.contains("done")));
    }

    #[test]
    fn quiet_host_shows_session_count() {
        let mut fx = Fx::new();
        for s in &mut fx.hosts[0].sessions {
            s.status = AgentStatus::Done;
        }
        let out = draw(&fx, DEV);
        let c = run(&out, "3 sessions").unwrap();
        let r = frame(&fx, DEV);
        assert!((c.pos.x + est_w("3 sessions", c.size) - (r.right() - 13.0)).abs() < 1e-3);
    }

    #[test]
    fn outline_and_divider() {
        let fx = Fx::new();
        let out = draw(&fx, DEV);
        let r = frame(&fx, DEV);
        let all: Vec<_> = shapes(&out).collect();
        assert_eq!(all[0].border, fx.theme.edge);
        assert!(
            all.iter()
                .any(|s| s.fill == fx.theme.line && s.rect.w == r.w)
        );
    }

    #[test]
    fn divider_sits_above_the_tiles() {
        for rows in [0, 2] {
            for zoom in [3.0, 1.0, 0.3, 0.08] {
                let mut fx = Fx::new();
                fx.hosts[0].usage = (0..rows)
                    .map(|n| AccountUsage {
                        name: format!("a{n}"),
                        five: None,
                        week: None,
                        seen: 400,
                    })
                    .collect();
                fx.camera = Camera { zoom, ..fx.camera };
                let out = draw(&fx, DEV);
                let r = frame(&fx, DEV);
                let div = shapes(&out)
                    .find(|s| s.fill == fx.theme.line && s.rect.w == r.w)
                    .unwrap()
                    .rect;
                let tiles_top = r.y + frame_header(&fx.hosts[0])
                    - tc_layout::TITLE_H * (crate::chrome::chrome_scale(zoom) - 1.0);
                // A gap: the line never runs under the first row's title bars; a visible one
                // wherever the header is readable.
                let gap = (tiles_top - div.bottom()) * zoom;
                let want = (4.0f32).min(DIVIDER_GAP_MAX * zoom) - 1e-3;
                assert!(gap >= want, "rows {rows} zoom {zoom}: gap {gap} screen px");
                // The header text stays above the line (usage rows keep a fixed world size and
                // are unreadable far out: a shortcut the plan names).
                if zoom < 0.3 {
                    continue;
                }
                for t in texts(&out).filter(|t| t.pos.y < tiles_top) {
                    assert!(
                        t.pos.y + t.size <= div.y + 1e-3,
                        "rows {rows} zoom {zoom}: {t:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn counts_never_overlap_the_header_left() {
        let mut fx = Fx::new();
        fx.hosts[0].name = "n".repeat(40);
        fx.hosts[0].sessions = (1..=6)
            .map(|n| {
                let st = if n % 2 == 0 {
                    AgentStatus::Asking
                } else {
                    AgentStatus::Working
                };
                crate::world::tests::sess(n, "s", st)
            })
            .collect();
        fx.hooks.insert(DEV, HookState::Missing);
        let i = fx.input();
        let r = Rect::new(0.0, 0.0, 400.0, 300.0);
        let (out, btn) = header(&i, host(&i, DEV).unwrap(), r);
        let name = run(&out, &"n".repeat(40)).unwrap();
        let left = btn
            .unwrap()
            .right()
            .max(name.pos.x + est_w(&name.text, name.size));
        for t in texts(&out).filter(|t| t.text != name.text && t.text != "Install status hook") {
            assert!(t.pos.x >= left, "{t:?}");
        }
    }

    #[test]
    fn state_note_replaces_counts() {
        let out = draw(&Fx::new(), WEB);
        assert!(run(&out, "— offline").is_some());
        assert!(!texts(&out).any(|t| t.text.contains("asking")));
    }

    #[test]
    fn fmt_clock_is_hours_and_minutes() {
        assert_eq!(fmt_clock(5 * 86_400 + 14 * 3600 + 2 * 60 + 59, 0), "14:02");
        assert_eq!(fmt_clock(0, 0), "00:00");
    }

    #[test]
    fn offline_since_is_local_time() {
        let mut fx = Fx::new();
        let note = |fx: &Fx, offset: i32| {
            let mut i = fx.input();
            i.utc_offset = offset;
            let out = header(&i, host(&i, WEB).unwrap(), frame(fx, WEB)).0;
            texts(&out)
                .find(|t| t.text.contains("offline since"))
                .cloned()
        };
        fx.host_since.insert(WEB, 0);
        assert_eq!(note(&fx, 19_800).unwrap().text, "— offline since 05:30");
        fx.host_since.insert(WEB, 3600);
        assert_eq!(note(&fx, -7200).unwrap().text, "— offline since 23:00");
    }

    #[test]
    fn too_old_frame_has_retry() {
        let mut fx = Fx::new();
        fx.hosts[0].state = HostState::TooOld {
            found: "3.0".into(),
        };
        let out = draw(&fx, DEV);
        let retry = run(&out, "Retry").expect("Retry label");
        let (b, h) = button(&fx, DEV);
        assert!(b.contains(Vec2::new(retry.pos.x + 2.0, retry.pos.y + 2.0)));
        assert_eq!(h, Some(Hit::FrameAction(DEV)));
    }

    #[test]
    fn offline_header_shows_since_and_error() {
        let mut fx = Fx::new();
        fx.host_since.insert(WEB, 14 * 3600 + 2 * 60);
        let out = draw(&fx, WEB);
        assert!(texts(&out).any(|t| t.text.contains("offline since 14:02")));
        assert!(run(&out, "· Connection timed out").is_some());
        assert_eq!(button(&fx, WEB).1, Some(Hit::FrameAction(WEB)));
        // Without a recorded time the note still says offline.
        fx.host_since.clear();
        let out = draw(&fx, WEB);
        assert!(run(&out, "— offline").is_some());
    }

    #[test]
    fn host_key_changed_says_where_to_look() {
        let mut fx = Fx::new();
        fx.hosts[1].state = HostState::HostKeyChanged;
        let out = draw(&fx, WEB);
        assert!(run(&out, "— host key changed: check ~/.ssh/known_hosts").is_some());
        assert!(run(&out, "Connect").is_some());
    }

    #[test]
    fn login_tile_turns_connect_into_check_now() {
        let mut fx = Fx::new();
        fx.hosts[1].state = HostState::NeedsAuth;
        assert!(run(&draw(&fx, WEB), "Connect").is_some());
        let login = SessionKey {
            host: WEB,
            id: LOGIN.into(),
        };
        fx.tiles.insert(login, Rect::new(0.0, 0.0, 100.0, 100.0));
        let out = draw(&fx, WEB);
        assert!(run(&out, "Check now").is_some());
        assert!(run(&out, "Connect").is_none());
        assert_eq!(button(&fx, WEB).1, Some(Hit::FrameAction(WEB)));
    }

    #[test]
    fn header_text_is_at_least_11_screen_px() {
        let mut fx = Fx::new();
        fx.camera = Camera {
            zoom: 0.35,
            ..fx.camera
        };
        let out = draw(&fx, WEB);
        let r = frame(&fx, WEB);
        for t in texts(&out) {
            assert!(t.size * 0.35 >= 11.0 - 1e-3, "{t:?}");
            // Inside the (grown) header band, above the divider.
            let bd = band(&fx.input(), r, FRAME_HEADER);
            assert!(t.pos.y >= bd.y && t.pos.y + 1.2 * t.size <= r.y + FRAME_HEADER + 1e-3);
        }
        assert_eq!(run(&out, "web").unwrap().weight, 600);
        let (b, _) = button(&fx, WEB);
        assert!(b.bottom() <= r.y + FRAME_HEADER);
    }

    #[test]
    fn header_band_ignores_zoom() {
        let mut fx = Fx::new();
        let r = frame(&fx, DEV);
        let want = Rect::new(r.x, r.y, r.w, frame_header(host(&fx.input(), DEV).unwrap()));
        for zoom in [1.0, 0.4, 0.2, 0.05, 2.0] {
            fx.camera = Camera { zoom, ..fx.camera };
            assert_eq!(header_band(&fx.input(), DEV, r), want, "{zoom}");
        }
    }

    #[test]
    fn zoomed_out_header_grows_up_never_into_the_tiles() {
        for zoom in [0.3, 0.2, 0.12, 0.08, 0.05] {
            let mut fx = Fx::new();
            fx.hooks.insert(DEV, HookState::Missing);
            fx.camera = Camera { zoom, ..fx.camera };
            let out = draw(&fx, DEV);
            let r = frame(&fx, DEV);
            let outline = shapes(&out).next().unwrap().rect;
            // The first tile row starts at the divider; its title bars grow up from there.
            let tiles_top =
                r.y + FRAME_HEADER - tc_layout::TITLE_H * (crate::chrome::chrome_scale(zoom) - 1.0);
            for t in texts(&out) {
                let bottom = t.pos.y + 1.2 * t.size;
                assert!(bottom <= tiles_top + 1e-3, "{zoom}: {t:?} vs {tiles_top}");
                assert!(t.pos.y >= outline.y - 1e-3, "{zoom}: {t:?}");
                // Never up into the frame row above (FRAME_GAP away).
                assert!(t.pos.y >= r.y - tc_layout::FRAME_GAP + 8.0, "{zoom}: {t:?}");
            }
            let (b, h) = button(&fx, DEV);
            assert!(b.bottom() <= tiles_top + 1e-3 && b.y >= outline.y, "{zoom}");
            assert_eq!(h, Some(Hit::FrameAction(DEV)), "{zoom}");
            let name = run(&out, "devbox").expect("name");
            assert_eq!(
                hit(
                    &fx.input(),
                    DEV,
                    r,
                    Vec2::new(name.pos.x + 1.0, name.pos.y + 1.0)
                ),
                Some(Hit::FrameHeader(DEV)),
                "{zoom}: the grown header is still the header"
            );
        }
    }

    #[test]
    fn a_long_host_name_is_clipped_to_the_frame() {
        let mut fx = Fx::new();
        fx.hosts[0].name = "n".repeat(200);
        let i = fx.input();
        let r = Rect::new(0.0, 0.0, 400.0, 300.0);
        let out = header(&i, host(&i, DEV).unwrap(), r).0;
        for t in texts(&out) {
            let w = t.max_w.unwrap_or_else(|| est_w(&t.text, t.size));
            assert!(t.pos.x + w <= r.right() - 13.0 + 1e-3, "{t:?}");
        }
    }
}
