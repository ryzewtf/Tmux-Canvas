//! Summary card shown over a tile's content when its text would be too small (§5.4, §5.7).

use tc_types::{AgentStatus, DrawCmd, Rect, Rgba, SessionInfo, TextRun, Vec2};

use crate::chrome::{lamp, status_line};
use crate::fmt::{fmt_elapsed, fmt_since};
use crate::input::UiInput;
use crate::subs;
use crate::world::{CLEAR, est_w, host, shape, text};

mod ask;
mod text;
use ask::Button;
pub(crate) use text::*;

// Sizes as fractions of the content height.
const PAD: f32 = 0.06;
/// The status row is the headline (W9.1); the name is a muted caption under it.
const STATUS: f32 = 0.09;
const NAME: f32 = 0.05;
/// The filled card's headline: `"{short} {since}"`.
const HEADLINE: f32 = 0.135;
/// Claude's reply or the question's options: the card's main reading.
const DETAIL: f32 = 0.048;
const SCREEN: f32 = 0.042;
/// The tool/path chip, and the large reply of the Running and Done cards.
const CHIP: f32 = 0.045;
const LAST: f32 = 0.058;
/// Running's footer: the description, then the command.
const DESC: f32 = 0.042;
const CMD: f32 = 0.040;
/// The subagent rows and the Done box's header.
const SUB: f32 = 0.042;

/// Drawn over `c` (the content rect) with alpha `a`; sizes scale with the content height.
/// Top to bottom: status row, session name, task (≤ 2 lines), then a body filling the rest:
/// for an agent, what it last said this turn or its question's options (from the status hook);
/// for any other pane, its newest screen lines. An agent's own screen (spinner, hints, input
/// box) is never shown: the status row already says what it would.
pub(crate) fn build(
    i: &UiInput,
    s: Option<&SessionInfo>,
    status_at: f64,
    c: Rect,
    a: f32,
    out: &mut Vec<DrawCmd>,
) {
    // Colour starts exactly when the title bar turns solid (card alpha 0.5), never as a wash
    // over the live terminal; it replaces the dark card, whose text would show through.
    match s.filter(|s| s.status.needs_you() && a > 0.5) {
        Some(s) => filled(i, s, c, a, out),
        None => dark(i, s, status_at, c, a, out),
    }
}

/// The dark card: status headline and name, then the state's body.
fn dark(
    i: &UiInput,
    s: Option<&SessionInfo>,
    status_at: f64,
    c: Rect,
    a: f32,
    out: &mut Vec<DrawCmd>,
) {
    let t = i.theme;
    // Dim the content only: a dimmed surface would show the live terminal through the card.
    out.push(shape(c, 0.0, t.surface.alpha(a), CLEAR, 0.0));
    let card_a = a;
    let a = a * emphasis(i.unix_now, s);
    let h = c.h;
    let pad = PAD * h;
    let x = c.x + pad;
    let w = (c.w - 2.0 * pad).max(0.0);
    let mut y = c.y + pad;

    let (fs, st) = (STATUS * h, s.map_or(AgentStatus::None, |s| s.status));
    let shell = s.filter(|s| s.status == AgentStatus::None);
    let (row, color, lx) = match shell {
        Some(s) => (format!("● {}", s.command), t.soft, x),
        None => {
            lamp(
                i,
                st,
                status_at,
                Rect::new(x, y + 0.1 * fs, fs, fs),
                a,
                None,
                out,
            );
            let mut row = match st {
                AgentStatus::Exited => "Agent exited",
                _ => st.label(),
            }
            .to_string();
            let since = fmt_since(i.unix_now, s.and_then(|s| s.since));
            if !since.is_empty() {
                row = format!("{row} · {since}");
            }
            if let Some(n) = s.map(|s| s.agents).filter(|n| *n > 1) {
                row = format!("{row}  ·  {n} agents");
            }
            let color = match st {
                AgentStatus::None => t.muted,
                _ => t.status(st),
            };
            (row, color, x + 1.5 * fs)
        }
    };
    out.push(text(
        Vec2::new(lx, y),
        &row,
        fs,
        600,
        color.alpha(a),
        Some((x + w - lx).max(0.0)),
    ));
    y += 1.2 * fs + 0.04 * h;

    let Some(s) = s else { return };
    let ns = NAME * h;
    let siblings = host(i, s.key.host).map_or(&[][..], |h| &h.sessions);
    out.push(text(
        Vec2::new(x, y),
        &display_name(s, siblings),
        ns,
        600,
        t.muted.alpha(a),
        Some(w),
    ));
    y += 1.2 * ns + 0.03 * h;

    // What the user should know stays bright, even on a dimmed card.
    if let Some(n) = &s.note {
        let ds = DETAIL * h;
        out.push(text(
            Vec2::new(x, y),
            &n.tag,
            ds,
            600,
            t.note.alpha(card_a),
            Some(w),
        ));
        y += 1.3 * ds;
        for line in wrap(&n.line, cols(w, ds, false), 3) {
            out.push(text(
                Vec2::new(x, y),
                &line,
                ds,
                400,
                t.text.alpha(card_a),
                Some(w),
            ));
            y += 1.3 * ds;
        }
        y += 0.03 * h;
    }

    let b = Body {
        i,
        r: Rect::new(x, y, w, c.bottom() - pad - y),
        h,
        a,
    };
    match s.status {
        AgentStatus::Working => working(&b, s, out),
        AgentStatus::Running => running(&b, s, out),
        AgentStatus::None => shell_body(&b, s, out),
        _ => done(&b, s, out), // Asking/Exited below the solid threshold
    }
}

/// What a state's layout draws into: the area under the name, the card height its sizes are
/// fractions of, and the card's alpha.
struct Body<'a> {
    i: &'a UiInput<'a>,
    r: Rect,
    h: f32,
    a: f32,
}

impl Body<'_> {
    /// Plain `lines` from (x, y) down, `1.3 × size` apart; returns the y below them.
    fn put(
        &self,
        out: &mut Vec<DrawCmd>,
        mut y: f32,
        lines: Vec<String>,
        size: f32,
        color: Rgba,
        mono: bool,
    ) -> f32 {
        for line in lines {
            out.push(DrawCmd::Text(TextRun {
                pos: Vec2::new(self.r.x, y),
                text: line,
                size,
                weight: 400,
                color,
                max_w: Some(self.r.w),
                mono,
            }));
            y += 1.3 * size;
        }
        y
    }

    /// `s` in `size`, wrapped to every line left from `y` to `bottom`.
    fn reply(&self, out: &mut Vec<DrawCmd>, s: &str, y: f32, bottom: f32, size: f32) {
        let fit = (((bottom - y) / (1.3 * size)) + 0.1).floor().max(0.0) as usize;
        let lines = wrap(s, cols(self.r.w, size, false), fit);
        self.put(out, y, lines, size, self.i.theme.text.alpha(self.a), false);
    }

    /// A rounded label on the raised surface; returns the y below it.
    fn chip(&self, out: &mut Vec<DrawCmd>, y: f32, label: &str) -> f32 {
        let (t, size) = (self.i.theme, CHIP * self.h);
        let px = 0.6 * size;
        let w = (est_w(label, size) + 2.0 * px).min(self.r.w);
        let r = Rect::new(self.r.x, y, w, 1.2 * size + px);
        out.push(shape(
            r,
            0.3 * r.h,
            t.raised.alpha(self.a),
            t.edge.alpha(self.a),
            1.0,
        ));
        let at = Vec2::new(r.x + px, y + px / 2.0);
        out.push(text(
            at,
            label,
            size,
            500,
            t.soft.alpha(self.a),
            Some((w - 2.0 * px).max(0.0)),
        ));
        r.bottom() + 0.03 * self.h
    }
}

/// One subagent row: label, elapsed (empty on `+N more`), and whether it is lingering.
type SubRow = (String, String, bool);

/// At most `max` rows: running then lingering; past that the last is `+N more`, N counting
/// every row not shown.
/// `ended`: also list the ✓ rows of subagents that just finished (not in the Done box, which
/// counts only those still running).
fn sub_rows(i: &UiInput, s: &SessionInfo, max: usize, ended: bool) -> Vec<SubRow> {
    let (run, mut ling) = subs::visible(s, i.unix_now);
    if !ended {
        ling.clear();
    }
    let mut rows: Vec<SubRow> = run
        .iter()
        .map(|a| {
            (
                format!("⑂ {}", a.kind),
                fmt_elapsed(i.unix_now, a.start),
                false,
            )
        })
        .chain(ling.iter().map(|a| {
            let e = a.end.unwrap_or(a.start);
            (format!("✓ {}", a.kind), fmt_elapsed(e, a.start), true)
        }))
        .collect();
    if rows.len() > max {
        let more = rows.len() - (max - 1);
        rows.truncate(max - 1);
        rows.push((format!("+{more} more"), String::new(), false));
    }
    rows
}

impl Body<'_> {
    /// `rows` ending at `bottom`, between `x` and `x + w`; returns the y of their top.
    fn sub_block(
        &self,
        out: &mut Vec<DrawCmd>,
        rows: &[SubRow],
        x: f32,
        w: f32,
        bottom: f32,
    ) -> f32 {
        let (t, size) = (self.i.theme, SUB * self.h);
        let top = bottom - 1.3 * size * rows.len() as f32;
        for (n, (label, time, ling)) in rows.iter().enumerate() {
            let y = top + 1.3 * size * n as f32;
            let color = match (*ling, time.is_empty()) {
                (true, _) => t.done.alpha(0.6 * self.a),
                (_, true) => t.muted.alpha(self.a),
                _ => t.soft.alpha(self.a),
            };
            let tw = est_w(time, size);
            out.push(text(
                Vec2::new(x, y),
                label,
                size,
                400,
                color,
                Some((w - tw).max(0.0)),
            ));
            if !time.is_empty() {
                out.push(subs::mono(Vec2::new(x + w - tw, y), time, size, 400, color));
            }
        }
        top
    }

    /// The rows block pinned above `bottom`; returns the room's new bottom for the reply.
    fn with_rows(&self, out: &mut Vec<DrawCmd>, s: &SessionInfo, bottom: f32) -> f32 {
        let rows = sub_rows(self.i, s, 3, true);
        match rows.is_empty() {
            true => bottom,
            false => self.sub_block(out, &rows, self.r.x, self.r.w, bottom) - 0.02 * self.h,
        }
    }
}

/// Working (B): the tool as a chip, then what it said so far, filling the card.
fn working(b: &Body, s: &SessionInfo, out: &mut Vec<DrawCmd>) {
    let mut y = b.r.y;
    if !s.tool.is_empty() {
        y = b.chip(out, y, &tool_chip(&s.tool));
    }
    let bottom = b.with_rows(out, s, b.r.bottom());
    b.reply(out, &s.last, y, bottom, DETAIL * b.h);
}

/// Done (C): the last message, and a box for subagents still running.
fn done(b: &Body, s: &SessionInfo, out: &mut Vec<DrawCmd>) {
    let n = subs::visible(s, b.i.unix_now).0.len();
    let mut bottom = b.r.bottom();
    if n > 0 && s.status == AgentStatus::Done {
        let (t, size, pad) = (b.i.theme, SUB * b.h, 0.025 * b.h);
        let rows = sub_rows(b.i, s, 2, false);
        let h = 2.0 * pad + 1.3 * size * (rows.len() + 1) as f32;
        let r = Rect::new(b.r.x, bottom - h, b.r.w, h);
        out.push(shape(
            r,
            0.3 * 1.3 * size,
            t.raised.alpha(b.a),
            t.edge.alpha(b.a),
            1.0,
        ));
        let (x, w) = (r.x + pad, r.w - 2.0 * pad);
        let head = format!("⑂ {n} still running");
        out.push(text(
            Vec2::new(x, r.y + pad),
            &head,
            size,
            600,
            t.soft.alpha(b.a),
            Some(w),
        ));
        b.sub_block(out, &rows, x, w, r.bottom() - pad);
        bottom = r.y - 0.02 * b.h;
    }
    b.reply(out, &s.last, b.r.y, bottom, LAST * b.h);
}

/// Where the `+N more` row sits in `s`'s dark card over `c`, for hover; found by drawing the
/// card, so it can never disagree with it.
pub(crate) fn more_rect(i: &UiInput, s: &SessionInfo, c: Rect) -> Option<Rect> {
    let mut out = Vec::new();
    build(i, Some(s), 0.0, c, 1.0, &mut out);
    let size = SUB * c.h;
    out.iter().find_map(|d| match d {
        DrawCmd::Text(t)
            if t.size == size && t.text.starts_with('+') && t.text.ends_with(" more") =>
        {
            Some(Rect::new(
                t.pos.x,
                t.pos.y,
                est_w(&t.text, size),
                1.3 * size,
            ))
        }
        _ => None,
    })
}

/// Running (A): the reply, large, and the command's footer pinned to the bottom.
fn running(b: &Body, s: &SessionInfo, out: &mut Vec<DrawCmd>) {
    let (ds, cs) = (DESC * b.h, CMD * b.h);
    let cmd = short_command(s.tool.split_once(": ").map_or(&s.tool, |t| t.1));
    let n = cols(b.r.w, cs, true);
    let cmd = match (s.desc.is_empty(), cmd.is_empty()) {
        (_, true) => Vec::new(),
        (true, _) => wrap(&format!("$ {cmd}"), n, 2),
        (false, _) => vec![format!("$ {}", middle_ellipsis(&cmd, n.saturating_sub(2)))],
    };
    let mut foot = 1.3 * cs * cmd.len() as f32;
    if !s.desc.is_empty() {
        foot += 1.3 * ds;
    }
    let mut y = b.r.bottom() - foot;
    let bottom = b.with_rows(out, s, y - 0.02 * b.h);
    b.reply(out, &s.last, b.r.y, bottom, LAST * b.h);
    let t = b.i.theme;
    if !s.desc.is_empty() {
        y = b.put(out, y, vec![s.desc.clone()], ds, t.soft.alpha(b.a), false);
    }
    b.put(out, y, cmd, cs, t.faint.alpha(b.a), true);
}

/// Shell (B): the path as a chip, the newest 3 screen lines pinned to the bottom.
fn shell_body(b: &Body, s: &SessionInfo, out: &mut Vec<DrawCmd>) {
    let top = match s.path.is_empty() {
        true => b.r.y,
        false => b.chip(out, b.r.y, &short_command(&s.path)),
    };
    let screen = b.i.last_lines.get(&s.key).map_or(&[][..], Vec::as_slice);
    let mut lines = screen[screen.len().saturating_sub(3)..].to_vec();
    let size = SCREEN * b.h;
    // drop the oldest lines that would overlap the chip
    let fit = (((b.r.bottom() - top) / (1.3 * size)).floor().max(0.0)) as usize;
    lines.drain(..lines.len().saturating_sub(fit));
    let y = b.r.bottom() - 1.3 * size * lines.len() as f32;
    b.put(out, y, lines, size, b.i.theme.muted.alpha(b.a), true);
}

/// What needs you (variant 1): the status colour fills the card and every text is `ink`.
/// Headline, then who and where, then the state's body and buttons (`ask`).
fn filled(i: &UiInput, s: &SessionInfo, c: Rect, a: f32, out: &mut Vec<DrawCmd>) {
    let t = i.theme;
    out.push(shape(c, 0.0, t.status(s.status).alpha(a), CLEAR, 0.0));
    let h = c.h;
    let pad = PAD * h;
    let x = c.x + pad;
    let w = (c.w - 2.0 * pad).max(0.0);
    let mut y = c.y + pad;

    let fs = HEADLINE * h;
    let since = fmt_since(i.unix_now, s.since);
    let head = match ask::kind(i, s) {
        ask::Kind::Permission(_) if !s.tool.is_empty() => {
            format!("Allow {}? {since}", tool_name(&s.tool))
                .trim_end()
                .to_string()
        }
        _ => status_line(s.status, &since),
    };
    out.push(text(
        Vec2::new(x, y),
        &head,
        fs,
        800,
        t.ink.alpha(a),
        Some(w),
    ));
    y += 1.2 * fs + 0.03 * h;

    let ns = NAME * h;
    let hv = host(i, s.key.host);
    let siblings = hv.map_or(&[][..], |h| &h.sessions);
    let name = display_name(s, siblings);
    let who = match hv {
        Some(h) => format!("{name} on {}", h.name),
        None => name,
    };
    let who = match &s.note {
        Some(n) => format!("{who} · {}", n.tag),
        None => who,
    };
    out.push(text(
        Vec2::new(x, y),
        &who,
        ns,
        600,
        t.ink.alpha(0.75 * a),
        Some(w),
    ));
    ask::body(i, s, c, a, out);
}

/// Top of the filled card's body: below the headline and the name, as `filled` draws them.
fn filled_top(c: Rect) -> f32 {
    c.y + (PAD + 1.2 * HEADLINE + 0.03 + 1.2 * NAME + 0.04) * c.h
}

/// The filled card's buttons in content rect `c`, in drawing order.
pub(crate) struct CardLayout {
    pub buttons: Vec<Button>,
}

/// What `filled` draws as buttons for `s`; `chrome::hit` tests clicks against it, so the
/// two can never disagree.
pub(crate) fn layout(i: &UiInput, s: &SessionInfo, c: Rect) -> CardLayout {
    CardLayout {
        buttons: ask::body(i, s, c, 1.0, &mut Vec::new()),
    }
}

/// Card opacity: what needs you stays full; running work and results older than 10 min recede.
fn emphasis(unix_now: u64, s: Option<&SessionInfo>) -> f32 {
    match s.map(|s| (s.status, s.since)) {
        Some((AgentStatus::Working | AgentStatus::Running, _)) => 0.55,
        Some((AgentStatus::Done, Some(at))) if unix_now.saturating_sub(at) > 600 => 0.55,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use tc_types::Rgba;

    use super::*;
    use crate::world::tests::{Fx, sess, texts};

    const H: f32 = 300.0;

    /// Every text the card draws for `s` (400×300), with `lines` as its screen lines.
    fn card(s: &SessionInfo, lines: &[String]) -> Vec<TextRun> {
        let mut fx = Fx::new();
        fx.last_lines = HashMap::from([(s.key.clone(), lines.to_vec())]);
        let mut out = Vec::new();
        let c = Rect::new(0.0, 0.0, 400.0, H);
        build(&fx.input(), Some(s), 0.0, c, 1.0, &mut out);
        texts(&out).cloned().collect()
    }

    /// The body: the reply/options (DETAIL size) or screen lines (SCREEN size, mono).
    fn body(s: &SessionInfo, lines: &[&str]) -> Vec<TextRun> {
        let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        card(s, &lines)
            .into_iter()
            .filter(|t| [DETAIL, LAST, SCREEN].iter().any(|f| t.size == f * H))
            .collect()
    }

    fn strs(v: &[TextRun]) -> Vec<&str> {
        v.iter().map(|t| t.text.as_str()).collect()
    }

    /// Every run sits inside the card's padding.
    fn fits(v: &[TextRun]) -> bool {
        v.iter()
            .all(|t| t.pos.y + 1.2 * t.size <= H - PAD * H + 0.01)
    }

    #[test]
    fn card_names_a_numbered_session_by_its_window() {
        let mut s = sess(1, "0", AgentStatus::Done);
        s.windows = vec![crate::world::tests::win(0, "claude", true)];
        let names: Vec<String> = card(&s, &[])
            .into_iter()
            .filter(|t| t.size == NAME * H)
            .map(|t| t.text)
            .collect();
        assert_eq!(names, ["claude"]);
    }

    #[test]
    fn card_shows_the_last_reply_for_agents() {
        let mut s = sess(1, "api", AgentStatus::Done);
        s.last = "Done: all 211 tests pass.".into();
        let b = body(&s, &["❯", "────"]);
        assert_eq!(strs(&b), ["Done: all 211 tests pass."]);
        assert!(
            b.iter()
                .all(|t| !t.mono && t.color == tc_types::Theme::default().text)
        );
    }

    #[test]
    fn reply_fills_the_card_in_readable_text() {
        let mut s = sess(1, "api", AgentStatus::Working);
        s.last = "word ".repeat(300);
        let b = body(&s, &["✻ Architecting…"]);
        assert!(b.len() >= 6, "{:?}", strs(&b));
        assert!(fits(&b), "{b:?}");
        assert!(b.last().unwrap().text.ends_with('…'));
        assert!(b.iter().all(|t| t.size >= 0.045 * H));
    }

    #[test]
    fn question_card_lists_the_options() {
        let mut s = sess(1, "api", AgentStatus::Asking);
        s.task = "Which toppings?".into();
        s.last = "Mushroom · Pineapple · Olives".into();
        // The filled card's body (ink), drawn over the dark one.
        let ink = tc_types::Theme::default().ink;
        let filled = |s: &SessionInfo| -> Vec<TextRun> {
            body(s, &[])
                .into_iter()
                .filter(|t| t.color == ink)
                .collect()
        };
        assert_eq!(strs(&filled(&s)), ["Mushroom · Pineapple · Olives"]);
        // Nothing said yet: the task is the body.
        s.last.clear();
        assert_eq!(strs(&filled(&s)), ["Which toppings?"]);
    }

    #[test]
    fn needs_you_card_is_filled_with_ink_text() {
        let t = tc_types::Theme::default();
        let fx = Fx::new();
        let s = sess(1, "api", AgentStatus::Asking);
        let a = 0.8;
        let mut out = Vec::new();
        build(
            &fx.input(),
            Some(&s),
            0.0,
            Rect::new(0.0, 0.0, 400.0, H),
            a,
            &mut out,
        );
        // Instead of the dark card, never over it: its text would show through.
        let fa = a;
        let fills: Vec<Rgba> = out
            .iter()
            .filter_map(|c| match c {
                DrawCmd::Shape(sh) if sh.rect == Rect::new(0.0, 0.0, 400.0, H) => Some(sh.fill),
                _ => None,
            })
            .collect();
        assert_eq!(fills, [t.asking.alpha(fa)]);
        let runs: Vec<&TextRun> = texts(&out).collect();
        assert!(
            runs.iter().all(|r| r.color.0[..3] == t.ink.0[..3]),
            "only the filled card's ink text: {runs:?}"
        );
        let head = runs.iter().find(|r| r.text == "Asking 5m").unwrap();
        assert_eq!((head.weight, head.color), (800, t.ink.alpha(fa)));
        assert_eq!(head.size, HEADLINE * H);
        let who = runs.iter().find(|r| r.text == "api on devbox").unwrap();
        assert_eq!((who.weight, who.color), (600, t.ink.alpha(0.75 * fa)));
        assert!(runs.iter().all(|r| r.max_w.is_some()));
    }

    #[test]
    fn needs_you_card_stays_dark_below_the_solid_threshold() {
        use tc_layout::{content_rect, fit_rows, letterbox, tile_card_alpha};
        let fx = Fx::new();
        let t = &fx.theme;
        let k = crate::world::tests::key(1); // api, Asking
        let r = fx.tiles[&k];
        // The zoom where the card's reference text is 8 px tall: partly faded in.
        let cols = fx.input().tile_cols;
        let rows = fit_rows(cols, 0.5);
        let zoom = 8.0 * rows as f32 / letterbox(content_rect(r), cols, rows, 0.5).h;
        let ca = tile_card_alpha(r, zoom, 0.5, cols);
        let c = content_rect(r);
        assert!(ca > 0.0 && ca <= 0.5, "{ca}");
        let mut i = fx.input();
        i.camera.zoom = zoom;
        let mut out = Vec::new();
        crate::chrome::build(&i, &k, r, &mut out);
        let card: Vec<Rgba> = out
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::Shape(sh) if sh.rect == c => Some(sh.fill),
                _ => None,
            })
            .collect();
        assert!(card.contains(&t.surface.alpha(ca)), "{card:?}");
        assert!(
            !card.iter().any(|f| f.0[..3] == t.asking.0[..3]),
            "{card:?}"
        );
    }

    #[test]
    fn quiet_card_is_unchanged() {
        let t = tc_types::Theme::default();
        let fx = Fx::new();
        let s = sess(3, "chore", AgentStatus::Done);
        let mut out = Vec::new();
        let c = Rect::new(0.0, 0.0, 400.0, H);
        build(&fx.input(), Some(&s), 0.0, c, 1.0, &mut out);
        match &out[0] {
            DrawCmd::Shape(sh) => assert_eq!(sh.fill, t.surface.alpha(1.0)),
            c => panic!("{c:?}"),
        }
        let head = texts(&out).find(|r| r.text.starts_with("Done")).unwrap();
        assert_eq!((head.weight, head.color), (600, t.done));
    }

    #[test]
    fn agent_without_detail_hides_its_tui() {
        // Claude Code's spinner, hints and input box say nothing the status row doesn't.
        let mut s = sess(1, "api", AgentStatus::Working);
        s.last = String::new();
        assert!(
            body(
                &s,
                &[
                    "✻ Architecting… (23s)",
                    "(ctrl+b twice to run in background)"
                ]
            )
            .is_empty()
        );
    }

    #[test]
    fn card_uses_screen_lines_without_agent_status() {
        let mut s = sess(1, "api", AgentStatus::None);
        s.last = "old reply".into();
        let b = body(&s, &["$ ls"]);
        assert_eq!(strs(&b), ["$ ls"]);
        assert!(b[0].mono);
        assert!(card(&s, &[]).iter().all(|t| t.text != "No agent status"));
    }

    #[test]
    fn shell_card_shows_the_screen_lines_that_fit() {
        let s = sess(1, "api", AgentStatus::None);
        let lines: Vec<String> = (0..20).map(|n| format!("line {n}")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let b = body(&s, &refs);
        assert_eq!(strs(&b), ["line 17", "line 18", "line 19"]); // the newest 3, at the bottom
        assert!(fits(&b));
    }

    #[test]
    fn status_row_is_the_headline() {
        let mut s = sess(1, "api", AgentStatus::Done);
        s.agents = 2;
        let all = card(&s, &[]);
        let status = all.iter().find(|t| t.text.contains("Done")).unwrap();
        let name = all.iter().find(|t| t.text == "api").unwrap();
        assert!(status.size > name.size, "{status:?} vs {name:?}");
        assert_eq!(status.text, "Done · 5m  ·  2 agents");
        assert_eq!(status.color, tc_types::Theme::default().done);
        assert_eq!(status.weight, 600);
        assert_eq!(name.color, tc_types::Theme::default().muted);
        let mut e = sess(1, "api", AgentStatus::Exited);
        e.since = Some(220);
        let rows = card(&e, &[]);
        assert!(rows.iter().any(|t| t.text == "Agent exited 3m"));
    }

    #[test]
    fn same_label_gets_the_folder() {
        let mut a = sess(1, "claude", AgentStatus::Asking);
        a.path = "/w/api".into();
        let mut b = sess(2, "claude", AgentStatus::Done);
        b.path = "/w/web/".into();
        let c = sess(3, "notes", AgentStatus::None);
        let mut d = sess(4, "claude", AgentStatus::None);
        d.key.host = 9; // same label on another host: not a sibling
        let all = [a.clone(), b.clone(), c.clone(), d.clone()];
        assert_eq!(display_name(&a, &all), "claude — api");
        assert_eq!(display_name(&b, &all), "claude — web");
        assert_eq!(display_name(&c, &all), "notes");
        assert_eq!(display_name(&d, &all), "claude");
        a.path.clear();
        assert_eq!(display_name(&a, &all), "claude — $1");
    }

    #[test]
    fn old_done_cards_are_dimmed() {
        let fx = Fx::new();
        let mut i = fx.input();
        i.unix_now = 10_000;
        let base = fx.theme.surface.0[3];
        // (surface alpha, first text's alpha): the content dims, the surface never does, or
        // the live terminal under the card would show through it.
        let alphas = |s: &SessionInfo| {
            let mut out = Vec::new();
            build(
                &i,
                Some(s),
                0.0,
                Rect::new(0.0, 0.0, 400.0, H),
                1.0,
                &mut out,
            );
            let surface = match &out[0] {
                DrawCmd::Shape(sh) => sh.fill.0[3],
                c => panic!("{c:?}"),
            };
            let text = out.iter().find_map(|d| match d {
                DrawCmd::Text(t) => Some(t.color.0[3]),
                _ => None,
            });
            (surface, text.expect("a text run"))
        };
        let dim = |(sf, tx): (f32, f32)| sf == base && tx <= 0.55 + 1e-6;
        let full = |(sf, tx): (f32, f32)| sf == base && tx > 0.99;
        let mut s = sess(1, "api", AgentStatus::Done);
        s.since = Some(10_000 - 601);
        assert!(dim(alphas(&s)), "{:?}", alphas(&s));
        s.since = Some(10_000 - 60);
        assert!(full(alphas(&s)), "a fresh result stays full");
        s.status = AgentStatus::Working;
        assert!(dim(alphas(&s)), "{:?}", alphas(&s));
        for st in [AgentStatus::Asking, AgentStatus::Exited] {
            s.status = st;
            assert!(alphas(&s).0 == base, "{st:?}");
        }
    }

    fn run_texts(s: &SessionInfo, lines: &[&str]) -> Vec<TextRun> {
        card(s, &lines.iter().map(|l| l.to_string()).collect::<Vec<_>>())
    }

    fn find(v: &[TextRun], f: impl Fn(&str) -> bool) -> &TextRun {
        v.iter()
            .find(|t| f(&t.text))
            .unwrap_or_else(|| panic!("{v:?}"))
    }

    #[test]
    fn working_card_shows_tool_chip_then_reply() {
        let mut s = sess(1, "api", AgentStatus::Working);
        s.tool = "Edit: /w/api/src/auth.rs".into();
        s.last = "Patching the parser.".into();
        let v = run_texts(&s, &[]);
        let chip = find(&v, |t| t == "Edit · auth.rs");
        let reply = find(&v, |t| t == "Patching the parser.");
        assert_eq!(chip.size, CHIP * H);
        assert!(reply.pos.y > chip.pos.y);
        assert!(v.iter().any(|t| t.text.starts_with("Working")));
        assert!(v.iter().all(|t| t.text != "fix the parser"), "no task line");
    }

    #[test]
    fn running_card_shortens_the_command() {
        let mut s = sess(1, "api", AgentStatus::Running);
        s.tool = "Bash: cd /x && cargo build --workspace 2>&1 | tail -40".into();
        s.desc = "Build it".into();
        s.last = "Building now.".into();
        let v = run_texts(&s, &[]);
        let reply = find(&v, |t| t == "Building now.");
        let desc = find(&v, |t| t == "Build it");
        let cmd = find(&v, |t| t.starts_with("$ "));
        assert_eq!(cmd.text, "$ cargo build --workspace 2>&1 | tail -40");
        assert!(cmd.mono && cmd.pos.y > desc.pos.y && desc.pos.y > reply.pos.y);
        // A command too long for the line is cut in the middle.
        s.tool = format!("Bash: cargo build {} tail -40", "--features x ".repeat(8));
        let v = run_texts(&s, &[]);
        let cmd = find(&v, |t| t.starts_with("$ "));
        assert!(
            cmd.text.contains(" … ") && cmd.text.ends_with("tail -40"),
            "{cmd:?}"
        );
    }

    #[test]
    fn done_card_is_the_reply_only() {
        let mut s = sess(1, "api", AgentStatus::Done);
        s.last = "All green.".into();
        s.tool = "Edit: /a/b.rs".into();
        let v = run_texts(&s, &[]);
        assert_eq!(find(&v, |t| t == "All green.").size, LAST * H);
        assert!(
            v.iter()
                .all(|t| t.text != "fix the parser" && !t.text.contains("Edit"))
        );
    }

    #[test]
    fn shell_card_heads_with_its_command() {
        let mut s = sess(1, "api", AgentStatus::None);
        s.command = "zsh".into();
        s.path = "/home/u/notes".into();
        let v = run_texts(&s, &["a", "b", "c", "d"]);
        assert_eq!(find(&v, |t| t.starts_with('●')).text, "● zsh");
        assert!(v.iter().any(|t| t.text == "~/notes"));
        let screen: Vec<&str> = v
            .iter()
            .filter(|t| t.mono)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(screen, ["b", "c", "d"]);
        assert!(v.iter().all(|t| t.text != "No agent status"));
    }

    fn subs_of(kinds: &[&str]) -> Vec<tc_types::Subagent> {
        kinds
            .iter()
            .enumerate()
            .map(|(n, k)| tc_types::Subagent {
                id: format!("i{n}"),
                kind: k.to_string(),
                start: 300 + n as u64,
                end: None,
            })
            .collect()
    }

    fn all_text(s: &SessionInfo) -> Vec<String> {
        card(s, &[]).into_iter().map(|t| t.text).collect()
    }

    #[test]
    fn card_rows_cap_at_three_with_more() {
        let mut s = sess(1, "api", AgentStatus::Working);
        s.subs = subs_of(&["a", "b", "c", "d", "e"]);
        let t = all_text(&s);
        for want in ["⑂ a", "⑂ b", "+3 more"] {
            assert!(t.iter().any(|x| x == want), "{want}: {t:?}");
        }
        assert!(!t.iter().any(|x| x == "⑂ c"), "{t:?}");
        let c = Rect::new(0.0, 0.0, 400.0, H);
        let m = more_rect(&Fx::new().input(), &s, c).unwrap();
        assert!(c.contains(m.center()));
    }

    #[test]
    fn done_card_shows_still_running_box() {
        let mut s = sess(1, "api", AgentStatus::Done);
        s.subs = subs_of(&["a"]);
        let t = all_text(&s);
        assert!(t.iter().any(|x| x == "⑂ 1 still running"), "{t:?}");
        assert!(t.iter().any(|x| x == "⑂ a"), "{t:?}");
    }

    #[test]
    fn done_box_lists_only_running() {
        let mut s = sess(1, "api", AgentStatus::Done);
        s.subs = subs_of(&["a", "b", "c"]);
        s.subs[2].end = Some(399); // the fixture's clock is 400: c lingers with ✓
        let t = all_text(&s);
        assert!(t.iter().any(|x| x == "⑂ 2 still running"), "{t:?}");
        assert!(
            t.iter().any(|x| x == "⑂ a") && t.iter().any(|x| x == "⑂ b"),
            "{t:?}"
        );
        assert!(
            !t.iter().any(|x| x.contains("more") || x.contains('✓')),
            "{t:?}"
        );
    }

    #[test]
    fn done_card_without_running_has_no_box() {
        let s = sess(1, "api", AgentStatus::Done);
        assert!(!all_text(&s).iter().any(|x| x.contains("still running")));
    }

    #[test]
    fn asking_card_has_no_rows() {
        let mut s = sess(1, "api", AgentStatus::Asking);
        s.subs = subs_of(&["a", "b"]);
        assert!(!all_text(&s).iter().any(|x| x.starts_with('⑂')));
    }

    fn noted(st: AgentStatus, line: &str) -> SessionInfo {
        let mut s = sess(1, "api", st);
        s.note = Some(tc_types::Note {
            tag: "Heads up".into(),
            line: line.into(),
        });
        s
    }

    #[test]
    fn card_shows_the_note_above_the_reply() {
        let mut s = noted(AgentStatus::Done, "The project has no version history.");
        s.last = "All green.".into();
        let v = run_texts(&s, &[]);
        let name = find(&v, |t| t == "api");
        let tag = find(&v, |t| t == "Heads up");
        let line = find(&v, |t| t == "The project has no version history.");
        let reply = find(&v, |t| t == "All green.");
        let t = tc_types::Theme::default();
        assert_eq!((tag.size, tag.weight, tag.color), (DETAIL * H, 600, t.note));
        assert_eq!((line.size, line.color), (DETAIL * H, t.text));
        assert!(name.pos.y < tag.pos.y && tag.pos.y < line.pos.y && line.pos.y < reply.pos.y);
        assert!(fits(&v), "{v:?}");
    }

    #[test]
    fn long_note_leaves_room_for_the_reply() {
        let mut s = noted(AgentStatus::Done, &"abcd ".repeat(48));
        s.last = "word ".repeat(100);
        let v = run_texts(&s, &[]);
        let lines: Vec<&TextRun> = v
            .iter()
            .filter(|t| t.size == DETAIL * H && t.weight == 400)
            .collect();
        assert!(!lines.is_empty() && lines.len() <= 3, "{lines:?}");
        assert!(lines.last().unwrap().text.ends_with('…'), "{lines:?}");
        assert!(v.iter().any(|t| t.size == LAST * H), "{v:?}");
        assert!(fits(&v), "{v:?}");
    }

    #[test]
    fn note_stays_bright_on_a_working_card() {
        let mut s = noted(AgentStatus::Working, "Heads-up sentence.");
        s.last = "Patching the parser.".into();
        let v = run_texts(&s, &[]);
        assert_eq!(find(&v, |t| t == "Heads up").color.0[3], 1.0);
        assert_eq!(find(&v, |t| t == "Heads-up sentence.").color.0[3], 1.0);
        assert!(find(&v, |t| t.starts_with("Working")).color.0[3] <= 0.55 + 1e-6);
        assert!(find(&v, |t| t == "Patching the parser.").color.0[3] <= 0.55 + 1e-6);
    }

    #[test]
    fn note_without_a_line_shows_only_the_tag() {
        let s = noted(AgentStatus::Done, "");
        let v = run_texts(&s, &[]);
        let detail: Vec<&str> = v
            .iter()
            .filter(|t| t.size == DETAIL * H)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(detail, ["Heads up"]);
        assert!(v.iter().all(|t| !t.text.is_empty()), "{v:?}");
    }

    #[test]
    fn filled_card_names_the_note() {
        let s = noted(AgentStatus::Asking, "The project has no version history.");
        let v = run_texts(&s, &[]);
        assert!(
            v.iter().any(|t| t.text == "api on devbox · Heads up"),
            "{v:?}"
        );
    }

    #[test]
    fn long_note_never_overlaps_the_pinned_blocks() {
        let fx = Fx::new();
        let c = Rect::new(0.0, 0.0, 400.0, H);
        let mut done = noted(AgentStatus::Done, &"abcd ".repeat(48));
        done.last = "word ".repeat(100);
        done.subs = subs_of(&["a", "b", "c"]);
        let mut running = done.clone();
        running.status = AgentStatus::Running;
        running.desc = "Build it".into();
        running.tool = format!("Bash: cargo build {} tail -40", "--features x ".repeat(8));
        let mut working = done.clone();
        working.status = AgentStatus::Working;
        working.tool = "Edit: /w/api/src/auth.rs".into();
        for s in [done, running, working] {
            let mut out = Vec::new();
            build(&fx.input(), Some(&s), 0.0, c, 1.0, &mut out);
            let v: Vec<TextRun> = texts(&out).cloned().collect();
            assert!(fits(&v), "{:?}: {v:?}", s.status);
            let lines: Vec<usize> = out
                .iter()
                .enumerate()
                .filter(|(_, d)| {
                    matches!(d, DrawCmd::Text(t) if t.size == DETAIL * H && t.weight == 400
                        && t.text.starts_with("abcd"))
                })
                .map(|(n, _)| n)
                .collect();
            assert!(!lines.is_empty() && lines.len() <= 3, "{:?}", s.status);
            let last = lines[lines.len() - 1];
            let DrawCmd::Text(l) = &out[last] else {
                unreachable!()
            };
            let bottom = l.pos.y + 1.2 * l.size;
            // Everything drawn after the note: chip, reply, rows, box, footer.
            for d in &out[last + 1..] {
                let top = match d {
                    DrawCmd::Text(t) => t.pos.y,
                    DrawCmd::Shape(sh) => sh.rect.y,
                    _ => continue,
                };
                assert!(top >= bottom - 1e-3, "{:?}: {d:?} over {l:?}", s.status);
            }
        }
    }
}
