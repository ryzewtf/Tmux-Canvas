//! Pointer events + hits → intents. A pure state machine: no I/O, no clocks.

use std::collections::{HashMap, HashSet};

use tc_layout::nearest_slot;
use tc_types::{Button, Camera, HostId, Mods, Rect, SessionKey, Vec2};

use crate::input::{CardAct, DragVisual, Hit, TileButton};

#[derive(Clone, Debug, PartialEq)]
pub enum PointerEv {
    /// `pos` = screen logical px; `clicks` 1..3.
    Down {
        pos: Vec2,
        button: Button,
        mods: Mods,
        hit: Hit,
        clicks: u8,
    },
    Move {
        pos: Vec2,
        mods: Mods,
    },
    Up {
        pos: Vec2,
        button: Button,
        mods: Mods,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PtrKind {
    Press,
    Drag,
    Release,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    Focus(SessionKey),
    ZoomToggle(SessionKey),
    StartRename(SessionKey),
    OpenCard(SessionKey),
    /// World top-left the dragged tile follows (reorder or free).
    DragTo {
        key: SessionKey,
        pos: Vec2,
    },
    /// New grid index in its host.
    Reorder {
        key: SessionKey,
        index: usize,
    },
    /// Becomes free at world top-left.
    BreakOut {
        key: SessionKey,
        pos: Vec2,
    },
    /// Rejoin grid at index (magnet spring).
    SnapBack {
        key: SessionKey,
        index: usize,
    },
    /// A dragged selection: each tile, as a free tile, at its world top-left.
    MoveGroup(Vec<(SessionKey, Vec2)>),
    EndDrag(SessionKey),
    /// Sorted.
    SetSelection(Vec<SessionKey>),
    /// Relative to gesture start.
    ScaleTiles {
        keys: Vec<SessionKey>,
        factor: f32,
    },
    /// Relative to gesture start.
    ScaleAll {
        factor: f32,
    },
    EndResize,
    /// Screen delta.
    Pan(Vec2),
    Button(SessionKey, TileButton),
    /// A filled card's button, on press.
    CardAct(SessionKey, CardAct),
    Tab(SessionKey, String),
    ToggleCheck(SessionKey),
    Terminal {
        key: SessionKey,
        kind: PtrKind,
        world: Vec2,
        button: Button,
        mods: Mods,
        clicks: u8,
    },
    OpenMenu {
        at: Vec2,
        hit: Hit,
    },
    /// Dock/toast/menu/dialog/picker/frame-action click.
    Overlay(Hit),
}

pub struct InteractCtx<'a> {
    pub camera: Camera,
    pub viewport: Vec2,
    pub tiles: &'a HashMap<SessionKey, Rect>,
    pub frames: &'a [(HostId, Rect)],
    pub slots: &'a HashMap<HostId, Vec<Rect>>,
    pub grid_index: &'a HashMap<SessionKey, usize>,
    pub selection: &'a HashSet<SessionKey>,
    pub app_mods: Mods,
}

// screen px [call]
pub const DRAG_START_PX: f32 = 4.0;
pub const BREAKOUT_PX: f32 = 64.0;
pub const REJOIN_PX: f32 = 32.0;
pub const SCALE_MIN: f32 = 0.25;
pub const SCALE_MAX: f32 = 4.0;

#[derive(Default)]
enum Gesture {
    #[default]
    Idle,
    /// Title/name pressed, not yet past `DRAG_START_PX`. `grab` = pointer world − tile top-left.
    Pending {
        key: SessionKey,
        start: Vec2,
        grab: Vec2,
    },
    Reorder {
        key: SessionKey,
        grab: Vec2,
        index: usize,
    },
    FreeDrag {
        key: SessionKey,
        grab: Vec2,
        magnet: Option<usize>,
    },
    /// A tile of a multi-selection dragged by its title: the whole selection moves.
    /// `start` = pointer world at the crossing; `origins` = each tile's top-left then.
    GroupDrag {
        key: SessionKey,
        start: Vec2,
        origins: Vec<(SessionKey, Vec2)>,
    },
    Marquee {
        start: Vec2,
        rect: Option<Rect>,
    },
    ResizeTile {
        keys: Vec<SessionKey>,
        r0: Rect,
    },
    ResizeAll {
        start_y: f32,
    },
    Terminal {
        key: SessionKey,
        clicks: u8,
    },
    /// Middle pressed on a terminal, not yet past `DRAG_START_PX`: a release clicks the
    /// terminal (paste), a drag pans.
    MiddlePending {
        key: SessionKey,
        start: Vec2,
        world: Vec2,
        mods: Mods,
        clicks: u8,
    },
    Card {
        key: SessionKey,
        start: Vec2,
    },
    Pan {
        last: Vec2,
    },
}

#[derive(Default)]
pub struct Interact {
    g: Gesture,
    /// The button that started the gesture; other buttons' `Up`s are ignored.
    btn: Option<Button>,
}

/// Clicks the overlay layer handles: `Hit::is_overlay` minus full screen's parts, plus frame
/// headers and actions.
fn is_overlay(h: &Hit) -> bool {
    use Hit::*;
    h.is_overlay() && !matches!(h, ExitFullscreen | FullscreenTerm(..))
        || matches!(h, FrameHeader(_) | FrameAction(_))
}

fn frame_of(cx: &InteractCtx, host: HostId) -> Option<Rect> {
    cx.frames.iter().find(|(h, _)| *h == host).map(|(_, r)| *r)
}

/// Slot index while the pointer is within `REJOIN_PX` of its host's frame or slots
/// (the trailing append slot can sit outside the frame).
fn magnet_at(cx: &InteractCtx, host: HostId, w: Vec2) -> Option<usize> {
    let slots = cx.slots.get(&host)?;
    let zone = frame_of(cx, host)
        .into_iter()
        .chain(slots.iter().copied())
        .reduce(|a, b| a.union(&b))?;
    (zone.distance_to(w) * cx.camera.zoom <= REJOIN_PX).then(|| nearest_slot(slots, w))
}

impl Interact {
    pub fn handle(&mut self, ev: PointerEv, cx: &InteractCtx) -> Vec<Intent> {
        match ev {
            PointerEv::Down {
                pos,
                button,
                mods,
                hit,
                clicks,
            } => self.down(pos, button, mods, hit, clicks, cx),
            PointerEv::Move { pos, mods } => self.moved(pos, mods, cx),
            PointerEv::Up { pos, button, mods } if self.btn == Some(button) => {
                self.up(pos, button, mods, cx)
            }
            PointerEv::Up { .. } => vec![],
        }
    }

    pub fn visual(&self) -> Option<DragVisual> {
        let v = DragVisual::default();
        match &self.g {
            Gesture::Reorder { key, .. } => Some(DragVisual {
                slots_for: Some(key.host),
                ..v
            }),
            Gesture::FreeDrag { key, magnet, .. } => Some(DragVisual {
                slots_for: Some(key.host),
                magnet: magnet.map(|i| (key.host, i)),
                ..v
            }),
            Gesture::Marquee { rect: Some(r), .. } => Some(DragVisual {
                marquee: Some(*r),
                ..v
            }),
            _ => None,
        }
    }

    /// Esc: ends any drag (EndDrag / EndResize), clears marquee.
    /// A held terminal button is left alone, so its Release still reaches the terminal.
    pub fn cancel(&mut self) -> Vec<Intent> {
        if matches!(self.g, Gesture::Terminal { .. }) {
            return vec![];
        }
        self.btn = None;
        match std::mem::take(&mut self.g) {
            Gesture::Reorder { key, .. }
            | Gesture::FreeDrag { key, .. }
            | Gesture::GroupDrag { key, .. } => vec![Intent::EndDrag(key)],
            Gesture::ResizeTile { .. } | Gesture::ResizeAll { .. } => vec![Intent::EndResize],
            _ => vec![],
        }
    }

    /// A gesture is in progress. A held terminal button doesn't count: Esc goes to the terminal.
    pub fn busy(&self) -> bool {
        !matches!(self.g, Gesture::Idle | Gesture::Terminal { .. })
    }

    /// Ends any gesture at once (focus lost, or a press arriving before the last release):
    /// drags end where they are (no snap back), resizes end, a held terminal button is
    /// released at `pos`. Leaves the state Idle.
    pub fn abort(&mut self, pos: Vec2, cx: &InteractCtx) -> Vec<Intent> {
        let button = self.btn.take().unwrap_or(Button::Left);
        match std::mem::take(&mut self.g) {
            Gesture::Reorder { key, .. }
            | Gesture::FreeDrag { key, .. }
            | Gesture::GroupDrag { key, .. } => vec![Intent::EndDrag(key)],
            Gesture::ResizeTile { .. } | Gesture::ResizeAll { .. } => vec![Intent::EndResize],
            Gesture::Terminal { key, clicks } => vec![Intent::Terminal {
                key,
                kind: PtrKind::Release,
                world: cx.camera.to_world(pos, cx.viewport),
                button,
                mods: Mods::default(),
                clicks,
            }],
            _ => vec![],
        }
    }

    fn start(&mut self, g: Gesture, button: Button) {
        self.g = g;
        self.btn = Some(button);
    }

    fn down(
        &mut self,
        pos: Vec2,
        button: Button,
        mods: Mods,
        hit: Hit,
        clicks: u8,
        cx: &InteractCtx,
    ) -> Vec<Intent> {
        // A press before the last release (lost Up, second button): end the old gesture first.
        let mut out = self.abort(pos, cx);
        out.extend(self.press(pos, button, mods, hit, clicks, cx));
        out
    }

    fn press(
        &mut self,
        pos: Vec2,
        button: Button,
        mods: Mods,
        hit: Hit,
        clicks: u8,
        cx: &InteractCtx,
    ) -> Vec<Intent> {
        let w = cx.camera.to_world(pos, cx.viewport);
        match button {
            // Before the overlay check: frame headers have a right-click menu too.
            Button::Right => return vec![Intent::OpenMenu { at: pos, hit }],
            Button::Middle => {
                let g = match hit {
                    Hit::Terminal(key, world) => Gesture::MiddlePending {
                        key,
                        start: pos,
                        world,
                        mods,
                        clicks,
                    },
                    _ => Gesture::Pan { last: pos },
                };
                self.start(g, button);
                return vec![];
            }
            Button::Left => {}
        }
        if is_overlay(&hit) {
            return vec![Intent::Overlay(hit)];
        }
        // An empty modifier would contain every mods state and swallow all left drags.
        if cx.app_mods != Mods::default() && mods.contains(cx.app_mods) {
            self.start(Gesture::ResizeAll { start_y: pos.y }, button);
            return vec![];
        }
        match hit {
            Hit::Title(k) if clicks == 2 => vec![Intent::ZoomToggle(k)],
            Hit::Name(k) if clicks == 2 => vec![Intent::StartRename(k)],
            Hit::Title(key) | Hit::Name(key) => {
                let r = cx.tiles.get(&key).copied().unwrap_or_default();
                let grab = w - Vec2::new(r.x, r.y);
                self.start(
                    Gesture::Pending {
                        key,
                        start: pos,
                        grab,
                    },
                    button,
                );
                vec![]
            }
            Hit::Canvas => {
                self.start(
                    Gesture::Marquee {
                        start: pos,
                        rect: None,
                    },
                    button,
                );
                vec![]
            }
            Hit::Resize(k) => {
                let Some(&r0) = cx.tiles.get(&k) else {
                    return vec![];
                };
                let keys = if cx.selection.contains(&k) && cx.selection.len() > 1 {
                    let mut v: Vec<_> = cx.selection.iter().cloned().collect();
                    v.sort();
                    v
                } else {
                    vec![k]
                };
                self.start(Gesture::ResizeTile { keys, r0 }, button);
                vec![]
            }
            Hit::Terminal(key, world) => {
                self.start(
                    Gesture::Terminal {
                        key: key.clone(),
                        clicks,
                    },
                    button,
                );
                vec![
                    Intent::Focus(key.clone()),
                    Intent::Terminal {
                        key,
                        kind: PtrKind::Press,
                        world,
                        button,
                        mods,
                        clicks,
                    },
                ]
            }
            // The subagent chip or a card's "+N more" row: a click there is a click on the card.
            Hit::Card(key) | Hit::Subs(key) => {
                self.start(Gesture::Card { key, start: pos }, button);
                vec![]
            }
            Hit::Button(k, b) => vec![Intent::Button(k, b)],
            Hit::CardAct(k, a) => vec![Intent::CardAct(k, a)],
            Hit::Check(k) => vec![Intent::ToggleCheck(k)],
            Hit::Tab(k, w) => vec![Intent::Tab(k, w)],
            _ => vec![],
        }
    }

    fn moved(&mut self, pos: Vec2, mods: Mods, cx: &InteractCtx) -> Vec<Intent> {
        let w = cx.camera.to_world(pos, cx.viewport);
        let zoom = cx.camera.zoom;
        match &mut self.g {
            Gesture::Idle | Gesture::Card { .. } => vec![],
            Gesture::Pending { key, start, grab } => {
                if (pos - *start).len() <= DRAG_START_PX {
                    return vec![];
                }
                let (key, grab) = (key.clone(), *grab);
                if cx.selection.len() > 1 && cx.selection.contains(&key) {
                    let mut origins: Vec<(SessionKey, Vec2)> = cx
                        .selection
                        .iter()
                        .filter_map(|k| cx.tiles.get(k).map(|r| (k.clone(), Vec2::new(r.x, r.y))))
                        .collect();
                    origins.sort_by(|a, b| a.0.cmp(&b.0));
                    // The drag is measured from where it started, not from the crossing.
                    let start = cx.camera.to_world(*start, cx.viewport);
                    self.g = Gesture::GroupDrag {
                        key,
                        start,
                        origins,
                    };
                    return self.moved(pos, mods, cx);
                }
                self.g = match cx.grid_index.get(&key) {
                    Some(&index) => Gesture::Reorder { key, grab, index },
                    None => Gesture::FreeDrag {
                        key,
                        grab,
                        magnet: None,
                    },
                };
                // The crossing move is also the first drag move.
                self.moved(pos, mods, cx)
            }
            Gesture::Reorder { key, grab, index } => {
                let (key, top_left) = (key.clone(), w - *grab);
                let mut out = vec![Intent::DragTo {
                    key: key.clone(),
                    pos: top_left,
                }];
                // Measured from the frame only: the 32–64 px band never breaks out (hysteresis).
                if frame_of(cx, key.host).is_some_and(|f| f.distance_to(w) * zoom > BREAKOUT_PX) {
                    out.push(Intent::BreakOut {
                        key: key.clone(),
                        pos: top_left,
                    });
                    let magnet = magnet_at(cx, key.host, w);
                    self.g = Gesture::FreeDrag {
                        key,
                        grab: w - top_left,
                        magnet,
                    };
                    return out;
                }
                // Only the n real slots, not the trailing append slot.
                if let Some(s) = cx.slots.get(&key.host)
                    && s.len() > 1
                {
                    let i = nearest_slot(&s[..s.len() - 1], w);
                    if i != *index {
                        *index = i;
                        out.push(Intent::Reorder { key, index: i });
                    }
                }
                out
            }
            Gesture::GroupDrag { start, origins, .. } => {
                let d = w - *start;
                vec![Intent::MoveGroup(
                    origins.iter().map(|(k, o)| (k.clone(), *o + d)).collect(),
                )]
            }
            Gesture::FreeDrag { key, grab, magnet } => {
                *magnet = magnet_at(cx, key.host, w);
                vec![Intent::DragTo {
                    key: key.clone(),
                    pos: w - *grab,
                }]
            }
            Gesture::Marquee { start, rect } => {
                if rect.is_none() && (pos - *start).len() <= DRAG_START_PX {
                    return vec![];
                }
                let a = cx.camera.to_world(*start, cx.viewport);
                let r = Rect::new(
                    a.x.min(w.x),
                    a.y.min(w.y),
                    (a.x - w.x).abs(),
                    (a.y - w.y).abs(),
                );
                *rect = Some(r);
                let mut keys: Vec<_> = cx
                    .tiles
                    .iter()
                    .filter(|(_, t)| r.intersects(t))
                    .map(|(k, _)| k.clone())
                    .collect();
                keys.sort();
                vec![Intent::SetSelection(keys)]
            }
            Gesture::ResizeTile { keys, r0 } => {
                let f = ((w.x - r0.x) / r0.w + (w.y - r0.y) / r0.h) / 2.0;
                vec![Intent::ScaleTiles {
                    keys: keys.clone(),
                    factor: f.clamp(SCALE_MIN, SCALE_MAX),
                }]
            }
            Gesture::ResizeAll { start_y } => {
                let dy = pos.y - *start_y;
                vec![Intent::ScaleAll {
                    factor: (-dy / 300.0).exp().clamp(SCALE_MIN, SCALE_MAX),
                }]
            }
            Gesture::Terminal { key, clicks } => vec![Intent::Terminal {
                key: key.clone(),
                kind: PtrKind::Drag,
                world: w,
                button: self.btn.unwrap_or(Button::Left),
                mods,
                clicks: *clicks,
            }],
            Gesture::MiddlePending { start, .. } => {
                if (pos - *start).len() <= DRAG_START_PX {
                    return vec![];
                }
                // The crossing move is also the first pan move.
                let last = *start;
                self.g = Gesture::Pan { last };
                self.moved(pos, mods, cx)
            }
            Gesture::Pan { last } => {
                let d = pos - *last;
                *last = pos;
                vec![Intent::Pan(d)]
            }
        }
    }

    fn up(&mut self, pos: Vec2, button: Button, mods: Mods, cx: &InteractCtx) -> Vec<Intent> {
        self.btn = None;
        match std::mem::take(&mut self.g) {
            Gesture::Pending { key, .. } => vec![Intent::Focus(key)],
            Gesture::Reorder { key, .. } | Gesture::GroupDrag { key, .. } => {
                vec![Intent::EndDrag(key)]
            }
            Gesture::FreeDrag { key, magnet, .. } => magnet
                .map(|index| Intent::SnapBack {
                    key: key.clone(),
                    index,
                })
                .into_iter()
                .chain([Intent::EndDrag(key)])
                .collect(),
            Gesture::Marquee { rect: None, .. } => vec![Intent::SetSelection(vec![])],
            Gesture::ResizeTile { .. } | Gesture::ResizeAll { .. } => vec![Intent::EndResize],
            Gesture::Terminal { key, clicks } => vec![Intent::Terminal {
                key,
                kind: PtrKind::Release,
                world: cx.camera.to_world(pos, cx.viewport),
                button,
                mods,
                clicks,
            }],
            Gesture::MiddlePending {
                key,
                world,
                mods: press_mods,
                clicks,
                ..
            } => vec![
                Intent::Focus(key.clone()),
                Intent::Terminal {
                    key: key.clone(),
                    kind: PtrKind::Press,
                    world,
                    button,
                    mods: press_mods,
                    clicks,
                },
                Intent::Terminal {
                    key,
                    kind: PtrKind::Release,
                    world: cx.camera.to_world(pos, cx.viewport),
                    button,
                    mods,
                    clicks,
                },
            ],
            Gesture::Card { key, start } if (pos - start).len() <= DRAG_START_PX => {
                vec![Intent::OpenCard(key)]
            }
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_layout::{FrameInput, layout};

    const CA: Mods = Mods {
        ctrl: true,
        alt: true,
        shift: false,
        logo: false,
    };
    const NO: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
        logo: false,
    };

    fn k(i: usize) -> SessionKey {
        SessionKey {
            host: 0,
            id: format!("${i}"),
        }
    }

    /// One host, 4 grid tiles, camera at zoom 1 centered on the frame.
    struct Fx {
        camera: Camera,
        viewport: Vec2,
        tiles: HashMap<SessionKey, Rect>,
        frames: Vec<(HostId, Rect)>,
        slots: HashMap<HostId, Vec<Rect>>,
        grid_index: HashMap<SessionKey, usize>,
        selection: HashSet<SessionKey>,
    }

    impl Fx {
        fn new() -> Fx {
            let tiles: Vec<_> = (0..4).map(|i| (k(i), 1.0)).collect();
            let out = layout(
                &[FrameInput {
                    host: 0,
                    tiles,
                    header_extra: 0.0,
                    gaps: Default::default(),
                }],
                &[],
                1.0,
            );
            Fx {
                camera: Camera {
                    center: out.frames[0].1.center(),
                    zoom: 1.0,
                },
                viewport: Vec2::new(1920., 1200.),
                tiles: out.tiles,
                frames: out.frames,
                slots: out.slots,
                grid_index: (0..4).map(|i| (k(i), i)).collect(),
                selection: HashSet::new(),
            }
        }
        fn cx(&self) -> InteractCtx<'_> {
            InteractCtx {
                camera: self.camera,
                viewport: self.viewport,
                tiles: &self.tiles,
                frames: &self.frames,
                slots: &self.slots,
                grid_index: &self.grid_index,
                selection: &self.selection,
                app_mods: CA,
            }
        }
        /// World point → screen.
        fn s(&self, x: f32, y: f32) -> Vec2 {
            self.camera.to_screen(Vec2::new(x, y), self.viewport)
        }
        fn title(&self, i: usize) -> Vec2 {
            let r = self.tiles[&k(i)];
            self.s(r.x + 100., r.y + 10.)
        }
        fn frame(&self) -> Rect {
            self.frames[0].1
        }
    }

    fn down(
        it: &mut Interact,
        fx: &Fx,
        pos: Vec2,
        b: Button,
        m: Mods,
        hit: Hit,
        clicks: u8,
    ) -> Vec<Intent> {
        it.handle(
            PointerEv::Down {
                pos,
                button: b,
                mods: m,
                hit,
                clicks,
            },
            &fx.cx(),
        )
    }
    fn mv(it: &mut Interact, fx: &Fx, pos: Vec2) -> Vec<Intent> {
        it.handle(PointerEv::Move { pos, mods: NO }, &fx.cx())
    }
    fn up(it: &mut Interact, fx: &Fx, pos: Vec2) -> Vec<Intent> {
        it.handle(
            PointerEv::Up {
                pos,
                button: Button::Left,
                mods: NO,
            },
            &fx.cx(),
        )
    }

    #[test]
    fn click_title_focuses() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let p = fx.title(0);
        assert!(down(&mut it, &fx, p, Button::Left, NO, Hit::Title(k(0)), 1).is_empty());
        assert!(it.busy());
        assert_eq!(up(&mut it, &fx, p), vec![Intent::Focus(k(0))]);
        assert!(!it.busy());
    }

    #[test]
    fn double_click_title_zooms_and_name_renames() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let p = fx.title(0);
        assert_eq!(
            down(&mut it, &fx, p, Button::Left, NO, Hit::Title(k(0)), 2),
            vec![Intent::ZoomToggle(k(0))]
        );
        up(&mut it, &fx, p);
        assert_eq!(
            down(&mut it, &fx, p, Button::Left, NO, Hit::Name(k(0)), 2),
            vec![Intent::StartRename(k(0))]
        );
    }

    #[test]
    fn jitter_under_4px_is_still_a_click() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let p = fx.title(0);
        down(&mut it, &fx, p, Button::Left, NO, Hit::Title(k(0)), 1);
        let q = p + Vec2::new(3., 0.);
        assert!(mv(&mut it, &fx, q).is_empty());
        assert_eq!(up(&mut it, &fx, q), vec![Intent::Focus(k(0))]);
    }

    #[test]
    fn short_drag_reorders_then_ends() {
        let fx = Fx::new();
        let mut it = Interact::default();
        down(
            &mut it,
            &fx,
            fx.title(0),
            Button::Left,
            NO,
            Hit::Title(k(0)),
            1,
        );
        let c = fx.slots[&0][3].center();
        let out = mv(&mut it, &fx, fx.s(c.x, c.y));
        assert!(matches!(out[0], Intent::DragTo { ref key, .. } if *key == k(0)));
        assert!(out.contains(&Intent::Reorder {
            key: k(0),
            index: 3
        }));
        assert_eq!(it.visual().unwrap().slots_for, Some(0));
        assert_eq!(
            up(&mut it, &fx, fx.s(c.x, c.y)),
            vec![Intent::EndDrag(k(0))]
        );
    }

    #[test]
    fn drag_out_breaks_free_then_magnet_snaps_back() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let p = fx.title(0);
        down(&mut it, &fx, p, Button::Left, NO, Hit::Title(k(0)), 1);
        let y = fx.tiles[&k(0)].y + 10.;
        let out = mv(&mut it, &fx, fx.s(fx.frame().x - 70., y));
        assert!(
            out.iter()
                .any(|i| matches!(i, Intent::BreakOut { key, .. } if *key == k(0)))
        );
        assert_eq!(it.visual().unwrap().magnet, None);
        let back = fx.s(fx.frame().x - 20., y);
        mv(&mut it, &fx, back);
        let m = it.visual().unwrap().magnet;
        assert!(matches!(m, Some((0, _))), "{m:?}");
        let out = up(&mut it, &fx, back);
        assert_eq!(out.len(), 2);
        assert!(matches!(out[0], Intent::SnapBack { ref key, .. } if *key == k(0)));
        assert_eq!(out[1], Intent::EndDrag(k(0)));
    }

    #[test]
    fn hysteresis_band_does_not_break_out() {
        let fx = Fx::new();
        let mut it = Interact::default();
        down(
            &mut it,
            &fx,
            fx.title(0),
            Button::Left,
            NO,
            Hit::Title(k(0)),
            1,
        );
        let y = fx.tiles[&k(0)].y + 10.;
        let out = mv(&mut it, &fx, fx.s(fx.frame().x - 50., y));
        assert!(!out.iter().any(|i| matches!(i, Intent::BreakOut { .. })));
        assert_eq!(it.visual().unwrap().magnet, None); // still Reorder
    }

    #[test]
    fn free_tile_dropped_far_stays_free() {
        let mut fx = Fx::new();
        fx.grid_index.remove(&k(0));
        let mut it = Interact::default();
        down(
            &mut it,
            &fx,
            fx.title(0),
            Button::Left,
            NO,
            Hit::Title(k(0)),
            1,
        );
        let far = fx.s(-2000., -2000.);
        let out = mv(&mut it, &fx, far);
        assert!(
            !out.iter()
                .any(|i| matches!(i, Intent::Reorder { .. } | Intent::BreakOut { .. }))
        );
        let out = up(&mut it, &fx, far);
        assert!(!out.iter().any(|i| matches!(i, Intent::SnapBack { .. })));
        assert!(out.contains(&Intent::EndDrag(k(0))));
    }

    #[test]
    fn marquee_selects_intersecting_and_click_clears() {
        let fx = Fx::new();
        let mut it = Interact::default();
        down(
            &mut it,
            &fx,
            fx.s(10., 10.),
            Button::Left,
            NO,
            Hit::Canvas,
            1,
        );
        mv(&mut it, &fx, fx.s(500., 50.));
        let out = mv(&mut it, &fx, fx.s(1000., 100.));
        assert_eq!(out.last(), Some(&Intent::SetSelection(vec![k(0), k(1)])));
        assert_eq!(
            it.visual().unwrap().marquee,
            Some(Rect::new(10., 10., 990., 90.))
        );
        assert!(up(&mut it, &fx, fx.s(1000., 100.)).is_empty());
        assert_eq!(it.visual(), None);
        let p = fx.s(10., 10.);
        down(&mut it, &fx, p, Button::Left, NO, Hit::Canvas, 1);
        assert_eq!(up(&mut it, &fx, p), vec![Intent::SetSelection(vec![])]);
    }

    #[test]
    fn resize_handle_scales_selection_or_single() {
        let mut fx = Fx::new();
        let r = fx.tiles[&k(0)];
        let (from, to) = (
            fx.s(r.right(), r.bottom()),
            fx.s(r.x + r.w * 1.5, r.y + r.h * 1.5),
        );
        for (sel, keys) in [(vec![k(0), k(1)], vec![k(0), k(1)]), (vec![], vec![k(0)])] {
            fx.selection = sel.into_iter().collect();
            let mut it = Interact::default();
            down(&mut it, &fx, from, Button::Left, NO, Hit::Resize(k(0)), 1);
            match &mv(&mut it, &fx, to)[..] {
                [Intent::ScaleTiles { keys: got, factor }] => {
                    assert_eq!(*got, keys);
                    assert!((factor - 1.5).abs() < 1e-3, "{factor}");
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(up(&mut it, &fx, to), vec![Intent::EndResize]);
        }
    }

    #[test]
    fn modifier_drag_scales_all_even_over_terminal() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let p = fx.s(400., 300.);
        let hit = Hit::Terminal(k(0), Vec2::new(400., 300.));
        assert!(down(&mut it, &fx, p, Button::Left, CA, hit, 1).is_empty());
        match &mv(&mut it, &fx, p + Vec2::new(0., -300.))[..] {
            [Intent::ScaleAll { factor }] => {
                assert!((factor - std::f32::consts::E).abs() < 1e-3, "{factor}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(up(&mut it, &fx, p), vec![Intent::EndResize]);
    }

    #[test]
    fn terminal_press_drag_release() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let w = Vec2::new(400., 300.);
        let mut all = down(
            &mut it,
            &fx,
            fx.s(w.x, w.y),
            Button::Left,
            NO,
            Hit::Terminal(k(0), w),
            1,
        );
        all.extend(mv(&mut it, &fx, fx.s(450., 300.)));
        all.extend(up(&mut it, &fx, fx.s(450., 300.)));
        let kinds: Vec<_> = all
            .iter()
            .map(|i| match i {
                Intent::Focus(key) => {
                    assert_eq!(*key, k(0));
                    None
                }
                Intent::Terminal {
                    key, kind, button, ..
                } => {
                    assert_eq!((key, *button), (&k(0), Button::Left));
                    Some(*kind)
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                None,
                Some(PtrKind::Press),
                Some(PtrKind::Drag),
                Some(PtrKind::Release)
            ]
        );
        assert!(matches!(all[1], Intent::Terminal { world, .. } if world == w));
    }

    #[test]
    fn right_click_menu_and_overlay_clicks() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let p = fx.title(0);
        assert_eq!(
            down(&mut it, &fx, p, Button::Right, NO, Hit::Title(k(0)), 1),
            vec![Intent::OpenMenu {
                at: p,
                hit: Hit::Title(k(0))
            }]
        );
        assert_eq!(
            down(&mut it, &fx, p, Button::Left, NO, Hit::Toast(0), 1),
            vec![Intent::Overlay(Hit::Toast(0))]
        );
        assert!(!it.busy());
    }

    #[test]
    fn cancel_ends_drag() {
        let fx = Fx::new();
        let mut it = Interact::default();
        down(
            &mut it,
            &fx,
            fx.title(0),
            Button::Left,
            NO,
            Hit::Title(k(0)),
            1,
        );
        let c = fx.slots[&0][1].center();
        mv(&mut it, &fx, fx.s(c.x, c.y));
        assert!(it.busy());
        assert_eq!(it.cancel(), vec![Intent::EndDrag(k(0))]);
        assert!(!it.busy());
        assert_eq!(it.visual(), None);
        assert!(up(&mut it, &fx, fx.s(c.x, c.y)).is_empty());
    }

    #[test]
    fn dragging_a_selected_tile_moves_the_whole_selection() {
        let mut fx = Fx::new();
        fx.selection = [k(0), k(1)].into_iter().collect();
        let mut it = Interact::default();
        let p = fx.title(0);
        down(&mut it, &fx, p, Button::Left, NO, Hit::Title(k(0)), 1);
        let out = mv(&mut it, &fx, p + Vec2::new(50.0, 30.0));
        let (a, b) = (fx.tiles[&k(0)], fx.tiles[&k(1)]);
        let want = vec![
            (k(0), Vec2::new(a.x + 50.0, a.y + 30.0)),
            (k(1), Vec2::new(b.x + 50.0, b.y + 30.0)),
        ];
        assert_eq!(out, vec![Intent::MoveGroup(want)]);
        // Unselected tiles never move; no reorder or breakout of a single tile.
        assert!(
            !out.iter()
                .any(|i| matches!(i, Intent::Reorder { .. } | Intent::BreakOut { .. }))
        );
        assert_eq!(it.visual(), None, "no grid slots for a group");
        assert_eq!(up(&mut it, &fx, p), vec![Intent::EndDrag(k(0))]);
    }

    #[test]
    fn dragging_an_unselected_tile_still_drags_only_it() {
        let mut fx = Fx::new();
        fx.selection = [k(1), k(2)].into_iter().collect();
        let mut it = Interact::default();
        let p = fx.title(0);
        down(&mut it, &fx, p, Button::Left, NO, Hit::Title(k(0)), 1);
        let out = mv(&mut it, &fx, p + Vec2::new(50.0, 30.0));
        assert!(
            matches!(out[0], Intent::DragTo { ref key, .. } if *key == k(0)),
            "{out:?}"
        );
    }

    fn up_middle(it: &mut Interact, fx: &Fx, pos: Vec2) -> Vec<Intent> {
        it.handle(
            PointerEv::Up {
                pos,
                button: Button::Middle,
                mods: NO,
            },
            &fx.cx(),
        )
    }

    fn is_terminal(i: &Intent) -> bool {
        matches!(i, Intent::Terminal { .. })
    }

    #[test]
    fn middle_click_on_terminal_reaches_the_terminal() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let w = Vec2::new(400., 300.);
        let p = fx.s(w.x, w.y);
        let pressed = down(
            &mut it,
            &fx,
            p,
            Button::Middle,
            NO,
            Hit::Terminal(k(0), w),
            1,
        );
        assert!(pressed.is_empty(), "undecided until release or drag");
        let out = up_middle(&mut it, &fx, p);
        let term = |kind| Intent::Terminal {
            key: k(0),
            kind,
            world: w,
            button: Button::Middle,
            mods: NO,
            clicks: 1,
        };
        assert!(out.contains(&term(PtrKind::Press)), "{out:?}");
        assert!(out.contains(&term(PtrKind::Release)), "{out:?}");
        assert!(!out.iter().any(|i| matches!(i, Intent::Pan(_))), "{out:?}");
        assert!(!it.busy());
    }

    #[test]
    fn middle_drag_on_terminal_pans() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let w = Vec2::new(400., 300.);
        let p = fx.s(w.x, w.y);
        let mut out = down(
            &mut it,
            &fx,
            p,
            Button::Middle,
            NO,
            Hit::Terminal(k(0), w),
            1,
        );
        out.extend(mv(&mut it, &fx, p + Vec2::new(20., 0.)));
        out.extend(up_middle(&mut it, &fx, p + Vec2::new(20., 0.)));
        assert!(out.contains(&Intent::Pan(Vec2::new(20., 0.))), "{out:?}");
        assert!(!out.iter().any(is_terminal), "{out:?}");
    }

    #[test]
    fn second_press_without_release_is_not_ignored() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let w = Vec2::new(400., 300.);
        let p = fx.s(w.x, w.y);
        down(&mut it, &fx, p, Button::Left, NO, Hit::Terminal(k(0), w), 1);
        let q = fx.title(1);
        let out = down(&mut it, &fx, q, Button::Left, NO, Hit::Title(k(1)), 1);
        assert_eq!(
            out,
            vec![Intent::Terminal {
                key: k(0),
                kind: PtrKind::Release,
                world: fx.camera.to_world(q, fx.viewport),
                button: Button::Left,
                mods: Mods::default(),
                clicks: 1,
            }]
        );
        assert!(it.busy(), "the title press is Pending");
        assert_eq!(up(&mut it, &fx, q), vec![Intent::Focus(k(1))]);
        assert!(!it.busy());
    }

    #[test]
    fn abort_ends_drag() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let p = fx.title(0);
        down(&mut it, &fx, p, Button::Left, NO, Hit::Title(k(0)), 1);
        let q = p + Vec2::new(DRAG_START_PX + 2.0, 0.0);
        mv(&mut it, &fx, q);
        assert_eq!(it.visual().unwrap().slots_for, Some(0), "Reorder");
        assert_eq!(it.abort(q, &fx.cx()), vec![Intent::EndDrag(k(0))]);
        assert!(!it.busy());
        assert_eq!(it.visual(), None);
        assert!(up(&mut it, &fx, q).is_empty(), "the stale Up is ignored");
        assert!(down(&mut it, &fx, p, Button::Left, NO, Hit::Title(k(1)), 1).is_empty());
        assert!(it.busy());
        assert_eq!(up(&mut it, &fx, p), vec![Intent::Focus(k(1))]);
    }

    #[test]
    fn abort_releases_a_held_terminal_button() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let w = Vec2::new(400., 300.);
        it.handle(
            PointerEv::Down {
                pos: fx.s(w.x, w.y),
                button: Button::Middle,
                mods: NO,
                hit: Hit::Terminal(k(0), w),
                clicks: 2,
            },
            &fx.cx(),
        );
        // A middle press not yet released or dragged sent nothing: it just ends.
        assert!(it.abort(fx.s(w.x, w.y), &fx.cx()).is_empty());
        down(
            &mut it,
            &fx,
            fx.s(w.x, w.y),
            Button::Left,
            NO,
            Hit::Terminal(k(0), w),
            2,
        );
        let q = fx.s(450., 320.);
        assert_eq!(
            it.abort(q, &fx.cx()),
            vec![Intent::Terminal {
                key: k(0),
                kind: PtrKind::Release,
                world: Vec2::new(450., 320.),
                button: Button::Left,
                mods: Mods::default(),
                clicks: 2,
            }]
        );
        assert!(it.abort(q, &fx.cx()).is_empty(), "idle: nothing to end");
        assert!(
            it.handle(
                PointerEv::Up {
                    pos: q,
                    button: Button::Left,
                    mods: NO
                },
                &fx.cx()
            )
            .is_empty()
        );
    }

    #[test]
    fn abort_ends_resize_and_free_drag_without_snapback() {
        let fx = Fx::new();
        let mut it = Interact::default();
        let r = fx.tiles[&k(0)];
        let from = fx.s(r.right(), r.bottom());
        down(&mut it, &fx, from, Button::Left, NO, Hit::Resize(k(0)), 1);
        assert_eq!(it.abort(from, &fx.cx()), vec![Intent::EndResize]);
        let p = fx.title(0);
        down(&mut it, &fx, p, Button::Left, NO, Hit::Title(k(0)), 1);
        let y = fx.tiles[&k(0)].y + 10.;
        mv(&mut it, &fx, fx.s(fx.frame().x - 70., y));
        let back = fx.s(fx.frame().x - 20., y);
        mv(&mut it, &fx, back);
        assert!(it.visual().unwrap().magnet.is_some());
        assert_eq!(it.abort(back, &fx.cx()), vec![Intent::EndDrag(k(0))]);
        assert!(!it.busy());
    }
}
