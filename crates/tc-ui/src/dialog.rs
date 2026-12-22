//! Modal overlays: the kill and install-hook dialogs and the new-session host picker
//! (drawn over the jump picker in `jump.rs`).

use tc_types::{DrawCmd, Rect, Rgba, TextRun, Vec2};

use crate::input::{Dialog, Hit, UiInput};
use crate::overlay::{est_w, modal_card, modal_rect, shape, text, text_mid};

const KILL_W: f32 = 340.0;
const INSTALL_W: f32 = 540.0;
const PAD: f32 = 20.0;
const BTN_H: f32 = 32.0;
const BODY_LH: f32 = 19.0;
const DIFF_LINES: usize = 18;
const DIFF_LH: f32 = 16.0;
const PICKER_W: f32 = 320.0;
const PICKER_ROW: f32 = 32.0;
const PICKER_TOP: f32 = 48.0;
/// Title line box (15 px) plus the gap below it.
const TITLE_H: f32 = 18.0;
const TITLE_GAP: f32 = 8.0;
const FOOT_PAD: f32 = 14.0;

struct Layout {
    card: Rect,
    cancel: Rect,
    confirm: Rect,
    /// Wrapped body (kill) or explainer (install).
    body: Vec<String>,
}

/// Shown instead of an empty diff: re-installing over our own hooks only rewrites the script.
const SCRIPT_ONLY: &str = "settings.json stays as it is; only the hook script is updated.";

const EXPLAIN_NEW: &str = "This registers ~/.claude/hooks/tmuxcanvas-status.sh in ~/.claude/settings.json. Your other hooks stay as they are, and the original is kept as settings.json.tmuxcanvas-bak.";
const EXPLAIN_UPDATE: &str =
    "This updates ~/.claude/hooks/tmuxcanvas-status.sh; your settings.json hooks stay as they are.";

/// Diff lines shown: at most DIFF_LINES, then "…".
fn diff_lines(diff: &str) -> Vec<&str> {
    if diff.is_empty() {
        return vec![SCRIPT_ONLY];
    }
    let mut v: Vec<&str> = diff.lines().take(DIFF_LINES + 1).collect();
    if v.len() > DIFF_LINES {
        v[DIFF_LINES] = "…";
    }
    v
}

fn diff_band_h(diff: &str) -> f32 {
    diff_lines(diff).len() as f32 * DIFF_LH + 24.0
}

/// Unified-diff file headers and hunk markers: not changes.
fn is_header(l: &str) -> bool {
    l.starts_with("---") || l.starts_with("+++") || l.starts_with("@@")
}

/// Greedy word wrap by estimated width (a single over-long word is clipped by `max_w`).
fn wrap(s: &str, size: f32, w: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in s.split_whitespace() {
        match lines.last_mut() {
            Some(l) if est_w(l, size) + est_w(" ", size) + est_w(word, size) <= w => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

/// Button width: text, optional key hint, padding 14 each side.
fn btn_w(label: &str, hint: Option<&str>) -> f32 {
    est_w(label, 13.0) + hint.map_or(0.0, |h| 8.0 + est_w(h, 11.0)) + 28.0
}

fn hints(d: &Dialog) -> bool {
    matches!(d, Dialog::Kill { .. })
}

fn confirm_label(d: &Dialog) -> String {
    match d {
        Dialog::Kill { keys, .. } => crate::menu::kill_label(keys.len()),
        Dialog::InstallHook { update: true, .. } => "Update hook".into(),
        Dialog::InstallHook { .. } => "Install hook".into(),
    }
}

fn layout(i: &UiInput, d: &Dialog) -> Layout {
    let (w, body, h, foot_pad) = match d {
        Dialog::Kill { body, .. } => {
            let b = wrap(body, 13.0, KILL_W - 2.0 * PAD);
            let h = PAD + TITLE_H + TITLE_GAP + b.len() as f32 * BODY_LH + PAD + BTN_H + PAD;
            (KILL_W, b, h, PAD)
        }
        Dialog::InstallHook { diff, update, .. } => {
            let b = wrap(
                if *update { EXPLAIN_UPDATE } else { EXPLAIN_NEW },
                13.0,
                INSTALL_W - 2.0 * PAD,
            );
            let head = PAD + TITLE_H + TITLE_GAP + b.len() as f32 * BODY_LH + FOOT_PAD;
            let h = head + diff_band_h(diff) + FOOT_PAD + BTN_H + FOOT_PAD;
            (INSTALL_W, b, h, FOOT_PAD)
        }
    };
    let card = modal_rect(i, w, h);
    let by = card.bottom() - foot_pad - BTN_H;
    let (ch, kh) = if hints(d) {
        (Some("Esc"), Some("Enter"))
    } else {
        (None, None)
    };
    let cw = btn_w(&confirm_label(d), kh);
    let confirm = Rect::new(card.right() - PAD - cw, by, cw, BTN_H);
    let kw = btn_w("Cancel", ch);
    let cancel = Rect::new(confirm.x - 8.0 - kw, by, kw, BTN_H);
    Layout {
        card,
        cancel,
        confirm,
        body,
    }
}

fn button(
    out: &mut Vec<DrawCmd>,
    r: Rect,
    label: &str,
    hint: Option<(&str, Rgba)>,
    fill: Rgba,
    border: Rgba,
    color: Rgba,
) {
    out.push(shape(r, 6.0, fill, border, 1.0));
    let x = r.x + 14.0;
    out.push(text_mid(x, r.center().y, label, 13.0, 500, color, None));
    if let Some((h, c)) = hint {
        let hx = x + est_w(label, 13.0) + 8.0;
        out.push(text_mid(hx, r.center().y, h, 11.0, 400, c, None));
    }
}

pub(crate) fn build(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let Some(d) = &i.overlays.dialog else { return };
    let t = i.theme;
    let l = layout(i, d);
    let card = modal_card(i, out, l.card.w, l.card.h);
    let (title, confirm_fill, confirm_ink) = match d {
        Dialog::Kill { title, .. } => (title, t.error, Rgba::hex(0xFFFFFF)),
        Dialog::InstallHook { title, .. } => (title, t.text, t.ink),
    };
    let w = Some(card.w - 2.0 * PAD);
    out.push(text(
        Vec2::new(card.x + PAD, card.y + PAD),
        title,
        15.0,
        600,
        t.text,
        w,
    ));
    let body_y = card.y + PAD + TITLE_H + TITLE_GAP;
    for (n, line) in l.body.iter().enumerate() {
        out.push(text(
            Vec2::new(card.x + PAD, body_y + n as f32 * BODY_LH),
            line,
            13.0,
            400,
            t.muted,
            w,
        ));
    }
    if let Dialog::InstallHook { diff, .. } = d {
        let top = body_y + l.body.len() as f32 * BODY_LH + FOOT_PAD;
        let bx = Rect::new(card.x, top, card.w, diff_band_h(diff));
        out.push(shape(bx, 0.0, t.void, Rgba::default(), 0.0));
        for y in [bx.y, bx.bottom() - 1.0] {
            out.push(shape(
                Rect::new(bx.x, y, bx.w, 1.0),
                0.0,
                t.line,
                Rgba::default(),
                0.0,
            ));
        }
        out.push(DrawCmd::ClipPush(bx));
        for (n, line) in diff_lines(diff).into_iter().enumerate() {
            let row = Rect::new(bx.x, bx.y + 12.0 + n as f32 * DIFF_LH, bx.w, DIFF_LH);
            let (bg, c) = match line.as_bytes().first().filter(|_| !is_header(line)) {
                Some(b'+') => (Some(t.done.alpha(0.12)), Rgba::hex(0x7FD9A6)),
                Some(b'-') => (Some(t.error.alpha(0.12)), Rgba::hex(0xF2A0A3)),
                _ => (None, t.muted),
            };
            if let Some(f) = bg {
                out.push(shape(row, 0.0, f, Rgba::default(), 0.0));
            }
            out.push(DrawCmd::Text(TextRun {
                pos: Vec2::new(row.x + 14.0, row.center().y - 10.5 * 0.6),
                text: line.to_string(),
                size: 10.5,
                weight: 400,
                color: c,
                max_w: Some(row.w - 28.0),
                mono: true,
            }));
        }
        out.push(DrawCmd::ClipPop);
        if !diff.is_empty() {
            let added = diff
                .lines()
                .filter(|s| s.starts_with('+') && !is_header(s) && s.contains("command"))
                .count();
            let removed = diff
                .lines()
                .filter(|s| s.starts_with('-') && !is_header(s))
                .count();
            let s = if removed == 0 {
                format!("+ {added} hooks, nothing removed")
            } else {
                format!("+ {added} hooks, {removed} lines removed")
            };
            out.push(text_mid(
                card.x + PAD,
                l.cancel.center().y,
                &s,
                12.0,
                400,
                t.muted,
                Some((l.cancel.x - card.x - PAD - 8.0).max(0.0)),
            ));
        }
    }
    let (ch, kh) = if hints(d) {
        (Some(("Esc", t.muted)), Some(("Enter", t.text.alpha(0.75))))
    } else {
        (None, None)
    };
    button(out, l.cancel, "Cancel", ch, t.raised, t.line, t.text);
    button(
        out,
        l.confirm,
        &confirm_label(d),
        kh,
        confirm_fill,
        confirm_fill,
        confirm_ink,
    );
}

/// Modal: any point -> Some(_).
pub(crate) fn hit(i: &UiInput, p: Vec2) -> Option<Hit> {
    let l = layout(i, i.overlays.dialog.as_ref()?);
    Some(if l.confirm.contains(p) {
        Hit::DialogConfirm
    } else if l.cancel.contains(p) {
        Hit::DialogCancel
    } else {
        Hit::DialogBlank
    })
}

fn picker_card(i: &UiInput, n: usize) -> Rect {
    modal_rect(i, PICKER_W, PICKER_TOP + n as f32 * PICKER_ROW + 12.0)
}

fn picker_row(card: &Rect, top: f32, n: usize) -> Rect {
    Rect::new(
        card.x + 8.0,
        card.y + top + n as f32 * PICKER_ROW,
        card.w - 16.0,
        PICKER_ROW,
    )
}

/// The host picker, over the jump picker.
pub(crate) fn build_picker(i: &UiInput, out: &mut Vec<DrawCmd>) {
    crate::jump::build_picker(i, out);
    let Some(pk) = &i.overlays.picker else { return };
    let t = i.theme;
    let r = picker_card(i, pk.hosts.len());
    let card = modal_card(i, out, r.w, r.h);
    let w = Some(card.w - 32.0);
    out.push(text(
        Vec2::new(card.x + 16.0, card.y + 16.0),
        "New session on which host?",
        14.0,
        600,
        t.text,
        w,
    ));
    for (n, (_, name)) in pk.hosts.iter().enumerate() {
        let row = picker_row(&card, PICKER_TOP, n);
        let sel = n == pk.selected;
        if sel {
            out.push(shape(row, 8.0, t.hover, Rgba::default(), 0.0));
        }
        let c = if sel { t.text } else { t.muted };
        out.push(text_mid(
            row.x + 8.0,
            row.center().y,
            name,
            13.0,
            400,
            c,
            Some(row.w - 16.0),
        ));
    }
}

/// Modal: any point -> Some(_). The host picker, else the jump picker.
pub(crate) fn hit_picker(i: &UiInput, p: Vec2) -> Option<Hit> {
    let Some(pk) = &i.overlays.picker else {
        return crate::jump::hit_picker(i, p);
    };
    let card = picker_card(i, pk.hosts.len());
    let n = (0..pk.hosts.len()).find(|&n| picker_row(&card, PICKER_TOP, n).contains(p));
    Some(n.map_or(Hit::DialogBlank, Hit::PickerItem))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::HostPicker;
    use crate::overlay::fixture::{Fx, find_text, k, on};
    use crate::overlay::hit_overlays;

    #[test]
    fn kill_dialog_copy_and_modal_hits() {
        let mut fx = Fx::new();
        fx.overlays.dock_open = 1.0; // the modal still wins over it
        fx.overlays.dialog = Some(Dialog::Kill {
            keys: vec![k(1)],
            title: "Kill session api on devbox?".into(),
            body: "Running: claude".into(),
        });
        let cmds = fx.draw();
        find_text(&cmds, "Kill session api on devbox?");
        find_text(&cmds, "Running: claude");
        let kill = find_text(&cmds, "Kill session");
        let cancel = find_text(&cmds, "Cancel");
        let i = fx.input();
        assert_eq!(hit_overlays(&i, on(kill)), Some(Hit::DialogConfirm));
        assert_eq!(hit_overlays(&i, on(cancel)), Some(Hit::DialogCancel));
        assert_eq!(
            hit_overlays(&i, Vec2::new(1.0, 1.0)),
            Some(Hit::DialogBlank)
        );
        // Scrim covers the viewport.
        assert!(
            cmds.iter().any(|c| matches!(c, DrawCmd::Shape(s)
            if s.rect == Rect::new(0.0, 0.0, 1280.0, 800.0) && s.fill == fx.theme.void.alpha(0.6)))
        );

        // InstallHook: the diff is capped at DIFF_LINES, then "…".
        let diff = (0..30)
            .map(|n| format!("+line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        fx.overlays.dialog = Some(Dialog::InstallHook {
            host: 1,
            title: "Install status hook on devbox?".into(),
            diff,
            settings: Vec::new(),
            update: false,
        });
        let cmds = fx.draw();
        find_text(&cmds, "Install hook");
        find_text(&cmds, "…");
        let mono = cmds
            .iter()
            .filter(|c| matches!(c, DrawCmd::Text(t) if t.mono))
            .count();
        assert_eq!(mono, DIFF_LINES + 1);
    }

    #[test]
    fn killing_several_says_how_many() {
        let mut fx = Fx::new();
        fx.overlays.dialog = Some(Dialog::Kill {
            keys: vec![k(1), k(2)],
            title: "Kill 2 sessions?".into(),
            body: "api on devbox, build on devbox".into(),
        });
        let cmds = fx.draw();
        find_text(&cmds, "Kill 2 sessions?");
        let b = find_text(&cmds, "Kill 2 sessions");
        assert_eq!(hit_overlays(&fx.input(), on(b)), Some(Hit::DialogConfirm));
    }

    #[test]
    fn empty_diff_explains_script_only_update() {
        let mut fx = Fx::new();
        fx.overlays.dialog = Some(Dialog::InstallHook {
            host: 1,
            title: "Update status hook on devbox?".into(),
            diff: String::new(),
            settings: vec![(".claude".into(), "{}".into())],
            update: true,
        });
        let cmds = fx.draw();
        find_text(&cmds, "Update status hook on devbox?");
        find_text(&cmds, "Update hook");
        let t = find_text(
            &cmds,
            "settings.json stays as it is; only the hook script is updated.",
        );
        assert_eq!(t.color, fx.theme.muted);
    }

    #[test]
    fn picker_hit() {
        let mut fx = Fx::new();
        fx.overlays.picker = Some(HostPicker {
            hosts: vec![
                (0, "localhost".into()),
                (1, "devbox".into()),
                (3, "github".into()),
            ],
            selected: 0,
        });
        let cmds = fx.draw();
        find_text(&cmds, "New session on which host?");
        let i = fx.input();
        assert_eq!(
            hit_overlays(&i, on(find_text(&cmds, "devbox"))),
            Some(Hit::PickerItem(1))
        );
        assert_eq!(
            hit_overlays(&i, Vec2::new(1.0, 1.0)),
            Some(Hit::DialogBlank)
        );
    }

    #[test]
    fn kill_dialog_buttons_carry_key_hints() {
        let mut fx = Fx::new();
        fx.overlays.dialog = Some(Dialog::Kill {
            keys: vec![k(1)],
            title: "Kill session api on devbox?".into(),
            body: "Running: claude".into(),
        });
        let cmds = fx.draw();
        let esc = find_text(&cmds, "Esc");
        let enter = find_text(&cmds, "Enter");
        let i = fx.input();
        assert_eq!(hit_overlays(&i, on(esc)), Some(Hit::DialogCancel));
        assert_eq!(hit_overlays(&i, on(enter)), Some(Hit::DialogConfirm));
        let err = fx.theme.error;
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Shape(s)
            if s.fill == err && s.border == err)));
    }

    fn install(diff: &str) -> Fx {
        let mut fx = Fx::new();
        fx.overlays.dialog = Some(Dialog::InstallHook {
            host: 1,
            title: "Install status hook on devbox?".into(),
            diff: diff.into(),
            settings: Vec::new(),
            update: false,
        });
        fx
    }

    #[test]
    fn install_dialog_explains_and_counts() {
        let fx = install("+ \"command\": \"a\"\n+ \"command\": \"b\"\n  other");
        let cmds = fx.draw();
        assert!(cmds.iter().any(
            |c| matches!(c, DrawCmd::Text(t) if t.text.contains("tmuxcanvas-bak") && t.max_w.is_some())
        ));
        find_text(&cmds, "+ 2 hooks, nothing removed");
        let fx = install("+ \"command\": \"a\"\n- old");
        find_text(&fx.draw(), "+ 1 hooks, 1 lines removed");
    }

    #[test]
    fn added_diff_lines_are_highlighted() {
        let fx = install("+one\n+two\n-three\n four");
        let cmds = fx.draw();
        let n = |c: Rgba| {
            cmds.iter()
                .filter(|d| matches!(d, DrawCmd::Shape(s) if s.fill == c))
                .count()
        };
        assert_eq!(n(fx.theme.done.alpha(0.12)), 2);
        assert_eq!(n(fx.theme.error.alpha(0.12)), 1);
    }

    #[test]
    fn real_diff_headers_are_not_changes() {
        let fx = install(
            "--- settings.json (now)\n+++ settings.json (after install)\n@@ -1,2 +1,4 @@\n {\n+ \"command\": \"a\"\n+ \"command\": \"b\"\n }\n",
        );
        let cmds = fx.draw();
        find_text(&cmds, "+ 2 hooks, nothing removed");
        let n = |c: Rgba| {
            cmds.iter()
                .filter(|d| matches!(d, DrawCmd::Shape(s) if s.fill == c))
                .count()
        };
        assert_eq!(n(fx.theme.done.alpha(0.12)), 2);
        assert_eq!(n(fx.theme.error.alpha(0.12)), 0);
    }
}
