//! Shared by T10, T11, T12 and T13.

use std::collections::{HashMap, HashSet};

use tc_types::{
    AgentStatus, Camera, Draft, HookState, HostId, HostView, Rect, SessionKey, Sky, Theme,
    TrailPoint, Vec2,
};

#[derive(Clone, Copy, Debug)]
pub struct UiInput<'a> {
    pub theme: &'a Theme,
    /// Logical px.
    pub camera: Camera,
    pub viewport: Vec2,
    /// Animation clock, secs since start.
    pub now: f64,
    /// For time-in-state.
    pub unix_now: u64,
    /// Local time = UTC + this many seconds (for clock times shown to the user).
    pub utc_offset: i32,
    pub hosts: &'a [HostView],
    /// Current (animated) frame rects, world.
    pub frames: &'a [(HostId, Rect)],
    /// Current (animated) tile rects incl. title bar, world.
    pub tiles: &'a HashMap<SessionKey, Rect>,
    /// Grid slots (drag overlay, magnet target).
    pub slots: &'a HashMap<HostId, Vec<Rect>>,
    /// Session ids in grid order, per host.
    pub order: &'a HashMap<HostId, Vec<String>>,
    /// Free (dragged-out) tiles: world top-left.
    pub free: &'a HashMap<SessionKey, Vec2>,
    /// <= 3 last non-empty lines, for cards.
    pub last_lines: &'a HashMap<SessionKey, Vec<String>>,
    pub choices: &'a HashMap<SessionKey, Vec<String>>,
    /// Half-answered question cards; a draft counts only while its `since` is the session's.
    pub drafts: &'a HashMap<SessionKey, Draft>,
    /// Terminal cell width / height.
    pub cell_aspect: f32,
    /// Columns a new tile opens with (a window-wide terminal); the card switch is judged at it.
    pub tile_cols: u16,
    pub focus: Option<&'a SessionKey>,
    pub selection: &'a HashSet<SessionKey>,
    pub hover: &'a Hit,
    pub focus_light: Option<FocusLight>,
    pub drag: Option<&'a DragVisual>,
    pub overlays: &'a Overlays,
    pub reduce_motion: bool,
    /// Per-tile animation/state facts.
    pub anim: &'a HashMap<SessionKey, TileAnim>,
    /// Status hook per host, from the connect-time check; absent = not checked yet.
    pub hooks: &'a HashMap<HostId, HookState>,
    /// e.g. "Ctrl+Alt", for empty-state copy.
    pub modifier_label: &'a str,
    /// The tile shown full screen (filling the window, no canvas), if any.
    pub fullscreen: Option<&'a SessionKey>,
    /// The pointer is near the top-right corner in full screen: show the exit button.
    pub fs_exit: bool,
    /// Hidden sessions: no tile on the canvas, a dimmed dock cell.
    pub hidden: &'a HashSet<SessionKey>,
    /// Unix secs each host entered its current non-Online state.
    pub host_since: &'a HashMap<HostId, u64>,
    /// Label of the tile receiving keys when it is off-screen; `None` = no badge.
    pub typing_into: Option<&'a str>,
    /// Sessions that have messaged each other, as sorted pairs; drawn until one ends.
    pub links: &'a [(SessionKey, SessionKey)],
    /// Messages in flight along `links`.
    pub flights: &'a [Flight],
}

/// One message travelling from one tile to another.
#[derive(Clone, Debug, PartialEq)]
pub struct Flight {
    pub from: SessionKey,
    pub to: SessionKey,
    /// Secs since it was seen.
    pub age: f32,
}

/// status_at/selected_at are on the `now` clock.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TileAnim {
    pub status_at: f64,
    pub selected_at: Option<f64>,
    pub custom_size: bool,
    pub disconnected: bool,
    /// The tile terminal's grid (its PTY size); `None` = no terminal, use the session size.
    pub grid: Option<(u16, u16)>,
}

/// World rect (animated), phase in turns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusLight {
    pub rect: Rect,
    pub phase: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DragVisual {
    pub marquee: Option<Rect>,
    pub slots_for: Option<HostId>,
    pub magnet: Option<(HostId, usize)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overlays {
    /// Animated: 0 = docks closed, 1 = open.
    pub dock_open: f32,
    pub toasts: Vec<Toast>,
    pub menu: Option<Menu>,
    pub dialog: Option<Dialog>,
    pub rename: Option<RenameEdit>,
    pub picker: Option<HostPicker>,
    /// The shortcuts window is open.
    pub help: bool,
    /// The cursor's trail: a fading stroke along its recent path.
    pub trail: Vec<TrailPoint>,
    /// The stars the sound lights on the background.
    pub sky: Sky,
    /// The jump-to-session picker.
    pub jump: Option<JumpPicker>,
}

/// deadline None = sticky.
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub key: SessionKey,
    pub kind: AgentStatus,
    pub title: String,
    pub body: String,
    pub deadline: Option<f64>,
    pub appear: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub at: Vec2,
    pub items: Vec<MenuItem>,
    pub hover: Option<usize>,
    /// Keyboard highlight; `None` = mouse only.
    pub selected: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Copy,
    Paste,
    ZoomToTile(SessionKey),
    Rename(SessionKey),
    NewSessionOn(HostId),
    /// One session, or the whole selection when the tile is part of it.
    KillSessions(Vec<SessionKey>),
    InstallHook(HostId),
    Retry(HostId),
    /// Hide the session; its dock cell brings it back.
    Hide(SessionKey),
    SortByName(HostId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dialog {
    Kill {
        keys: Vec<SessionKey>,
        title: String,
        body: String,
    },
    InstallHook {
        host: HostId,
        title: String,
        diff: String,
        /// (config dir, merged settings.json).
        settings: Vec<(String, String)>,
        /// The installed script is older: "Update hook" instead of "Install hook".
        update: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameEdit {
    pub key: SessionKey,
    pub text: String,
    pub cursor: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPicker {
    pub hosts: Vec<(HostId, String)>,
    pub selected: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpPicker {
    pub query: String,
    pub matches: Vec<SessionKey>,
    pub selected: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Hit {
    #[default]
    None,
    Canvas,
    Title(SessionKey),
    Name(SessionKey),
    Tab(SessionKey, String),
    Button(SessionKey, TileButton),
    Check(SessionKey),
    Resize(SessionKey),
    Terminal(SessionKey, Vec2),
    Card(SessionKey),
    /// The title bar's subagent chip, or a card's "+N more" row.
    Subs(SessionKey),
    /// A button on a filled card.
    CardAct(SessionKey, CardAct),
    FrameHeader(HostId),
    FrameAction(HostId),
    DockHost(HostId),
    DockSession(SessionKey),
    DockBlank,
    /// The bottom-edge tab that reopens a closed dock.
    DockToggle,
    /// The round "?" button, bottom-left.
    HelpButton,
    /// The shortcuts window's × or its scrim.
    HelpClose,
    /// Inside the shortcuts window.
    HelpBlank,
    /// Full screen's "Exit full screen" button.
    ExitFullscreen,
    /// Full screen's terminal (screen point).
    FullscreenTerm(SessionKey, Vec2),
    Toast(usize),
    ToastClose(usize),
    MenuItem(usize),
    MenuBlank,
    DialogConfirm,
    DialogCancel,
    DialogBlank,
    PickerItem(usize),
    JumpItem(usize),
}

impl Hit {
    /// The tile this hit is part of (its chrome, terminal or card).
    pub fn tile(&self) -> Option<&SessionKey> {
        match self {
            Hit::Title(k)
            | Hit::Name(k)
            | Hit::Tab(k, _)
            | Hit::Button(k, _)
            | Hit::Check(k)
            | Hit::Resize(k)
            | Hit::Terminal(k, _)
            | Hit::Card(k)
            | Hit::Subs(k)
            | Hit::CardAct(k, _) => Some(k),
            _ => None,
        }
    }

    /// Screen UI over the canvas: not empty, not the canvas, not a frame and not a tile.
    /// Includes full screen's button and terminal.
    pub fn is_overlay(&self) -> bool {
        !matches!(
            self,
            Hit::None | Hit::Canvas | Hit::FrameHeader(_) | Hit::FrameAction(_)
        ) && self.tile().is_none()
    }
}

/// What a filled card's button does. Option indices are 0-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CardAct {
    /// Answer a single-select question with this option.
    Pick(usize),
    /// Toggle this option of a multi-select question.
    Toggle(usize),
    /// Submit the multi-select question's picks.
    Submit,
    /// A permission choice: the 1-based digit shown on screen.
    Choice(u8),
    /// Open the tile (`Intent::OpenCard`).
    Open,
    /// Clear the exited agent's status.
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TileButton {
    /// Fill the window with this tile's terminal.
    FullScreen,
    Reset,
    Close,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile_of(h: &Hit) -> Option<&SessionKey> {
        match h {
            Hit::Title(k)
            | Hit::Name(k)
            | Hit::Tab(k, _)
            | Hit::Button(k, _)
            | Hit::Check(k)
            | Hit::Resize(k)
            | Hit::Terminal(k, _)
            | Hit::Card(k)
            | Hit::Subs(k)
            | Hit::CardAct(k, _) => Some(k),
            _ => None,
        }
    }

    /// tc-app's rule before `Hit::is_overlay` existed.
    fn old_is_overlay(h: &Hit) -> bool {
        !matches!(
            h,
            Hit::None | Hit::Canvas | Hit::FrameHeader(_) | Hit::FrameAction(_)
        ) && tile_of(h).is_none()
    }

    fn every_hit() -> Vec<Hit> {
        let k = SessionKey {
            host: 1,
            id: "$1".into(),
        };
        let p = Vec2::new(1.0, 2.0);
        vec![
            Hit::None,
            Hit::Canvas,
            Hit::Title(k.clone()),
            Hit::Name(k.clone()),
            Hit::Tab(k.clone(), "@1".into()),
            Hit::Button(k.clone(), TileButton::Close),
            Hit::Check(k.clone()),
            Hit::Resize(k.clone()),
            Hit::Terminal(k.clone(), p),
            Hit::Card(k.clone()),
            Hit::Subs(k.clone()),
            Hit::CardAct(k.clone(), CardAct::Open),
            Hit::FrameHeader(1),
            Hit::FrameAction(1),
            Hit::DockHost(1),
            Hit::DockSession(k.clone()),
            Hit::DockBlank,
            Hit::DockToggle,
            Hit::HelpButton,
            Hit::HelpClose,
            Hit::HelpBlank,
            Hit::ExitFullscreen,
            Hit::FullscreenTerm(k.clone(), p),
            Hit::Toast(0),
            Hit::ToastClose(0),
            Hit::MenuItem(0),
            Hit::MenuBlank,
            Hit::DialogConfirm,
            Hit::DialogCancel,
            Hit::DialogBlank,
            Hit::PickerItem(0),
            Hit::JumpItem(0),
        ]
    }

    #[test]
    fn subs_hit_belongs_to_its_tile() {
        let k = SessionKey {
            host: 1,
            id: "$1".into(),
        };
        assert_eq!(Hit::Subs(k.clone()).tile(), Some(&k));
        assert!(!Hit::Subs(k).is_overlay());
    }

    /// Fails to compile when a variant is added, so `every_hit` stays complete.
    #[allow(dead_code)]
    fn exhaustive(h: &Hit) {
        match h {
            Hit::None
            | Hit::Canvas
            | Hit::Title(_)
            | Hit::Name(_)
            | Hit::Tab(..)
            | Hit::Button(..)
            | Hit::Check(_)
            | Hit::Resize(_)
            | Hit::Terminal(..)
            | Hit::Card(_)
            | Hit::Subs(_)
            | Hit::CardAct(..)
            | Hit::FrameHeader(_)
            | Hit::FrameAction(_)
            | Hit::DockHost(_)
            | Hit::DockSession(_)
            | Hit::DockBlank
            | Hit::DockToggle
            | Hit::HelpButton
            | Hit::HelpClose
            | Hit::HelpBlank
            | Hit::ExitFullscreen
            | Hit::FullscreenTerm(..)
            | Hit::Toast(_)
            | Hit::ToastClose(_)
            | Hit::MenuItem(_)
            | Hit::MenuBlank
            | Hit::DialogConfirm
            | Hit::DialogCancel
            | Hit::DialogBlank
            | Hit::PickerItem(_)
            | Hit::JumpItem(_) => {}
        }
    }

    #[test]
    fn hit_overlay_rule_matches_old_app_rule() {
        for h in every_hit() {
            assert_eq!(h.is_overlay(), old_is_overlay(&h), "{h:?}");
            assert_eq!(h.tile(), tile_of(&h), "{h:?}");
        }
    }
}
