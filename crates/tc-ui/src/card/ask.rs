//! The filled card's body (Asking and Exited): the question, permission, exited or fallback
//! layout and its buttons. One function both draws them and returns their rects, so a click
//! always hits what was drawn.

use tc_types::{AgentStatus, DrawCmd, Question, Rect, Rgba, SessionInfo, Vec2};

use super::{DESC, DETAIL, PAD, cols, filled_top, short_command, wrap};
use crate::input::{CardAct, UiInput};
use crate::world::{CLEAR, est_w, mid_y, shape, text};

/// Sizes as fractions of the content height. The question text.
const Q: f32 = 0.062;
/// Button labels; a button is twice this tall.
const OPT: f32 = 0.052;
/// The permission card's command block.
const MONO: f32 = 0.045;
/// Between buttons, and between the text and the buttons.
const GAP: f32 = 0.025;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Look {
    /// Ink outline over a translucent fill.
    Plain,
    /// Ink-filled, with status-coloured text.
    Primary,
    /// Opens the tile: outline only.
    Ghost,
    /// A multi-select option, picked or not.
    Toggle(bool),
}

/// A button: its rect, label, action and look.
pub(crate) type Button = (Rect, String, CardAct, Look);
type Item = (String, CardAct, Look);

/// Which filled layout a session gets.
pub(super) enum Kind<'a> {
    Exited,
    /// The current question (`step` of `n`, 0-based) and its picks from a live draft.
    Question {
        q: &'a Question,
        step: usize,
        n: usize,
        picks: &'a [usize],
    },
    /// Permission choices read from the screen.
    Permission(&'a [String]),
    /// No hook questions and no usable screen choices (e.g. a v6 hook).
    Other,
    /// This prompt was answered from the card; waiting for the pane to move on.
    Sent,
}

pub(super) fn kind<'a>(i: &UiInput<'a>, s: &'a SessionInfo) -> Kind<'a> {
    let (drafts, choices) = (i.drafts, i.choices);
    if s.status == AgentStatus::Exited {
        return Kind::Exited;
    }
    if drafts
        .get(&s.key)
        .is_some_and(|d| d.sent && d.since.is_some() && d.since == s.since)
    {
        return Kind::Sent;
    }
    if let Some(last) = s.questions.len().checked_sub(1) {
        let d = drafts.get(&s.key).filter(|d| {
            d.since.is_some() && d.since == s.since && d.picks.len() == s.questions.len()
        });
        let step = d.map_or(0, |d| d.step.min(last));
        let picks = d
            .and_then(|d| d.picks.get(step))
            .map_or(&[][..], Vec::as_slice);
        return Kind::Question {
            q: &s.questions[step],
            step,
            n: s.questions.len(),
            picks,
        };
    }
    // The screen shows the active pane: its numbered list is the prompt only if that pane asks.
    match choices.get(&s.key) {
        Some(c)
            if !c.is_empty()
                && s.status == AgentStatus::Asking
                && s.urgent_pane == s.active_pane =>
        {
            Kind::Permission(c)
        }
        _ => Kind::Other,
    }
}

/// Draws the filled card's body for `s` (below the name, alpha `a`) and returns its buttons.
pub(super) fn body(
    i: &UiInput,
    s: &SessionInfo,
    c: Rect,
    a: f32,
    out: &mut Vec<DrawCmd>,
) -> Vec<Button> {
    let h = c.h;
    let pad = PAD * h;
    let top = filled_top(c);
    let (x, w, bottom) = (c.x + pad, (c.w - 2.0 * pad).max(0.0), c.bottom() - pad);
    let ink = i.theme.ink.alpha(a);
    let line = |size: f32| 1.3 * size * h;
    let k = kind(i, s);
    let cmd = short_command(s.tool.split_once(": ").map_or("", |t| t.1));
    let bp = 0.4 * MONO * h;

    // The buttons, whether they stack, how many are options, and the text height kept above.
    let (items, stack, opts, keep): (Vec<Item>, bool, usize, f32) = match &k {
        Kind::Exited => (
            vec![
                ("Open tile".into(), CardAct::Open, Look::Primary),
                ("Clear status".into(), CardAct::Clear, Look::Plain),
            ],
            true,
            0,
            if s.last.is_empty() { 0.0 } else { line(DETAIL) },
        ),
        Kind::Question { q, n, picks, .. } => {
            let mut v: Vec<Item> = q
                .options
                .iter()
                .enumerate()
                .map(|(j, o)| match q.multi {
                    true => (
                        o.clone(),
                        CardAct::Toggle(j),
                        Look::Toggle(picks.contains(&j)),
                    ),
                    false => (o.clone(), CardAct::Pick(j), Look::Plain),
                })
                .collect();
            if q.multi {
                v.push(("Submit".into(), CardAct::Submit, Look::Primary));
            }
            v.push(("Other…".into(), CardAct::Open, Look::Ghost));
            let dots = if *n > 1 { 0.015 * h + GAP * h } else { 0.0 };
            (v, !q.multi, q.options.len(), dots + line(Q))
        }
        Kind::Permission(choices) => {
            let v = choices
                .iter()
                .enumerate()
                .map(
                    |(j, l)| match l.contains("tell Claude") || l.starts_with("Type something") {
                        true => (l.clone(), CardAct::Open, Look::Ghost),
                        false => {
                            let look = if j == 0 { Look::Primary } else { Look::Plain };
                            (l.clone(), CardAct::Choice(j as u8 + 1), look)
                        }
                    },
                )
                .collect();
            let mut keep = if s.desc.is_empty() { 0.0 } else { line(DESC) };
            if !cmd.is_empty() {
                keep += 0.02 * h + line(MONO) + 2.0 * bp;
            }
            (v, false, choices.len(), keep)
        }
        Kind::Other | Kind::Sent => (
            vec![("Open tile".into(), CardAct::Open, Look::Plain)],
            true,
            0,
            line(DETAIL),
        ),
    };
    let y0 = top + keep + GAP * h;
    let area = Rect::new(x, y0, w, (bottom - y0).max(0.0));
    let buttons = fit(items, opts, stack, area, h);
    // The text fills everything above the buttons.
    let limit = buttons
        .iter()
        .map(|b| b.0.y)
        .fold(bottom + GAP * h, f32::min)
        - GAP * h;

    let para = |out: &mut Vec<DrawCmd>, y: f32, end: f32, s: &str, size: f32, weight, color| {
        let size = size * h;
        let fit = (((end - y) / (1.3 * size)) + 0.1).floor().max(0.0) as usize;
        let mut y = y;
        for l in wrap(s, cols(w, size, false), fit) {
            out.push(text(Vec2::new(x, y), &l, size, weight, color, Some(w)));
            y += 1.3 * size;
        }
        y
    };
    match k {
        Kind::Exited if !s.last.is_empty() => {
            let said = format!("Last said: {}", s.last);
            para(out, top, limit, &said, DETAIL, 400, ink);
        }
        Kind::Exited => {}
        Kind::Question { q, step, n, .. } => {
            let mut y = top;
            let mut label = q.text.clone();
            if n > 1 {
                let (dh, g) = (0.015 * h, 0.01 * h);
                let dw = (w - g * (n - 1) as f32) / n as f32;
                for j in 0..n {
                    let r = Rect::new(x + j as f32 * (dw + g), y, dw, dh);
                    let on = if j <= step { 1.0 } else { 0.25 };
                    out.push(shape(r, dh / 2.0, ink.alpha(on), CLEAR, 0.0));
                }
                y += dh + GAP * h;
                label = format!("{} of {n} · {label}", step + 1);
            }
            para(out, y, limit, &label, Q, 700, ink);
        }
        Kind::Permission(_) => {
            let mut y = top;
            if !s.desc.is_empty() {
                let cmd_min = if cmd.is_empty() {
                    0.0
                } else {
                    line(MONO) + 2.0 * bp
                };
                let end = (y + 2.0 * line(DESC)).min(limit - cmd_min);
                let soft = i.theme.ink.alpha(0.75 * a);
                y = para(out, y, end, &s.desc, DESC, 400, soft) + 0.02 * h;
            }
            let ms = MONO * h;
            let fit = (((limit - y - 2.0 * bp) / (1.3 * ms)) + 0.1)
                .floor()
                .max(0.0) as usize;
            let lines = wrap(&cmd, cols(w - 2.0 * bp, ms, true), fit);
            if !lines.is_empty() {
                let r = Rect::new(x, y, w, 1.3 * ms * lines.len() as f32 + 2.0 * bp);
                let shade = Rgba([0.0, 0.0, 0.0, 0.18 * a]);
                out.push(shape(r, bp, shade, CLEAR, 0.0));
                for (j, l) in lines.into_iter().enumerate() {
                    let at = Vec2::new(x + bp, y + bp + 1.3 * ms * j as f32);
                    out.push(DrawCmd::Text(tc_types::TextRun {
                        pos: at,
                        text: l,
                        size: ms,
                        weight: 400,
                        color: ink,
                        max_w: Some(w - 2.0 * bp),
                        mono: true,
                    }));
                }
            }
        }
        Kind::Other => {
            let said = if s.last.is_empty() { &s.task } else { &s.last };
            para(out, top, limit, said, DETAIL, 400, ink);
        }
        Kind::Sent => {
            para(out, top, limit, "Answer sent…", Q, 700, ink);
        }
    }
    draw(i, s, &buttons, h, a, out);
    buttons
}

/// `items` placed in `area`. When they don't all fit, the first `opts` items are options and
/// the last one that fits becomes `+N more…` (opens the tile), replacing everything after it.
fn fit(mut items: Vec<Item>, opts: usize, stack: bool, area: Rect, h: f32) -> Vec<Button> {
    if let Some(b) = place(&items, stack, area, h) {
        return b;
    }
    // Submit stays reachable: it follows the `+N more…` button.
    let submit = items
        .iter()
        .position(|i| i.1 == CardAct::Submit)
        .map(|p| items.remove(p));
    for p in (0..opts).rev() {
        let mut v = items[..p].to_vec();
        v.push((format!("+{} more…", opts - p), CardAct::Open, Look::Ghost));
        v.extend(submit.clone());
        if let Some(b) = place(&v, stack, area, h) {
            return b;
        }
    }
    Vec::new()
}

/// Full-width rows (`stack`) or wrapping pills, bottom-aligned in `area`; `None` if too tall.
fn place(items: &[Item], stack: bool, area: Rect, h: f32) -> Option<Vec<Button>> {
    let (size, gap) = (OPT * h, GAP * h);
    // Compact rows: a 4-option question plus `Other…` (5 rows) must fit under the headline.
    let bh = 1.6 * size;
    let (mut x, mut y, mut rects) = (0.0f32, 0.0f32, Vec::new());
    for (label, _, look) in items {
        let boxw = if matches!(look, Look::Toggle(_)) {
            1.2 * size
        } else {
            0.0
        };
        let bw = match stack {
            true => area.w,
            // est_w is for regular text; labels are bold, so leave slack or they clip.
            false => (1.1 * est_w(label, size) + boxw + 1.6 * size).min(area.w),
        };
        if x > 0.0 && (stack || x + bw > area.w) {
            (x, y) = (0.0, y + bh + 0.5 * gap);
        }
        rects.push(Rect::new(x, y, bw, bh));
        x += bw + gap;
    }
    let total = if items.is_empty() { 0.0 } else { y + bh };
    if total > area.h + 1e-3 {
        return None;
    }
    let dy = area.bottom() - total;
    let placed = rects.into_iter().zip(items);
    Some(
        placed
            .map(|(r, (l, act, look))| {
                (
                    Rect::new(area.x + r.x, dy + r.y, r.w, r.h),
                    l.clone(),
                    *act,
                    *look,
                )
            })
            .collect(),
    )
}

fn draw(i: &UiInput, s: &SessionInfo, buttons: &[Button], h: f32, a: f32, out: &mut Vec<DrawCmd>) {
    let t = i.theme;
    let (ink, st) = (t.ink, t.status(s.status));
    let size = OPT * h;
    let px = 0.8 * size;
    for (r, label, _, look) in buttons {
        let on = matches!(look, Look::Primary | Look::Toggle(true));
        let fill = match look {
            // shortcut: the renderer has no dashed outline, so the wireframe's dashed `Other…` is
            // an unfilled outline; add a dash style to `Shape` if it reads too much like a button.
            Look::Ghost => CLEAR,
            _ if on => ink,
            _ => Rgba([1.0, 1.0, 1.0, 0.18]),
        };
        let edge = ink.alpha(if on { 1.0 } else { 0.55 });
        out.push(shape(*r, 0.3 * r.h, fill.alpha(a), edge.alpha(a), 1.5));
        let fg = if on { st } else { ink };
        let mut tx = r.x + px;
        if let Look::Toggle(picked) = look {
            let bs = 0.8 * size;
            let b = Rect::new(tx, r.y + (r.h - bs) / 2.0, bs, bs);
            let f = if *picked { st } else { CLEAR };
            out.push(shape(b, 0.2 * bs, f.alpha(a), fg.alpha(a), 1.5));
            tx += 1.2 * size;
        }
        let at = Vec2::new(tx, mid_y(r.y, r.h, size));
        let max = Some((r.right() - px - tx).max(0.0));
        out.push(text(at, label, size, 600, fg.alpha(a), max));
    }
}

#[cfg(test)]
mod tests {
    use tc_layout::content_rect;
    use tc_types::Draft;

    use super::*;
    use crate::card::{build, layout};
    use crate::input::Hit;
    use crate::world::session;
    use crate::world::tests::{Fx, key, texts};

    struct Card {
        buttons: Vec<Button>,
        /// Every drawn text, joined by spaces.
        text: String,
        draw: Vec<DrawCmd>,
        ink: Rgba,
    }

    /// Lays out api's (key 1) filled card after `edit`, checks that `chrome::hit` at every
    /// button's centre gives that button's action and that each button sits inside the card.
    fn card(edit: impl FnOnce(&mut Fx, &mut SessionInfo)) -> Card {
        let mut fx = Fx::new();
        let mut s = fx.hosts[0].sessions[0].clone();
        s.urgent_pane = "%1".into();
        edit(&mut fx, &mut s);
        fx.hosts[0].sessions[0] = s;
        let mut i = fx.input();
        // Card fully in: the reference text (`UiInput::tile_cols` columns) is 5 px.
        i.camera.zoom = 0.25;
        let k = key(1);
        let r = fx.tiles[&k];
        let c = content_rect(r);
        let s = session(&i, &k).unwrap();
        let buttons = layout(&i, s, c).buttons;
        for b in &buttons {
            let hit = crate::chrome::hit(&i, &k, r, b.0.center());
            assert_eq!(hit, Some(Hit::CardAct(k.clone(), b.2)), "{b:?}");
            assert!(b.0.right() <= c.right() && b.0.bottom() <= c.bottom() - PAD * c.h + 0.01);
        }
        let mut draw = Vec::new();
        build(&i, Some(s), 0.0, c, 1.0, &mut draw);
        let text = texts(&draw)
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        Card {
            buttons,
            text,
            draw,
            ink: fx.theme.ink,
        }
    }

    fn acts(c: &Card) -> Vec<CardAct> {
        c.buttons.iter().map(|b| b.2).collect()
    }

    fn q(text: &str, multi: bool, options: &[&str]) -> Question {
        Question {
            text: text.into(),
            multi,
            options: options.iter().map(|o| o.to_string()).collect(),
        }
    }

    fn draft(since: u64, step: usize, picks: Vec<Vec<usize>>) -> Draft {
        Draft {
            since: Some(since),
            step,
            picks,
            sent: false,
        }
    }

    #[test]
    fn sent_answer_shows_no_options() {
        // Between sending and the pane moving on, the card must not offer the question again.
        let c = card(|fx, s| {
            two_questions(
                fx,
                s,
                Draft {
                    sent: true,
                    ..draft(100, 0, vec![vec![1], vec![0]])
                },
            )
        });
        assert_eq!(acts(&c), [CardAct::Open]);
        assert!(c.text.contains("Answer sent…"), "{}", c.text);
    }

    fn two_questions(fx: &mut Fx, s: &mut SessionInfo, d: Draft) {
        s.questions = vec![
            q("Which colour?", false, &["Red", "Blue"]),
            q("Which fruits?", true, &["Apple", "Cherry"]),
        ];
        fx.drafts.insert(key(1), d);
    }

    #[test]
    fn single_question_has_a_button_per_option() {
        let c = card(|_, s| s.questions = vec![q("Quarantine which?", false, &["net", "fs"])]);
        use CardAct::*;
        assert_eq!(acts(&c), [Pick(0), Pick(1), Open]);
        let labels: Vec<&str> = c.buttons.iter().map(|b| b.1.as_str()).collect();
        assert_eq!(labels, ["net", "fs", "Other…"]);
        assert!(c.text.contains("Quarantine which?"));
        // Stacked: one full-width row each.
        assert_eq!(c.buttons[0].0.w, c.buttons[1].0.w);
        assert!(c.buttons[1].0.y > c.buttons[0].0.bottom());
    }

    #[test]
    fn four_options_and_other_fit_without_overflow() {
        // AskUserQuestion allows up to 4 options; seen live: 3 options already overflowed.
        let c = card(|_, s| {
            s.questions = vec![q("Which colour?", false, &["Red", "Green", "Blue", "Grey"])]
        });
        use CardAct::*;
        assert_eq!(acts(&c), [Pick(0), Pick(1), Pick(2), Pick(3), Open]);
    }

    #[test]
    fn multi_select_toggles_and_submits() {
        let c = card(|fx, s| {
            s.questions = vec![q("Which checks?", true, &["clippy", "fmt", "tests"])];
            fx.drafts.insert(key(1), draft(100, 0, vec![vec![1]]));
        });
        use CardAct::*;
        assert_eq!(acts(&c), [Toggle(0), Toggle(1), Toggle(2), Submit, Open]);
        let looks: Vec<Look> = c.buttons.iter().map(|b| b.3).collect();
        assert_eq!(
            &looks[..3],
            [Look::Toggle(false), Look::Toggle(true), Look::Toggle(false)]
        );
        // Option 1 is drawn selected: ink-filled.
        let fill = c.draw.iter().find_map(|d| match d {
            DrawCmd::Shape(sh) if sh.rect == c.buttons[1].0 => Some(sh.fill),
            _ => None,
        });
        assert_eq!(fill, Some(c.ink));
    }

    #[test]
    fn several_questions_follow_the_draft_step() {
        let c = card(|fx, s| two_questions(fx, s, draft(100, 1, vec![vec![0], vec![]])));
        assert!(
            c.text.contains("2 of 2") && c.text.contains("Which fruits?"),
            "{}",
            c.text
        );
        assert!(!c.text.contains("Which colour?"));
        assert_eq!(c.buttons[0].2, CardAct::Toggle(0));
    }

    #[test]
    fn stale_draft_restarts_at_the_first_question() {
        let c = card(|fx, s| two_questions(fx, s, draft(99, 1, vec![vec![0]])));
        assert!(
            c.text.contains("1 of 2") && c.text.contains("Which colour?"),
            "{}",
            c.text
        );
        assert_eq!(c.buttons[0].2, CardAct::Pick(0));
        // Picks that no longer match the question count restart too (as the app resets them).
        let c = card(|fx, s| {
            two_questions(fx, s, draft(0, 1, vec![vec![0], vec![]]));
            s.questions.push(q("Which size?", false, &["S"]));
        });
        assert!(c.text.contains("1 of 3"), "{}", c.text);
        // None == None is not a match either.
        let c = card(|fx, s| {
            two_questions(fx, s, draft(0, 1, vec![vec![0]]));
            s.since = None;
            fx.drafts.get_mut(&key(1)).unwrap().since = None;
        });
        assert!(c.text.contains("1 of 2"), "{}", c.text);
    }

    fn permission(fx: &mut Fx, s: &mut SessionInfo) {
        s.tool = "Bash: rm -rf target && cargo test".into();
        s.desc = "Clean rebuild".into();
        let choices = ["Yes", "Yes, and don't ask again", "No, and tell Claude…"];
        fx.choices
            .insert(key(1), choices.map(String::from).to_vec());
    }

    #[test]
    fn permission_uses_screen_choices() {
        let c = card(permission);
        use CardAct::*;
        assert_eq!(acts(&c), [Choice(1), Choice(2), Open]);
        let c = card(|fx, s| {
            permission(fx, s);
            fx.choices
                .insert(key(1), vec!["Yes".into(), "Type something.".into()]);
        });
        assert_eq!(acts(&c), [Choice(1), Open]);
        assert_eq!(c.buttons[0].3, Look::Primary);
        let head = texts(&c.draw).next().unwrap();
        assert!(head.text.starts_with("Allow Bash?"), "{head:?}");
        assert!(c.text.contains("rm -rf target && cargo test") && c.text.contains("Clean rebuild"));
    }

    #[test]
    fn permission_without_screen_choices_only_opens() {
        let c = card(|fx, s| {
            permission(fx, s);
            s.urgent_pane = "%2".into(); // the tile shows %1
        });
        assert_eq!(acts(&c), [CardAct::Open]);
        assert_eq!(c.buttons[0].1, "Open tile");
        assert!(!c.text.contains("Allow"));
    }

    #[test]
    fn overflowing_options_end_in_more() {
        let opts: Vec<String> = (0..12).map(|n| format!("option {n}")).collect();
        let c = card(|_, s| {
            let refs: Vec<&str> = opts.iter().map(String::as_str).collect();
            s.questions = vec![q("Pick one", false, &refs)];
        });
        let p = c.buttons.len() - 1;
        assert!(p < 12, "{:?}", c.buttons);
        let want: Vec<CardAct> = (0..p).map(CardAct::Pick).chain([CardAct::Open]).collect();
        assert_eq!(acts(&c), want);
        assert_eq!(c.buttons[p].1, format!("+{} more…", 12 - p));
    }

    #[test]
    fn overflowing_multi_select_keeps_submit() {
        let opts: Vec<String> = (0..30).map(|n| format!("option {n}")).collect();
        let c = card(|_, s| {
            let refs: Vec<&str> = opts.iter().map(String::as_str).collect();
            s.questions = vec![q("Pick some", true, &refs)];
        });
        let acts = acts(&c);
        assert!(acts.contains(&CardAct::Open) && acts.contains(&CardAct::Submit));
        assert!(
            c.buttons.iter().any(|b| b.1.starts_with('+')),
            "{:?}",
            c.buttons
        );
    }

    #[test]
    fn old_hook_question_falls_back() {
        let c = card(|_, s| s.task = "Which toppings?".into());
        assert_eq!(acts(&c), [CardAct::Open]);
        assert_eq!(c.buttons[0].1, "Open tile");
        assert!(c.text.contains("Which toppings?"));
    }

    #[test]
    fn exited_card_offers_open_and_clear() {
        let c = card(|_, s| {
            s.status = AgentStatus::Exited;
            s.last = "Re-running the job.".into();
        });
        let b: Vec<(&str, CardAct)> = c.buttons.iter().map(|b| (b.1.as_str(), b.2)).collect();
        assert_eq!(
            b,
            [
                ("Open tile", CardAct::Open),
                ("Clear status", CardAct::Clear)
            ]
        );
        assert!(c.text.contains("Last said: Re-running the job."));
    }
}
