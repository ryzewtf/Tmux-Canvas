//! Everything on the canvas (frames, drag visuals, tiles, focus light) plus the screen-space
//! empty state, with their hit testing. Outputs `DrawCmd`s only.

use tc_types::{
    DrawCmd, HostView, Light, Rect, Rgba, SessionInfo, SessionKey, Shape, ShapeKind, TextRun, Vec2,
};

use crate::input::{Hit, UiInput};
use crate::{chrome, empty, frames, links, subs};

pub(crate) const CLEAR: Rgba = Rgba([0.0; 4]);
/// The focus light's opacity: a translucent rainbow (user, 2026-12-11).
pub(crate) const FOCUS_LIGHT_OPACITY: f32 = 0.6;

pub fn build_world(i: &UiInput, out: &mut Vec<DrawCmd>) {
    out.push(DrawCmd::Background {
        trail: i.overlays.trail.clone(),
        sky: i.overlays.sky.clone(),
    });
    for (h, r) in i.frames {
        frames::build(i, *h, *r, out);
    }
    build_drag(i, out);
    for (k, r) in tile_order(i) {
        chrome::build(i, k, r, out);
    }
    links::build_links(i, out);
    if let Some(fl) = i.focus_light {
        let w = 1.5 * px(i);
        out.push(DrawCmd::Shape(Shape {
            rect: chrome::outer_rect(i, fl.rect),
            radius: 8.0,
            fill: CLEAR,
            border: CLEAR,
            border_w: w,
            light: Some(Light {
                phase: fl.phase,
                color: Rgba::hex(0xFFFFFF).alpha(FOCUS_LIGHT_OPACITY),
                width: w,
            }),
            kind: ShapeKind::RoundRect,
        }));
    }
    links::build_arrivals(i, out);
    subs::build_popover(i, out);
}

/// p = screen (logical px)
pub fn hit_world(i: &UiInput, p: Vec2) -> Hit {
    let wp = i.camera.to_world(p, i.viewport);
    tile_order(i)
        .into_iter()
        .rev()
        .find_map(|(k, r)| chrome::hit(i, k, r, wp))
        .or_else(|| {
            i.frames
                .iter()
                .find_map(|(h, r)| frames::hit(i, *h, *r, wp))
        })
        .unwrap_or(Hit::Canvas)
}

/// The empty state.
pub fn build_screen(i: &UiInput, out: &mut Vec<DrawCmd>) {
    empty::build(i, out);
}

/// Snap cells while dragging (§5.7), the magnet target and the marquee.
fn build_drag(i: &UiInput, out: &mut Vec<DrawCmd>) {
    let Some(d) = i.drag else { return };
    let (t, w) = (i.theme, px(i));
    if let Some(h) = d.slots_for {
        for (n, r) in i.slots.get(&h).into_iter().flatten().enumerate() {
            if d.magnet != Some((h, n)) {
                out.push(shape(*r, 8.0, CLEAR, t.line.alpha(0.6), w));
            }
        }
    }
    if let Some(r) = d.magnet.and_then(|(h, n)| i.slots.get(&h)?.get(n)) {
        out.push(shape(*r, 8.0, CLEAR, t.text.alpha(0.35), w));
    }
    if let Some(m) = d.marquee {
        out.push(shape(m, 0.0, t.text.alpha(0.06), t.text.alpha(0.4), w));
    }
}

/// Draw order: grid tiles, then free tiles on top; each group sorted by key so it's stable.
pub(crate) fn tile_order<'a>(i: &UiInput<'a>) -> Vec<(&'a SessionKey, Rect)> {
    // shortcut: UiInput has no free-tile set, so "free" = not inside its own host's frame;
    // add one to UiInput if a free tile parked inside its frame must draw over grid tiles.
    let free = |k: &SessionKey, r: &Rect| {
        !i.frames.iter().any(|(h, f)| {
            *h == k.host
                && f.x <= r.x
                && f.y <= r.y
                && r.right() <= f.right()
                && r.bottom() <= f.bottom()
        })
    };
    let mut v: Vec<_> = i.tiles.iter().map(|(k, r)| (k, *r)).collect();
    v.sort_by_cached_key(|(k, r)| (free(k, r), (*k).clone()));
    v
}

/// One screen px in world units.
pub(crate) fn px(i: &UiInput) -> f32 {
    1.0 / i.camera.zoom
}

pub(crate) fn host<'a>(i: &UiInput<'a>, h: usize) -> Option<&'a HostView> {
    i.hosts.iter().find(|v| v.id == h)
}

/// None for tiles with no listed session (e.g. a login tile).
pub(crate) fn session<'a>(i: &UiInput<'a>, k: &SessionKey) -> Option<&'a SessionInfo> {
    host(i, k.host)?.sessions.iter().find(|s| s.key == *k)
}

/// East Asian wide/fullwidth chars and emoji: about one em wide.
fn is_wide(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
    )
}

/// Inter SemiBold advance widths of ' '..='~', in 1/2048 em (from the bundled font). The
/// widest UI weight, so an estimate is never short for 400, 500 or 600 text and nothing gets
/// "…" that fits.
const ASCII_W: [u16; 95] = [
    516, 658, 1071, 1318, 1332, 2057, 1357, 667, 764, 764, 1105, 1378, 653, 953, 653, 776, 1351,
    866, 1276, 1303, 1364, 1254, 1310, 1180, 1311, 1310, 653, 674, 1378, 1378, 1378, 1113, 2046,
    1490, 1350, 1509, 1479, 1240, 1204, 1534, 1527, 567, 1187, 1440, 1158, 1889, 1555, 1574, 1321,
    1583, 1336, 1332, 1352, 1507, 1490, 2089, 1474, 1461, 1336, 764, 776, 764, 986, 961, 719, 1176,
    1278, 1193, 1278, 1211, 796, 1281, 1254, 536, 536, 1166, 536, 1844, 1253, 1247, 1278, 1278,
    813, 1125, 723, 1254, 1202, 1719, 1165, 1205, 1159, 931, 735, 931, 1378,
];

/// Text width from Inter's real advances (kerning ignored); other characters 0.6 em, or 1 em
/// when double-width.
// shortcut: no kerning or font fallback; measure via glyphon if a layout ever needs exact widths
pub(crate) fn est_w(s: &str, size: f32) -> f32 {
    s.chars()
        .map(|c| match c {
            ' '..='~' => ASCII_W[c as usize - 0x20] as f32 / 2048.0,
            c if is_wide(c) => 1.0,
            _ => 0.6,
        })
        .sum::<f32>()
        * size
}

/// Top of a text line of `size` centered in a band (line box = 1.2 × size).
pub(crate) fn mid_y(top: f32, band: f32, size: f32) -> f32 {
    top + (band - 1.2 * size) / 2.0
}

pub(crate) fn shape(rect: Rect, radius: f32, fill: Rgba, border: Rgba, border_w: f32) -> DrawCmd {
    DrawCmd::Shape(Shape {
        rect,
        radius,
        fill,
        border,
        border_w,
        light: None,
        kind: ShapeKind::RoundRect,
    })
}

pub(crate) fn text(
    pos: Vec2,
    s: &str,
    size: f32,
    weight: u16,
    color: Rgba,
    max_w: Option<f32>,
) -> DrawCmd {
    DrawCmd::Text(TextRun {
        pos,
        text: s.to_string(),
        size,
        weight,
        color,
        max_w,
        mono: false,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::{HashMap, HashSet};

    use tc_layout::{FRAME_HEADER, FrameInput, layout};
    use tc_types::*;

    use super::*;
    use crate::input::*;

    const DEV: HostId = 0;
    const WEB: HostId = 1;

    pub(crate) fn key(n: u32) -> SessionKey {
        SessionKey {
            host: DEV,
            id: format!("${n}"),
        }
    }

    pub(crate) fn win(n: u32, name: &str, active: bool) -> WindowInfo {
        WindowInfo {
            id: format!("@{n}"),
            index: n,
            name: name.into(),
            active,
            cols: 200,
            rows: 50,
        }
    }

    pub(crate) fn sess(n: u32, name: &str, status: AgentStatus) -> SessionInfo {
        SessionInfo {
            key: key(n),
            name: name.into(),
            cols: 200,
            rows: 50,
            windows: vec![win(1, "zsh", true), win(2, "claude", false)],
            active_pane: "%1".into(),
            command: "claude".into(),
            status,
            task: "fix the parser".into(),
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

    pub(crate) struct Fx {
        pub(crate) theme: Theme,
        pub(crate) hosts: Vec<HostView>,
        pub(crate) frames: Vec<(HostId, Rect)>,
        pub(crate) tiles: HashMap<SessionKey, Rect>,
        pub(crate) slots: HashMap<HostId, Vec<Rect>>,
        pub(crate) order: HashMap<HostId, Vec<String>>,
        pub(crate) free: HashMap<SessionKey, Vec2>,
        pub(crate) last_lines: HashMap<SessionKey, Vec<String>>,
        pub(crate) choices: HashMap<SessionKey, Vec<String>>,
        pub(crate) drafts: HashMap<SessionKey, Draft>,
        pub(crate) selection: HashSet<SessionKey>,
        pub(crate) hover: Hit,
        pub(crate) anim: HashMap<SessionKey, TileAnim>,
        pub(crate) overlays: Overlays,
        pub(crate) camera: Camera,
        pub(crate) hooks: HashMap<HostId, HookState>,
        pub(crate) fullscreen: Option<SessionKey>,
        pub(crate) fs_exit: bool,
        pub(crate) hidden: HashSet<SessionKey>,
        pub(crate) host_since: HashMap<HostId, u64>,
        pub(crate) links: Vec<(SessionKey, SessionKey)>,
        pub(crate) flights: Vec<Flight>,
    }

    impl Fx {
        /// devbox Online (api Asking, build Working, chore Done), web Offline; laid out by
        /// tc_layout, camera centered on everything at zoom 1.
        pub(crate) fn new() -> Fx {
            let hosts = vec![
                HostView {
                    id: DEV,
                    name: "devbox".into(),
                    state: HostState::Online,
                    sessions: vec![
                        sess(1, "api", AgentStatus::Asking),
                        sess(2, "build", AgentStatus::Working),
                        sess(3, "chore", AgentStatus::Done),
                    ],
                    usage: Vec::new(),
                },
                HostView {
                    id: WEB,
                    name: "web".into(),
                    state: HostState::Offline {
                        error: "Connection timed out".into(),
                    },
                    sessions: vec![],
                    usage: Vec::new(),
                },
            ];
            let out = layout(
                &[
                    FrameInput {
                        host: DEV,
                        tiles: (1..=3).map(|n| (key(n), 1.0)).collect(),
                        header_extra: 0.0,
                        gaps: Default::default(),
                    },
                    FrameInput {
                        host: WEB,
                        tiles: vec![],
                        header_extra: 0.0,
                        gaps: Default::default(),
                    },
                ],
                &[],
                1.0,
            );
            let bounds = out
                .frames
                .iter()
                .map(|(_, r)| *r)
                .reduce(|a, b| a.union(&b))
                .unwrap();
            Fx {
                theme: Theme::default(),
                hosts,
                frames: out.frames,
                tiles: out.tiles,
                slots: out.slots,
                order: HashMap::new(),
                free: HashMap::new(),
                last_lines: HashMap::from([(key(1), vec!["$ cargo test".to_string()])]),
                choices: HashMap::new(),
                drafts: HashMap::new(),
                selection: HashSet::new(),
                hover: Hit::None,
                anim: HashMap::new(),
                overlays: Overlays::default(),
                camera: Camera {
                    center: bounds.center(),
                    zoom: 1.0,
                },
                hooks: HashMap::new(),
                fullscreen: None,
                fs_exit: false,
                hidden: HashSet::new(),
                host_since: HashMap::new(),
                links: Vec::new(),
                flights: Vec::new(),
            }
        }

        pub(crate) fn input(&self) -> UiInput<'_> {
            UiInput {
                theme: &self.theme,
                camera: self.camera,
                viewport: Vec2::new(1600.0, 1000.0),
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
                cell_aspect: 0.5,
                tile_cols: 80,
                focus: None,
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
                links: &self.links,
                flights: &self.flights,
            }
        }
    }

    fn world(i: &UiInput) -> Vec<DrawCmd> {
        let mut out = Vec::new();
        build_world(i, &mut out);
        out
    }

    fn screen(i: &UiInput) -> Vec<DrawCmd> {
        let mut out = Vec::new();
        build_screen(i, &mut out);
        out
    }

    fn shapes(out: &[DrawCmd]) -> impl Iterator<Item = &Shape> {
        out.iter().filter_map(|c| match c {
            DrawCmd::Shape(s) => Some(s),
            _ => None,
        })
    }

    pub(crate) fn texts(out: &[DrawCmd]) -> impl Iterator<Item = &TextRun> {
        out.iter().filter_map(|c| match c {
            DrawCmd::Text(t) => Some(t),
            _ => None,
        })
    }

    fn inside(r: &Rect, o: &Rect) -> bool {
        r.x >= o.x && r.y >= o.y && r.right() <= o.right() && r.bottom() <= o.bottom()
    }

    /// The world point `w` as a screen point for `hit_world`.
    fn scr(i: &UiInput, w: Vec2) -> Vec2 {
        i.camera.to_screen(w, i.viewport)
    }

    #[test]
    fn est_w_is_never_short_of_the_real_inter_width() {
        // (text, px, real width measured from the bundled Inter: SemiBold, Medium or Regular)
        for (s, px, real) in [
            ("perm", 13.0, 32.7),      // SemiBold: was cut to "pe…"
            ("fakebox", 14.0, 55.0),   // SemiBold
            ("mmmm", 14.0, 50.4),      // SemiBold
            ("Check now", 13.0, 69.7), // Medium
            ("Connect", 13.0, 52.6),   // Medium
        ] {
            let e = est_w(s, px);
            assert!(e >= real - 0.05, "{s}: est {e} < real {real}");
            // ...and not wildly over, so layouts stay tight.
            assert!(e <= real * 1.12, "{s}: est {e} vs real {real}");
        }
    }

    #[test]
    fn wide_chars_measure_wider() {
        assert_eq!(est_w("界", 10.0), 10.0);
        let a = est_w("a", 10.0);
        assert!(a > 5.0 && a < 6.0, "{a}");
        assert_eq!(est_w("한", 10.0), 10.0);
        assert_eq!(est_w("ア", 10.0), 10.0); // fullwidth form
        assert_eq!(est_w("🚀", 10.0), 10.0);
        assert_eq!(est_w("a界", 10.0), a + 10.0);
    }

    /// The title bar's texts (12 px) inside tile `n`.
    fn title_texts(out: &[DrawCmd], r: Rect) -> Vec<String> {
        texts(out)
            .filter(|t| {
                t.size == 12.0 && t.pos.y < r.y + 28.0 && t.pos.x >= r.x && t.pos.x < r.right()
            })
            .map(|t| t.text.clone())
            .collect()
    }

    #[test]
    fn the_background_carries_the_cursor_trail() {
        let mut fx = Fx::new();
        let w = TrailPoint {
            pos: Vec2::new(40.0, 50.0),
            life: 0.5,
            width: 20.0,
            start: true,
        };
        fx.overlays.trail = vec![w];
        let out = world(&fx.input());
        assert!(
            matches!(&out[0], DrawCmd::Background { trail, .. } if trail == &vec![w]),
            "{:?}",
            out[0]
        );
    }

    #[test]
    fn the_background_carries_the_sky() {
        let mut fx = Fx::new();
        fx.overlays.sky.bars[3] = 0.5;
        fx.overlays.sky.bass = 0.25;
        let out = world(&fx.input());
        assert!(
            matches!(&out[0], DrawCmd::Background { sky, .. } if *sky == fx.overlays.sky),
            "{:?}",
            out[0]
        );
    }

    #[test]
    fn chrome_scales_up_a_little_when_zoomed_out() {
        use crate::chrome::chrome_scale;
        assert_eq!(chrome_scale(1.0), 1.0);
        assert_eq!(chrome_scale(2.5), 1.0, "never smaller when zoomed in");
        let s = chrome_scale(0.3);
        assert!(s > 1.3 && s < 1.5, "{s}");
        assert_eq!(chrome_scale(0.01), 1.5, "capped");
    }

    #[test]
    fn zoomed_out_title_bar_grows_upward_with_bigger_chrome() {
        let fx = Fx::new();
        let mut i = fx.input();
        let r = fx.tiles[&key(1)];
        let name_at = |i: &UiInput| {
            // The title bar's name: the topmost "api" (the card's texts sit below it).
            texts(&world(i))
                .filter(|t| t.text == "api")
                .min_by(|a, b| a.pos.y.total_cmp(&b.pos.y))
                .cloned()
                .unwrap()
        };
        let near = name_at(&i);
        assert_eq!(near.size, 12.0);
        i.camera.zoom = 0.3;
        let f = crate::chrome::chrome_scale(0.3);
        let far = name_at(&i);
        assert!(
            (far.size - (12.0 * f).max(11.0 / 0.3)).abs() < 1e-3,
            "text scales, never below 11 screen px: {}",
            far.size
        );
        // The bar grows upward, out of the tile's top: the content below never moves.
        let up = tc_layout::TITLE_H * (f - 1.0);
        let above = Vec2::new(r.x + 4.0, r.y - up * 0.5);
        assert_eq!(hit_world(&i, scr(&i, above)), Hit::Title(key(1)));
        i.camera.zoom = 1.0;
        assert_ne!(
            hit_world(&i, scr(&i, above)),
            Hit::Title(key(1)),
            "zoomed in: no extension"
        );
        // It stays inside the gap above, clear of the tile over it.
        assert!(up < tc_layout::TILE_GAP, "{up}");
        // The focus light rings the taller tile.
        let mut i = fx.input();
        i.camera.zoom = 0.3;
        i.focus_light = Some(FocusLight {
            rect: r,
            phase: 0.0,
        });
        let out = world(&i);
        let lit = shapes(&out).find(|s| s.light.is_some()).unwrap();
        assert!(
            (lit.rect.y - (r.y - up)).abs() < 1e-3 && (lit.rect.bottom() - r.bottom()).abs() < 1e-3
        );
    }

    #[test]
    fn links_draw_above_tiles() {
        let mut fx = Fx::new();
        fx.links = vec![(key(1), key(2))];
        fx.flights = vec![Flight {
            from: key(1),
            to: key(2),
            age: 1.0,
        }];
        let mut i = fx.input();
        i.focus_light = Some(FocusLight {
            rect: fx.tiles[&key(3)],
            phase: 0.0,
        });
        let out = world(&i);
        // Background, frames, then every tile's chrome: the links come right after.
        let mut pre = Vec::new();
        for (h, r) in i.frames {
            frames::build(&i, *h, *r, &mut pre);
        }
        let n_frames = pre.len();
        for (k, r) in tile_order(&i) {
            chrome::build(&i, k, r, &mut pre);
        }
        assert!(pre.len() > n_frames);
        let is_link = |c: &DrawCmd| matches!(c, DrawCmd::Shape(s) if matches!(s.kind, ShapeKind::Capsule { .. }));
        let first = out.iter().position(is_link).expect("a link");
        let last = out.iter().rposition(is_link).unwrap();
        let light = out
            .iter()
            .position(|c| matches!(c, DrawCmd::Shape(s) if s.light.is_some()))
            .unwrap();
        assert_eq!(first, 1 + pre.len(), "right after the last tile's chrome");
        assert!(last < light, "bulges before the focus light");
    }

    #[test]
    fn a_one_window_session_shows_one_name() {
        let mut fx = Fx::new();
        let s = &mut fx.hosts[0].sessions[0];
        s.name = "0".into();
        s.windows = vec![win(0, "claude", true)];
        let out = world(&fx.input());
        let r = fx.tiles[&key(1)];
        let ts = title_texts(&out, r);
        assert_eq!(
            ts.iter().filter(|t| t.contains("claude")).count(),
            1,
            "{ts:?}"
        );
        assert!(!ts.iter().any(|t| t == "0" || t.contains("0:")), "{ts:?}");
    }

    #[test]
    fn a_many_window_session_keeps_its_tabs() {
        let fx = Fx::new();
        let out = world(&fx.input());
        let ts = title_texts(&out, fx.tiles[&key(1)]);
        assert!(
            ts.contains(&"1:zsh".to_string()) && ts.contains(&"2:claude".to_string()),
            "{ts:?}"
        );
    }

    #[test]
    fn tile_border_stays_neutral_for_every_status() {
        let fx = Fx::new();
        let out = world(&fx.input());
        for n in 1..=3 {
            let r = fx.tiles[&key(n)];
            let edges: Vec<&Shape> = shapes(&out)
                .filter(|s| s.rect == r && s.border_w > 0.0 && s.light.is_none())
                .collect();
            assert!(!edges.is_empty(), "tile {n} has a border");
            assert!(edges.iter().all(|s| s.border == fx.theme.line), "tile {n}");
        }
    }

    #[test]
    fn done_check_is_bare_and_selection_check_is_boxed() {
        let mut fx = Fx::new();
        fx.selection.insert(key(3));
        fx.anim.insert(
            key(3),
            TileAnim {
                selected_at: Some(0.0),
                ..TileAnim::default()
            },
        );
        let mut i = fx.input();
        i.now = 1.0;
        i.camera.zoom = 1.25; // 10 px cells: terminals only, no card crossfade (lod 5→10 px)
        let out = world(&i);
        let r = fx.tiles[&key(3)];
        let checks = |boxed: bool| -> Vec<&Shape> {
            shapes(&out)
                .filter(|s| {
                    inside(&s.rect, &r)
                        && matches!(s.kind, ShapeKind::Check { boxed: b, progress } if b == boxed && progress == 1.0)
                })
                .collect()
        };
        let (bare, boxed) = (checks(false), checks(true));
        assert_eq!((bare.len(), boxed.len()), (1, 1));
        let name = texts(&out)
            .find(|t| t.text == "chore" && t.size == 12.0)
            .unwrap();
        // Neutral bar: the done check is the status pill's glyph, right of the name and
        // left of the selection check.
        assert!(name.pos.x < bare[0].rect.x && bare[0].rect.right() <= boxed[0].rect.x);
        assert_eq!(
            bare[0].border, fx.theme.done,
            "a quiet pill draws its glyph in the status colour"
        );
    }

    #[test]
    fn card_replaces_text_when_zoomed_out() {
        let fx = Fx::new();
        let mut i = fx.input();
        // The card's name sits below the title bar (whose name is "api" too).
        let below = fx.tiles[&key(1)].y + tc_layout::TITLE_H;
        let card_name =
            |out: &[DrawCmd]| texts(out).any(|t| t.text.starts_with("api") && t.pos.y > below);
        let term = |out: &[DrawCmd]| -> Vec<f32> {
            out.iter()
                .filter_map(|c| match c {
                    DrawCmd::Terminal { key: k, alpha, .. } if *k == key(1) => Some(*alpha),
                    _ => None,
                })
                .collect()
        };
        // The card judges an 80-column grid: 400 / 20 rows = 20 world units per line, so
        // zoom 0.25 -> 5 px, 0.55 -> 11 px (whatever this tile's own 200x50 grid).
        i.camera.zoom = 0.25;
        let out = world(&i);
        assert!(term(&out).iter().all(|a| *a <= 0.0));
        assert!(card_name(&out));
        // an agent's card shows its task, not its screen (see card.rs)
        assert!(texts(&out).any(|t| t.text == "fix the parser"));
        assert!(!texts(&out).any(|t| t.text == "$ cargo test"));
        i.camera.zoom = 0.55;
        let out = world(&i);
        assert_eq!(term(&out), vec![1.0]);
        assert!(!card_name(&out));
    }

    #[test]
    fn focus_light_drawn_once_with_phase() {
        let fx = Fx::new();
        let mut i = fx.input();
        assert_eq!(shapes(&world(&i)).filter(|s| s.light.is_some()).count(), 0);
        i.focus_light = Some(FocusLight {
            rect: fx.tiles[&key(2)],
            phase: 0.3,
        });
        let out = world(&i);
        let lit: Vec<_> = shapes(&out).filter(|s| s.light.is_some()).collect();
        assert_eq!(lit.len(), 1);
        assert_eq!(lit[0].light.as_ref().unwrap().phase, 0.3);
        assert_eq!(
            lit[0].light.as_ref().unwrap().color.0[3],
            FOCUS_LIGHT_OPACITY,
            "translucent"
        );
        assert_eq!(lit[0].rect, fx.tiles[&key(2)]);
    }

    #[test]
    fn hover_buttons_and_reset_only_when_custom() {
        let mut fx = Fx::new();
        let buttons = |fx: &Fx| -> Vec<Rect> {
            shapes(&world(&fx.input()))
                .filter(|s| s.rect.w == 16.0 && s.rect.h == 16.0)
                .map(|s| s.rect)
                .collect()
        };
        assert_eq!(buttons(&fx).len(), 0);
        fx.hover = Hit::Title(key(1));
        let b = buttons(&fx);
        assert_eq!(b.len(), 2);
        let close = b
            .iter()
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap()
            .center();
        assert_eq!(
            hit_world(&fx.input(), scr(&fx.input(), close)),
            Hit::Button(key(1), TileButton::Close)
        );
        fx.anim.insert(
            key(1),
            TileAnim {
                custom_size: true,
                ..TileAnim::default()
            },
        );
        assert_eq!(buttons(&fx).len(), 3);
    }

    #[test]
    fn offline_frame_copy_and_retry_hit() {
        let fx = Fx::new();
        let i = fx.input();
        let out = world(&i);
        assert!(texts(&out).any(|t| t.text.contains("offline")));
        let retry = texts(&out).find(|t| t.text == "Retry").unwrap();
        let p = Vec2::new(retry.pos.x + 4.0, retry.pos.y + retry.size * 0.6);
        let btn = shapes(&out)
            .find(|s| s.rect.contains(p) && s.rect.h < 40.0)
            .unwrap();
        assert_eq!(
            hit_world(&i, scr(&i, btn.rect.center())),
            Hit::FrameAction(WEB)
        );
    }

    /// The frame button labelled `label` and the hit at its centre.
    fn frame_button(i: &UiInput, label: &str) -> Option<Hit> {
        let out = world(i);
        let t = texts(&out).find(|t| t.text == label)?;
        let p = Vec2::new(t.pos.x + 4.0, t.pos.y + t.size * 0.6);
        let btn = shapes(&out).find(|s| s.rect.contains(p) && s.rect.h < 40.0)?;
        Some(hit_world(i, scr(i, btn.rect.center())))
    }

    #[test]
    fn online_host_without_hook_offers_install() {
        let mut fx = Fx::new();
        fx.hooks = HashMap::from([(DEV, HookState::Missing)]);
        let i = fx.input();
        assert_eq!(
            frame_button(&i, "Install status hook"),
            Some(Hit::FrameAction(DEV))
        );
    }

    #[test]
    fn outdated_hook_offers_update() {
        let mut fx = Fx::new();
        fx.hooks = HashMap::from([(DEV, HookState::Outdated)]);
        let i = fx.input();
        assert_eq!(
            frame_button(&i, "Update status hook"),
            Some(Hit::FrameAction(DEV))
        );
        assert_eq!(frame_button(&i, "Install status hook"), None);
    }

    #[test]
    fn current_hook_shows_no_button() {
        for hooks in [HashMap::from([(DEV, HookState::Current)]), HashMap::new()] {
            let mut fx = Fx::new();
            fx.hooks = hooks;
            let i = fx.input();
            let r = fx.frames.iter().find(|(h, _)| *h == DEV).unwrap().1;
            let mut x = r.x;
            while x < r.right() {
                for y in [r.y + 10.0, r.y + 20.0, r.y + 30.0] {
                    let h = hit_world(&i, scr(&i, Vec2::new(x, y)));
                    assert_ne!(h, Hit::FrameAction(DEV), "at {x},{y}");
                }
                x += 2.0;
            }
            let out = world(&i);
            assert!(!texts(&out).any(|t| t.text.ends_with("status hook")));
        }
    }

    #[test]
    fn too_old_note_copy() {
        let mut fx = Fx::new();
        fx.hosts[0].state = HostState::TooOld {
            found: "3.0".into(),
        };
        let out = world(&fx.input());
        assert!(texts(&out).any(|t| t.text == "tmux 3.2 or newer is needed on devbox (found 3.0)"));
    }

    #[test]
    fn empty_state_copy() {
        let mut fx = Fx::new();
        fx.frames.clear();
        fx.tiles.clear();
        let i = fx.input();
        let out = screen(&i);
        assert!(texts(&out).any(|t| t.text == "No tmux sessions found."));
        assert!(texts(&out).any(|t| t.text == "Ctrl+Alt+N"), "kbd chip");
        fx.hosts[1].state = HostState::Probing;
        let out = screen(&fx.input());
        assert!(texts(&out).any(|t| t.text == "Looking for tmux sessions…"));
    }

    #[test]
    fn hit_title_parts() {
        let fx = Fx::new();
        let mut i = fx.input();
        let out = world(&i);
        let r = fx.tiles[&key(1)];
        let hit = |i: &UiInput, w: Vec2| hit_world(i, scr(i, w));
        let name = texts(&out)
            .find(|t| t.text == "api" && t.size == 12.0)
            .unwrap();
        assert_eq!(
            hit(&i, Vec2::new(name.pos.x + 4.0, r.y + 14.0)),
            Hit::Name(key(1))
        );
        assert_eq!(
            hit(&i, Vec2::new(r.x + 3.0, r.y + 14.0)),
            Hit::Title(key(1))
        );
        let tab = texts(&out)
            .find(|t| t.text == "1:zsh" && inside(&Rect::new(t.pos.x, t.pos.y, 1.0, 1.0), &r))
            .unwrap();
        assert_eq!(
            hit(&i, Vec2::new(tab.pos.x + 4.0, r.y + 14.0)),
            Hit::Tab(key(1), "@1".into())
        );
        assert!(matches!(hit(&i, r.center()), Hit::Terminal(k, _) if k == key(1)));
        assert_eq!(
            hit(&i, Vec2::new(r.right() - 3.0, r.bottom() - 3.0)),
            Hit::Resize(key(1))
        );
        let f = fx.frames[0].1;
        assert_eq!(
            hit(&i, Vec2::new(f.x + 5.0, f.y + FRAME_HEADER + 50.0)),
            Hit::Canvas
        );
        assert_eq!(
            hit(&i, Vec2::new(f.x + 30.0, f.y + 20.0)),
            Hit::FrameHeader(DEV)
        );
        assert_eq!(hit(&i, Vec2::new(f.right() + 50.0, f.y)), Hit::Canvas);
        i.camera.zoom = 0.25;
        assert_eq!(hit(&i, r.center()), Hit::Card(key(1)));
    }

    #[test]
    fn long_names_truncate() {
        let mut fx = Fx::new();
        let long = "a very long session name that goes on and on and on and on for ever and ever";
        fx.hosts[0].sessions[0].name = long.into();
        let out = world(&fx.input());
        let r = fx.tiles[&key(1)];
        let run = texts(&out)
            .find(|t| t.text == long && t.size == 12.0)
            .unwrap();
        assert!(run.max_w.is_some_and(|m| m < r.w && m < est_w(long, 12.0)));
    }
}
