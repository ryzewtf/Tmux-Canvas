//! Right-click menu.

use tc_types::{DrawCmd, HostView, Rect, Vec2};

use crate::input::{Hit, Menu, MenuItem, UiInput};
use crate::overlay::{est_w, shape, text_mid};

const MENU_W: f32 = 240.0;
const ROW: f32 = 30.0;
const PAD: f32 = 5.0;
/// A separator slot: 1 px line with 4 px above and below.
const SEP: f32 = 9.0;

pub fn label(item: &MenuItem, hosts: &[HostView]) -> String {
    match item {
        MenuItem::Copy => "Copy".into(),
        MenuItem::Paste => "Paste".into(),
        MenuItem::ZoomToTile(_) => "Zoom to tile".into(),
        MenuItem::Rename(_) => "Rename".into(),
        MenuItem::NewSessionOn(h) => {
            let name = hosts
                .iter()
                .find(|v| v.id == *h)
                .map_or("", |v| v.name.as_str());
            format!("New session on {name}")
        }
        MenuItem::KillSessions(keys) => kill_label(keys.len()),
        MenuItem::InstallHook(_) => "Install status hook".into(),
        MenuItem::Retry(_) => "Retry".into(),
        MenuItem::Hide(_) => "Hide".into(),
        MenuItem::SortByName(_) => "Sort tiles by name".into(),
    }
}

/// "Kill session", or "Kill 3 sessions".
pub(crate) fn kill_label(n: usize) -> String {
    if n == 1 {
        "Kill session".into()
    } else {
        format!("Kill {n} sessions")
    }
}

/// Right-aligned shortcut text for an item; `m` is the modifier label ("Ctrl+Alt").
pub fn shortcut(item: &MenuItem, m: &str) -> Option<String> {
    match item {
        MenuItem::Copy => Some("Ctrl+Shift+C".into()),
        MenuItem::Paste => Some("Ctrl+Shift+V".into()),
        MenuItem::ZoomToTile(_) => Some(format!("{m}+Enter")),
        MenuItem::Rename(_) => Some(format!("{m}+R")),
        MenuItem::NewSessionOn(_) => Some(format!("{m}+N")),
        MenuItem::KillSessions(_) => Some(format!("{m}+K")),
        _ => None,
    }
}

fn is_clip(item: &MenuItem) -> bool {
    matches!(item, MenuItem::Copy | MenuItem::Paste)
}

/// A separator sits above item `n`: after the clipboard group, or before Kill.
fn sep_before(items: &[MenuItem], n: usize) -> bool {
    n > 0
        && ((is_clip(&items[n - 1]) && !is_clip(&items[n]))
            || matches!(items[n], MenuItem::KillSessions(_)))
}

/// Offset of item `n`'s row from the first row's top.
fn row_y(items: &[MenuItem], n: usize) -> f32 {
    (0..=n).filter(|&k| sep_before(items, k)).count() as f32 * SEP + n as f32 * ROW
}

/// Menu rect, clamped inside the viewport.
fn menu_rect(i: &UiInput) -> Option<Rect> {
    let m = i.overlays.menu.as_ref()?;
    let h = if m.items.is_empty() {
        2.0 * PAD
    } else {
        row_y(&m.items, m.items.len() - 1) + ROW + 2.0 * PAD
    };
    // Wide enough for the longest label and its shortcut (host names vary), up to the window.
    let need = m
        .items
        .iter()
        .map(|it| {
            let sc = shortcut(it, i.modifier_label).map_or(0.0, |s| est_w(&s, 12.0) + 12.0);
            2.0 * PAD + 20.0 + est_w(&label(it, i.hosts), 13.0) + 4.0 + sc
        })
        .fold(MENU_W, f32::max);
    let w = need.min(i.viewport.x);
    let x = m.at.x.min(i.viewport.x - w).max(0.0);
    let y = m.at.y.min(i.viewport.y - h).max(0.0);
    Some(Rect::new(x, y, w, h))
}

/// Move the keyboard highlight by `delta`, wrapping. Items are never disabled today.
pub fn menu_move(m: &mut Menu, delta: i32) {
    let n = m.items.len() as i32;
    if n == 0 {
        return;
    }
    m.selected = Some(match m.selected {
        None if delta >= 0 => (delta - 1).rem_euclid(n),
        None => (n + delta).rem_euclid(n),
        Some(s) => (s as i32 + delta).rem_euclid(n),
    } as usize);
}

fn row_rect(r: &Rect, items: &[MenuItem], n: usize) -> Rect {
    Rect::new(r.x + PAD, r.y + PAD + row_y(items, n), r.w - 2.0 * PAD, ROW)
}

pub(crate) fn build(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let (Some(m), Some(r)) = (&i.overlays.menu, menu_rect(i)) else {
        return;
    };
    let t = i.theme;
    out.push(shape(r, 8.0, t.surface, t.line, 1.0));
    for h in [m.hover, m.selected]
        .into_iter()
        .flatten()
        .filter(|&h| h < m.items.len())
    {
        out.push(shape(
            row_rect(&r, &m.items, h),
            5.0,
            t.hover,
            Default::default(),
            0.0,
        ));
    }
    for (n, item) in m.items.iter().enumerate() {
        let row = row_rect(&r, &m.items, n);
        if sep_before(&m.items, n) {
            out.push(shape(
                Rect::new(row.x + 6.0, row.y - SEP + 4.0, row.w - 12.0, 1.0),
                0.0,
                t.line,
                Default::default(),
                0.0,
            ));
        }
        let c = if matches!(item, MenuItem::KillSessions(_)) {
            t.error
        } else {
            t.text
        };
        let sc = shortcut(item, i.modifier_label);
        let sc_w = sc.as_ref().map_or(0.0, |s| est_w(s, 12.0) + 12.0);
        let s = label(item, i.hosts);
        out.push(text_mid(
            row.x + 10.0,
            row.center().y,
            &s,
            13.0,
            400,
            c,
            Some((row.w - 20.0 - sc_w).max(0.0)),
        ));
        if let Some(sc) = sc {
            out.push(text_mid(
                row.right() - 10.0 - sc_w + 12.0,
                row.center().y,
                &sc,
                12.0,
                400,
                t.muted,
                Some(sc_w - 12.0),
            ));
        }
    }
}

pub(crate) fn hit(i: &UiInput, p: Vec2) -> Option<Hit> {
    let r = menu_rect(i)?;
    if !r.contains(p) {
        return None;
    }
    let items = &i.overlays.menu.as_ref()?.items;
    Some(
        (0..items.len())
            .find(|&k| row_rect(&r, items, k).contains(p))
            .map_or(Hit::MenuBlank, Hit::MenuItem),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::fixture::{Fx, find_text, hosts, k, on};
    use crate::overlay::hit_overlays;

    #[test]
    fn menu_labels_exact() {
        let h = hosts();
        assert_eq!(
            label(&MenuItem::NewSessionOn(1), &h),
            "New session on devbox"
        );
        assert_eq!(label(&MenuItem::Copy, &h), "Copy");
        assert_eq!(label(&MenuItem::Paste, &h), "Paste");
        assert_eq!(label(&MenuItem::ZoomToTile(k(1)), &h), "Zoom to tile");
        assert_eq!(label(&MenuItem::Rename(k(1)), &h), "Rename");
        assert_eq!(
            label(&MenuItem::KillSessions(vec![k(1)]), &h),
            "Kill session"
        );
        assert_eq!(
            label(&MenuItem::KillSessions(vec![k(1), k(2), k(3)]), &h),
            "Kill 3 sessions"
        );
        assert_eq!(label(&MenuItem::InstallHook(1), &h), "Install status hook");
        assert_eq!(label(&MenuItem::Retry(1), &h), "Retry");
        assert_eq!(label(&MenuItem::Hide(k(1)), &h), "Hide");
        assert_eq!(label(&MenuItem::SortByName(1), &h), "Sort tiles by name");

        // Drawn clamped inside the viewport, Kill in error, rows hit by index.
        let mut fx = Fx::new();
        fx.overlays.menu = Some(Menu {
            at: Vec2::new(1270.0, 790.0),
            items: vec![MenuItem::Copy, MenuItem::KillSessions(vec![k(1)])],
            hover: Some(1),
            selected: None,
        });
        let cmds = fx.draw();
        let kill = find_text(&cmds, "Kill session");
        assert_eq!(kill.color, fx.theme.error);
        assert!(kill.pos.x + 100.0 < 1280.0 && kill.pos.y < 790.0);
        assert_eq!(hit_overlays(&fx.input(), on(kill)), Some(Hit::MenuItem(1)));
        assert_eq!(
            hit_overlays(&fx.input(), on(find_text(&cmds, "Copy"))),
            Some(Hit::MenuItem(0))
        );
    }

    #[test]
    fn menu_move_wraps() {
        let mut m = Menu {
            at: Vec2::new(0.0, 0.0),
            items: vec![MenuItem::Copy, MenuItem::Paste, MenuItem::Retry(1)],
            hover: None,
            selected: None,
        };
        menu_move(&mut m, 1);
        assert_eq!(m.selected, Some(0));
        m.selected = Some(2);
        menu_move(&mut m, 1);
        assert_eq!(m.selected, Some(0));
        menu_move(&mut m, -1);
        assert_eq!(m.selected, Some(2));
    }

    fn five() -> Fx {
        let mut fx = Fx::new();
        fx.overlays.menu = Some(Menu {
            at: Vec2::new(100.0, 100.0),
            items: vec![
                MenuItem::Copy,
                MenuItem::Paste,
                MenuItem::ZoomToTile(k(1)),
                MenuItem::Rename(k(1)),
                MenuItem::KillSessions(vec![k(1)]),
            ],
            hover: None,
            selected: None,
        });
        fx
    }

    #[test]
    fn menu_shows_shortcuts_and_separators() {
        let fx = five();
        let cmds = fx.draw();
        find_text(&cmds, "Ctrl+Alt+Enter");
        find_text(&cmds, "Ctrl+Shift+C");
        let seps = cmds
            .iter()
            .filter(|c| matches!(c, DrawCmd::Shape(s) if s.rect.h == 1.0))
            .count();
        assert_eq!(seps, 2);
    }

    #[test]
    fn menu_hits_skip_separators() {
        let fx = five();
        let cmds = fx.draw();
        let kill = find_text(&cmds, "Kill session");
        assert_eq!(hit_overlays(&fx.input(), on(kill)), Some(Hit::MenuItem(4)));
        let zoom = find_text(&cmds, "Zoom to tile");
        assert_eq!(hit_overlays(&fx.input(), on(zoom)), Some(Hit::MenuItem(2)));
    }

    #[test]
    fn the_menu_widens_for_a_long_label_and_stays_on_screen() {
        let mut fx = Fx::new();
        fx.hosts[0].name = "build-server-eu-west".into();
        fx.overlays.menu = Some(Menu {
            at: Vec2::new(1200.0, 100.0),
            items: vec![MenuItem::NewSessionOn(0), MenuItem::Copy],
            hover: None,
            selected: None,
        });
        let cmds = fx.draw();
        let s = "New session on build-server-eu-west";
        let t = find_text(&cmds, s);
        assert!(t.max_w.unwrap() >= est_w(s, 13.0), "{:?}", t.max_w);
        let r = menu_rect(&fx.input()).unwrap();
        assert!(r.x >= 0.0 && r.right() <= 1280.0, "{r:?}");
        // Short menus keep the standard width.
        assert_eq!(menu_rect(&five().input()).unwrap().w, MENU_W);
    }
}
