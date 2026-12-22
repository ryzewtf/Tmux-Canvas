//! Screen-space overlays: dock, "?" button, login banners, rename field, toasts, menu,
//! pickers, dialog.

use tc_types::{DrawCmd, Rect, Rgba, Vec2};

use crate::input::{Hit, UiInput};
// Re-exported for the overlay modules that import them from here.
pub(crate) use crate::world::{est_w, shape, text};
use crate::{dialog, dock, help, jump, login, menu, toasts};

/// Order: dock, "?" button, login banners, rename field, typing badge, toasts, menu,
/// pickers, dialog, shortcuts (scrim).
pub fn build_overlays(i: &UiInput, out: &mut Vec<DrawCmd>) {
    dock::build(i, out);
    help::build_button(i, out);
    login::build(i, out);
    build_rename(i, out);
    jump::build_badge(i, out);
    toasts::build(i, out);
    menu::build(i, out);
    dialog::build_picker(i, out);
    dialog::build(i, out);
    help::build(i, out);
}

/// Full screen keeps toasts and the modals (picker, dialog, shortcuts), not the dock,
/// rename field or menu.
pub fn build_fullscreen_overlays(i: &UiInput, out: &mut Vec<DrawCmd>) {
    toasts::build(i, out);
    dialog::build_picker(i, out);
    dialog::build(i, out);
    help::build(i, out);
}

pub fn hit_fullscreen_overlays(i: &UiInput, p: Vec2) -> Option<Hit> {
    help::hit(i, p)
        .or_else(|| dialog::hit(i, p))
        .or_else(|| dialog::hit_picker(i, p))
        .or_else(|| toasts::hit(i, p))
}

/// Reverse order; dialog/picker are modal: any point -> Some(_).
pub fn hit_overlays(i: &UiInput, p: Vec2) -> Option<Hit> {
    help::hit(i, p)
        .or_else(|| dialog::hit(i, p))
        .or_else(|| dialog::hit_picker(i, p))
        .or_else(|| menu::hit(i, p))
        .or_else(|| toasts::hit(i, p))
        .or_else(|| {
            jump::badge_rect(i)
                .filter(|r| r.contains(p))
                .map(|_| Hit::None)
        })
        .or_else(|| login::hit(i, p))
        .or_else(|| help::hit_button(i, p))
        .or_else(|| dock::hit(i, p))
}

fn build_rename(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let Some(r) = &i.overlays.rename else { return };
    let Some(tile) = i.tiles.get(&r.key) else {
        return;
    };
    let t = i.theme;
    let s = i.camera.rect_to_screen(*tile, i.viewport);
    // Over the name, centred on the title bar (which grows when zoomed out).
    let n = i
        .camera
        .rect_to_screen(crate::chrome::name_rect(i, &r.key, *tile), i.viewport);
    // Fits the tile when zoomed out, but never narrower than 80 px.
    let w = (s.right() - n.x).clamp(80.0, 220.0);
    // Text starts at f.x + 8, exactly where the title bar draws the name.
    let f = Rect::new(n.x - 8.0, n.y + n.h * 0.5 - 12.0, w, 24.0);
    out.push(shape(f, 4.0, t.void, t.text.alpha(0.5), 1.0));
    out.push(text(
        Vec2::new(f.x + 8.0, f.y + 12.0 - 12.0 * 0.6),
        &r.text,
        12.0,
        500,
        t.text,
        Some(f.w - 16.0),
    ));
    if i.reduce_motion || i.now.rem_euclid(1.0) < 0.5 {
        let before: String = r.text.chars().take(r.cursor).collect();
        let x = (f.x + 8.0 + est_w(&before, 12.0)).min(f.right() - 8.0);
        out.push(shape(
            Rect::new(x, f.y + 5.0, 1.0, 14.0),
            0.0,
            t.text,
            Rgba::default(),
            0.0,
        ));
    }
    if let Some(e) = &r.error {
        out.push(text(
            Vec2::new(f.x, f.bottom() + 4.0),
            e,
            12.0,
            400,
            t.error,
            None,
        ));
    }
}

/// Text vertically centered on `cy` (line box = 1.2 × size).
pub(crate) fn text_mid(
    x: f32,
    cy: f32,
    s: &str,
    size: f32,
    weight: u16,
    color: Rgba,
    max_w: Option<f32>,
) -> DrawCmd {
    text(Vec2::new(x, cy - size * 0.6), s, size, weight, color, max_w)
}

/// Scrim plus a centered `surface` card of `w × h`; returns the card.
pub(crate) fn modal_card(i: &UiInput, out: &mut Vec<DrawCmd>, w: f32, h: f32) -> Rect {
    let t = i.theme;
    let vp = i.viewport;
    out.push(shape(
        Rect::new(0.0, 0.0, vp.x, vp.y),
        0.0,
        t.void.alpha(0.6),
        Rgba::default(),
        0.0,
    ));
    let card = modal_rect(i, w, h);
    out.push(shape(card, 12.0, t.surface, t.line, 1.0));
    card
}

pub(crate) fn modal_rect(i: &UiInput, w: f32, h: f32) -> Rect {
    Rect::new((i.viewport.x - w) * 0.5, (i.viewport.y - h) * 0.5, w, h)
}

#[cfg(test)]
pub(crate) mod fixture {
    use std::collections::{HashMap, HashSet};

    use tc_types::*;

    use crate::input::*;

    pub fn k(n: u32) -> SessionKey {
        SessionKey {
            host: 1,
            id: format!("${n}"),
        }
    }

    fn sess(key: SessionKey, name: &str, status: AgentStatus) -> SessionInfo {
        SessionInfo {
            key,
            name: name.into(),
            cols: 80,
            rows: 24,
            windows: vec![],
            active_pane: "%1".into(),
            command: "claude".into(),
            status,
            task: String::new(),
            since: Some(100),
            last: String::new(),
            urgent_pane: String::new(),
            urgent_window: String::new(),
            path: String::new(),
            group: String::new(),
            agents: 0,
            alternate: false,
            tool: String::new(),
            desc: String::new(),
            questions: Vec::new(),
            subs: Vec::new(),
            peer_socks: Vec::new(),
            sized_elsewhere: false,
            recv: Vec::new(),
            note: None,
        }
    }

    fn host(id: HostId, name: &str, state: HostState, sessions: Vec<SessionInfo>) -> HostView {
        HostView {
            id,
            name: name.into(),
            state,
            sessions,
            usage: Vec::new(),
        }
    }

    /// localhost (Online, framed), devbox = 1 (Online, 3 sessions, framed),
    /// web (Offline, no frame), github (NoTmux).
    pub fn hosts() -> Vec<HostView> {
        let local = SessionKey {
            host: 0,
            id: "$9".into(),
        };
        vec![
            host(
                0,
                "localhost",
                HostState::Online,
                vec![sess(local, "notes", AgentStatus::None)],
            ),
            host(
                1,
                "devbox",
                HostState::Online,
                vec![
                    sess(k(1), "api", AgentStatus::Asking),
                    sess(k(2), "train", AgentStatus::Working),
                    sess(k(3), "web-ui", AgentStatus::Done),
                ],
            ),
            host(
                2,
                "web",
                HostState::Offline {
                    error: "timeout".into(),
                },
                vec![],
            ),
            host(3, "github", HostState::NoTmux, vec![]),
        ]
    }

    pub struct Fx {
        pub theme: Theme,
        pub hosts: Vec<HostView>,
        pub frames: Vec<(HostId, Rect)>,
        pub tiles: HashMap<SessionKey, Rect>,
        pub slots: HashMap<HostId, Vec<Rect>>,
        pub order: HashMap<HostId, Vec<String>>,
        pub free: HashMap<SessionKey, Vec2>,
        pub last_lines: HashMap<SessionKey, Vec<String>>,
        pub choices: HashMap<SessionKey, Vec<String>>,
        pub drafts: HashMap<SessionKey, Draft>,
        pub selection: HashSet<SessionKey>,
        pub hover: Hit,
        pub overlays: Overlays,
        pub anim: HashMap<SessionKey, TileAnim>,
        pub focus: Option<SessionKey>,
        pub hooks: HashMap<HostId, HookState>,
        pub fullscreen: Option<SessionKey>,
        pub fs_exit: bool,
        pub hidden: HashSet<SessionKey>,
        pub host_since: HashMap<HostId, u64>,
    }

    impl Fx {
        pub fn new() -> Fx {
            let mut tiles = HashMap::new();
            for n in 1..=3 {
                tiles.insert(k(n), Rect::new(n as f32 * 820.0, 0.0, 800.0, 520.0));
            }
            Fx {
                theme: Theme::default(),
                hosts: hosts(),
                frames: vec![
                    (0, Rect::new(-1000.0, 0.0, 900.0, 600.0)),
                    (1, Rect::new(0.0, 0.0, 2600.0, 600.0)),
                ],
                tiles,
                slots: HashMap::new(),
                order: HashMap::new(),
                free: HashMap::new(),
                last_lines: HashMap::new(),
                choices: HashMap::new(),
                drafts: HashMap::new(),
                selection: HashSet::new(),
                hover: Hit::None,
                overlays: Overlays::default(),
                anim: HashMap::new(),
                focus: None,
                hooks: HashMap::new(),
                fullscreen: None,
                fs_exit: false,
                hidden: HashSet::new(),
                host_since: HashMap::new(),
            }
        }

        pub fn input(&self) -> UiInput<'_> {
            UiInput {
                theme: &self.theme,
                camera: Camera::default(),
                viewport: Vec2::new(1280.0, 800.0),
                now: 0.0,
                unix_now: 400,
                utc_offset: 0,
                hosts: &self.hosts,
                frames: &self.frames,
                tiles: &self.tiles,
                slots: &self.slots,
                order: &self.order,
                free: &self.free,
                last_lines: &self.last_lines,
                choices: &self.choices,
                drafts: &self.drafts,
                cell_aspect: 2.0,
                tile_cols: 80,
                focus: self.focus.as_ref(),
                selection: &self.selection,
                hover: &self.hover,
                focus_light: None,
                drag: None,
                overlays: &self.overlays,
                reduce_motion: false,
                anim: &self.anim,
                hooks: &self.hooks,
                modifier_label: "Ctrl+Alt",
                fullscreen: self.fullscreen.as_ref(),
                fs_exit: self.fs_exit,
                hidden: &self.hidden,
                host_since: &self.host_since,
                typing_into: None,
                links: &[],
                flights: &[],
            }
        }

        pub fn draw(&self) -> Vec<DrawCmd> {
            let mut out = Vec::new();
            super::build_overlays(&self.input(), &mut out);
            out
        }
    }

    /// The single TextRun with exactly this text.
    pub fn find_text<'a>(cmds: &'a [DrawCmd], s: &str) -> &'a TextRun {
        let found: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                DrawCmd::Text(t) if t.text == s => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(found.len(), 1, "TextRun {s:?}");
        found[0]
    }

    /// A point just inside the text's first glyphs.
    pub fn on(t: &TextRun) -> Vec2 {
        Vec2::new(t.pos.x + 2.0, t.pos.y + t.size * 0.6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::RenameEdit;
    use fixture::{Fx, find_text, k};

    #[test]
    fn rename_text_aligns_with_title_name_at_every_zoom() {
        let mut fx = Fx::new();
        fx.overlays.rename = Some(RenameEdit {
            key: k(1),
            text: "x".into(),
            cursor: 0,
            error: None,
        });
        let tile = fx.tiles[&k(1)];
        for z in [0.5, 1.0, 2.0] {
            let mut i = fx.input();
            i.camera.zoom = z;
            let mut out = Vec::new();
            build_rename(&i, &mut out);
            let x = find_text(&out, "x").pos.x;
            // Where the title bar draws the name, at this zoom's chrome scale.
            let n = crate::chrome::name_rect(&i, &k(1), tile);
            let name_x = i.camera.rect_to_screen(n, i.viewport).x;
            assert!((x - name_x).abs() < 0.01, "zoom {z}: {x} vs {name_x}");
        }
    }
}
