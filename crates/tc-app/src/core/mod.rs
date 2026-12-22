//! Headless app core: everything the app does without a window (spec §2, §5.2–§5.7).
//! `AppCore` is the thin public facade; the work lives in `model`, `tiles`, `camera`, `dock`, `pointer`, `apply`, `actions`, `scroll` and `keys`.

mod actions;
mod answer;
mod apply;
mod backdrop;
mod camera;
mod dock;
pub mod keys;
pub mod model;
mod nudge;
mod peers;
mod persist;
mod pointer;
mod scroll;
mod sky;
pub mod snapshot;
pub mod tiles;

pub use snapshot::run_snapshot;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tc_config::{Config, SavedLayout};
use tc_motion::{Fly, SpringRect};
use tc_render::{Gpu, Renderer};
use tc_term::scroll::ScrollInput;
use tc_tmux::{HostSpec, SshOpts, TmuxService};
use tc_types::{Button, Camera, HostId, Mods, Rect, Scene, SessionKey, TmuxCmd, TmuxEvent, Vec2};
use tc_ui::input::{FocusLight, Hit, Overlays, Toast, UiInput};
use tc_ui::interact::{Interact, PtrKind};

use crate::audio::Audio;

pub struct CoreOpts {
    pub config: Config,
    pub hosts: Vec<HostSpec>,
    pub ssh: SshOpts,
    pub spawn_tiles: bool,
    /// Config warnings; the first few become toasts.
    pub warnings: Vec<String>,
    /// The layout file and what it held; `None` = nothing is restored or saved.
    pub layout: Option<(PathBuf, SavedLayout)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Copy(String),
    RequestPaste,
    OpenUrl(String),
    Cursor(CursorKind),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CursorKind {
    Default,
    Text,
    Pointer,
    Grab,
    Grabbing,
    Resize,
}

#[derive(Clone, Debug)]
pub struct KeyInput {
    pub key: winit::keyboard::Key,
    /// The key without modifiers, lowercased; layout-independent for letters.
    pub base: Option<char>,
    /// The key is on the numeric keypad (`KeyLocation::Numpad`).
    pub numpad: bool,
    pub text: Option<String>,
    pub mods: Mods,
    pub pressed: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum PointerInput {
    Down {
        pos: Vec2,
        button: Button,
        mods: Mods,
    },
    Move {
        pos: Vec2,
        mods: Mods,
    },
    /// The cursor left the window.
    Leave,
    Up {
        pos: Vec2,
        button: Button,
        mods: Mods,
    },
}

/// Default cell width / height until a renderer reports the real one.
const DEFAULT_CELL_ASPECT: f32 = 0.5;

/// Focus gain re-probes an offline host at most this often (alt-tab must not flicker or dial).
const FOCUS_RETRY_SECS: f64 = 30.0;

/// How often the canvas redraws when nothing else moves: pulses, carets and clocks.
const IDLE_TICK: Duration = Duration::from_millis(100);
/// The same while the background shows sound: 60 fps so the stars fade smoothly.
const SOUND_TICK: Duration = Duration::from_millis(16);

pub struct AppCore {
    cfg: Config,
    ssh: SshOpts,
    specs: Vec<HostSpec>,
    spawn_tiles: bool,
    svc: Option<TmuxService>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Every command sent, for unit tests.
    #[cfg(test)]
    pub(crate) sent: Vec<TmuxCmd>,
    m: model::Model,
    rt: tiles::Tiles,
    start: Instant,
    viewport: Vec2,
    camera: Camera,
    /// Flight and its elapsed time.
    fly: Option<(Fly, f32)>,
    /// Zoomed to this tile from the saved camera.
    zoomed: Option<(SessionKey, Camera)>,
    /// The user moved the camera; stops the automatic fit-all as hosts appear.
    cam_touched: bool,
    /// The camera from the last run, until every host answered (see `check_restored_cam`).
    restored_cam: Option<Camera>,
    persist: Option<persist::Persist>,
    /// The user was told that the layout can't be saved.
    save_warned: bool,
    zoom_changed: Instant,
    overlays: Overlays,
    /// When the docks show; `overlays.dock_open` is its value.
    dock: dock::DockReveal,
    light: Option<SpringRect>,
    /// The view's shift away from the docks, and what its target was computed from.
    nudge: Option<SpringRect>,
    nudge_key: Option<(bool, Option<Rect>, Vec2)>,
    /// The cursor trail on the background.
    backdrop: backdrop::Backdrop,
    /// The stars the sound lights on the background.
    sky: sky::SkyState,
    /// `None` = not listening (see `start_audio`).
    audio: Option<Audio>,
    /// Message links between sessions and the messages in flight.
    peers: peers::Peers,
    interact: Interact,
    hover: Hit,
    /// Time, position, button and count of the last press.
    last_down: Option<(Instant, Vec2, Button, u8)>,
    cursor: CursorKind,
    cell_aspect: f32,
    window_focused: bool,
    err_n: usize,
    /// The tmux service is gone; commands are dropped and the user was told once.
    service_dead: bool,
    clip_warned: HashSet<HostId>,
    want_focus: Option<SessionKey>,
    /// Scales and cell_scale at resize-gesture start.
    scale_capture: Option<(HashMap<SessionKey, f32>, f32)>,
    /// The tile shown full screen and the grid it had before.
    fullscreen: Option<(SessionKey, (u16, u16))>,
    /// Full screen: the pointer is near the exit button.
    fs_exit: bool,
    /// Ctrl + "+"/"-" font size for full screen; `None` is `[font] size`.
    font_px: Option<f32>,
    /// Full screen: the button held down on the terminal.
    fs_btn: Option<Button>,
    /// The held terminal button's press went to the app (Shift-bypass decided at press).
    term_fwd: Option<bool>,
    /// The last pointer position, where a focus loss ends the gesture.
    last_pos: Vec2,
    /// A mouse button is down.
    btn_held: bool,
    /// Wheel gesture target and its last event time (`scroll::LATCH_SECS`).
    scroll_latch: Option<(scroll::ScrollTarget, f64)>,
    /// When focus gain last retried each host (`now()`).
    focus_retry: HashMap<HostId, f64>,
    /// Seconds east of UTC, for the local clock.
    utc_offset: i32,
    /// Something visible may have changed since the last `take_changed`.
    changed: bool,
}

impl AppCore {
    pub fn new(o: CoreOpts, wake: Arc<dyn Fn() + Send + Sync>) -> AppCore {
        let svc = tc_tmux::start(
            o.hosts.clone(),
            o.ssh.clone(),
            (o.config.new_cols, o.config.new_rows),
            wake.clone(),
        );
        let saved = o.layout.as_ref().map(|(_, l)| l);
        let restored_cam = saved.and_then(|l| l.camera);
        let cell_scale = saved.map_or(1.0, |l| l.cell_scale);
        let mut c = AppCore {
            ssh: o.ssh,
            specs: o.hosts,
            spawn_tiles: o.spawn_tiles,
            svc: Some(svc),
            wake,
            #[cfg(test)]
            sent: Vec::new(),
            m: model::Model {
                cell_scale,
                ..Default::default()
            },
            rt: tiles::Tiles::default(),
            start: Instant::now(),
            viewport: Vec2::default(),
            camera: restored_cam.unwrap_or_default(),
            fly: None,
            zoomed: None,
            cam_touched: restored_cam.is_some(),
            restored_cam,
            persist: o.layout.map(|(path, l)| persist::Persist::new(path, l)),
            save_warned: false,
            zoom_changed: Instant::now(),
            overlays: Overlays::default(),
            dock: dock::DockReveal::new(0.0),
            light: None,
            nudge: None,
            nudge_key: None,
            backdrop: backdrop::Backdrop::default(),
            sky: sky::SkyState::default(),
            audio: None,
            peers: peers::Peers::default(),
            interact: Interact::default(),
            hover: Hit::None,
            last_down: None,
            cursor: CursorKind::Default,
            cell_aspect: DEFAULT_CELL_ASPECT,
            window_focused: true,
            err_n: 0,
            service_dead: false,
            clip_warned: HashSet::new(),
            want_focus: None,
            scale_capture: None,
            fullscreen: None,
            fs_exit: false,
            font_px: None,
            fs_btn: None,
            term_fwd: None,
            last_pos: Vec2::default(),
            btn_held: false,
            scroll_latch: None,
            focus_retry: HashMap::new(),
            changed: true,
            // Tests (no tiles) don't spawn `date`.
            utc_offset: if o.spawn_tiles { local_utc_offset() } else { 0 },
            cfg: o.config,
        };
        c.overlays.dock_open = c.dock.value();
        c.sync_font_base();
        // shortcut: three toasts at most, the rest is in the log; upgrade with a warnings panel.
        let n = o.warnings.len();
        for (i, w) in o.warnings.into_iter().take(3).enumerate() {
            let title = if i == 2 && n > 3 {
                format!("Config: {} more warnings — see the log", n - 2)
            } else {
                format!("Config: {w}")
            };
            // main.rs already logged every warning.
            c.push_error_toast(0, title);
        }
        c
    }

    pub fn set_viewport(&mut self, logical: Vec2) {
        self.changed = true;
        self.viewport = logical;
        self.auto_fit();
        // A full-screen terminal follows the window, like any terminal.
        if let Some((k, _)) = self.fullscreen.clone() {
            let g = self.fullscreen_grid();
            self.set_term_grid(&k, g);
        }
    }

    pub fn pump(&mut self) -> Vec<Effect> {
        let mut evs = Vec::new();
        let mut dead = false;
        if let Some(s) = &self.svc {
            loop {
                match s.events.try_recv() {
                    Ok(ev) => evs.push(ev),
                    Err(crossbeam_channel::TryRecvError::Empty) => break,
                    Err(crossbeam_channel::TryRecvError::Disconnected) => {
                        dead = true;
                        break;
                    }
                }
            }
        }
        for ev in evs {
            self.apply_event(ev);
        }
        if dead {
            self.service_died();
        }
        self.pump_audio();
        let mut fx = Vec::new();
        self.pump_tiles(&mut fx);
        fx
    }

    /// True if anything visible may have changed since the last call (a host view that
    /// differs from the last one, terminal output, input); resets the flag.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        self.step(dt)
    }

    pub fn scene(&mut self) -> Scene {
        self.with_ui(tc_ui::build_scene)
    }

    pub fn prepare_render(&mut self, r: &mut Renderer, gpu: &Gpu, scale: f32) {
        self.render_terms(r, gpu, scale);
    }

    pub fn on_key(&mut self, k: KeyInput) -> Vec<Effect> {
        self.changed = true;
        self.key(k)
    }

    pub fn on_paste(&mut self, text: String) {
        self.changed = true;
        self.paste(&text);
    }

    pub fn on_pointer(&mut self, p: PointerInput) -> Vec<Effect> {
        self.changed = true;
        self.pointer(p)
    }

    pub fn on_scroll(&mut self, pos: Vec2, input: ScrollInput, mods: Mods) -> Vec<Effect> {
        self.changed = true;
        self.scroll(pos, input, mods)
    }

    pub fn on_pinch(&mut self, pos: Vec2, delta: f32) {
        self.changed = true;
        if self.fullscreen.is_some() {
            return;
        }
        self.zoom_at(pos, 1.0 + delta);
    }

    pub fn on_window_focus(&mut self, focused: bool) {
        self.changed = true;
        self.window_focused = focused;
        if !focused {
            // No Up will arrive: end drags and release a held terminal button.
            let intents = self.abort_pointer();
            let mut fx = Vec::new();
            for i in intents {
                self.apply(i, &mut fx);
            }
            if let (Some(button), Some((k, _))) = (self.fs_btn.take(), self.fullscreen.clone()) {
                let w = self.view().to_world(self.last_pos, self.viewport);
                self.terminal_pointer(&k, PtrKind::Release, w, button, Mods::default(), 1, &mut fx);
            }
        }
        if focused {
            // Resume or network-back: probe offline hosts now instead of waiting out the backoff.
            let now = self.now();
            let offline: Vec<HostId> = self
                .m
                .hosts
                .iter()
                .filter(|v| matches!(v.state, tc_types::HostState::Offline { .. }))
                .map(|v| v.id)
                .filter(|h| {
                    self.focus_retry
                        .get(h)
                        .is_none_or(|t| now - t >= FOCUS_RETRY_SECS)
                })
                .collect();
            for h in offline {
                self.focus_retry.insert(h, now);
                self.send(TmuxCmd::Retry(h));
            }
        }
    }

    /// Makes the background react to this computer's sound. Only the window calls it, so
    /// snapshots and tests don't depend on what is playing.
    pub fn start_audio(&mut self) {
        if self.cfg.reduce_motion {
            return;
        }
        match Audio::start(self.wake.clone()) {
            Ok(a) => self.audio = Some(a),
            Err(e) => self.report_error(e),
        }
    }

    /// How often to redraw when nothing else asks for it; `None` = never.
    pub fn background_period(&self) -> Option<Duration> {
        if self.cfg.reduce_motion {
            None
        } else if self.sky.live() && self.fullscreen.is_none() {
            Some(SOUND_TICK)
        } else {
            Some(IDLE_TICK)
        }
    }

    /// Idempotent; also runs on drop.
    pub fn shutdown(&mut self) {
        self.audio = None;
        self.save_layout(true);
        if let Some(s) = self.svc.take() {
            let _ = s.cmds.send(TmuxCmd::Shutdown);
        }
        self.shutdown_tiles();
    }

    #[doc(hidden)]
    pub fn inject(&mut self, ev: TmuxEvent) {
        self.apply_event(ev);
    }

    #[doc(hidden)]
    pub fn tiles_for_test(&self) -> &HashMap<SessionKey, Rect> {
        &self.m.tiles_now
    }

    #[doc(hidden)]
    pub fn toasts_for_test(&self) -> &[Toast] {
        &self.overlays.toasts
    }

    #[doc(hidden)]
    pub fn camera_for_test(&self) -> Camera {
        self.camera
    }
}

impl Drop for AppCore {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// `date +%z` output (`+0530`) as seconds east of UTC.
fn parse_utc_offset(s: &str) -> Option<i32> {
    let s = s.trim();
    let sign = match s.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let d = &s[1..];
    if d.len() != 4 || !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m): (i32, i32) = (d[..2].parse().ok()?, d[2..].parse().ok()?);
    Some(sign * (h * 3600 + m * 60))
}

/// shortcut: read once at start, so a DST change shows after a restart; re-read hourly if it bites.
fn local_utc_offset() -> i32 {
    let out = std::process::Command::new("date").arg("+%z").output();
    let off = out
        .ok()
        .and_then(|o| parse_utc_offset(&String::from_utf8_lossy(&o.stdout)));
    off.unwrap_or_else(|| {
        log::warn!("couldn't read the local UTC offset from `date +%z`; the clock shows UTC");
        0
    })
}

// Shared helpers used by the submodules.
impl AppCore {
    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn send(&mut self, cmd: TmuxCmd) {
        #[cfg(test)]
        self.sent.push(cmd.clone());
        if self.service_dead {
            return;
        }
        if self.svc.as_ref().is_some_and(|s| s.cmds.send(cmd).is_err()) {
            self.service_died();
        }
    }

    fn pump_audio(&mut self) {
        let Some(a) = &self.audio else { return };
        let ended = loop {
            match a.frames.try_recv() {
                Ok(f) => {
                    self.sky.hear(&f);
                    self.changed |= f.iter().any(|&v| v > 0.0);
                }
                Err(e) => break e == crossbeam_channel::TryRecvError::Disconnected,
            }
        };
        if ended {
            self.audio = None;
            self.report_error("cava stopped, so the background no longer reacts to sound".into());
        }
    }

    fn service_died(&mut self) {
        self.changed = true;
        if !std::mem::replace(&mut self.service_dead, true) {
            log::error!("tmux service stopped");
            self.push_error_toast(0, "tmux service stopped — restart tmuxcanvas".into());
        }
    }

    /// A failure the user hit outside any host (clipboard, URL opener).
    pub fn report_error(&mut self, title: String) {
        self.changed = true;
        self.error_toast(0, title)
    }

    /// Saves tile places and the camera when they changed; `force` skips the once-a-second limit.
    /// shortcut: with reduced motion an idle change is saved on the next frame or on quit; give
    /// `Persist` a deadline in `next_deadline` if that loses something.
    fn save_layout(&mut self, force: bool) {
        let now = self.now();
        // An auto-fitted view isn't a choice: the next run fits again.
        let camera = self.cam_touched.then(|| self.cam_target());
        let Some(p) = &mut self.persist else { return };
        if let Err(e) = p.save(&self.m, camera, now, force) {
            log::error!("can't save the layout: {e}");
            if !std::mem::replace(&mut self.save_warned, true) {
                self.push_error_toast(0, format!("Can't save the layout: {e}"));
            }
        }
    }

    fn modifier_label(&self) -> String {
        let m = self.cfg.modifier;
        let parts = [
            (m.ctrl, "Ctrl"),
            (m.alt, "Alt"),
            (m.shift, "Shift"),
            (m.logo, "Super"),
        ];
        let v: Vec<&str> = parts.iter().filter(|p| p.0).map(|p| p.1).collect();
        v.join("+")
    }

    /// Runs `f` with the current UI input (the same one drawing and hit testing use).
    fn with_ui<R>(&self, f: impl FnOnce(&UiInput) -> R) -> R {
        let drag = self.interact.visual();
        let label = self.modifier_label();
        let unix_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let links = self.peers.links();
        let flights = self.peers.flights(self.now());
        let phase = if self.cfg.reduce_motion {
            0.25
        } else {
            ((self.now() / 6.0) % 1.0) as f32
        };
        let focus_light = self.light.as_ref().map(|l| FocusLight {
            rect: l.value(),
            phase,
        });
        // The focused tile's name when keys go to a tile that is (nearly) off screen.
        let typing_into = self
            .m
            .focus
            .as_ref()
            .filter(|_| self.fullscreen.is_none())
            .and_then(|k| {
                let tile = *self.m.tiles_now.get(k)?;
                let r = self.view().rect_to_screen(tile, self.viewport);
                let w = (r.right().min(self.viewport.x) - r.x.max(0.0)).max(0.0);
                let h = (r.bottom().min(self.viewport.y) - r.y.max(0.0)).max(0.0);
                if w * h >= 0.2 * r.w * r.h {
                    return None;
                }
                self.m.session(k).map(|s| s.label().to_owned())
            });
        let ui = UiInput {
            theme: &self.cfg.theme,
            camera: self.view(),
            viewport: self.viewport,
            now: self.now(),
            unix_now,
            utc_offset: self.utc_offset,
            hosts: &self.m.hosts,
            frames: &self.m.frames_now,
            tiles: &self.m.tiles_now,
            slots: &self.m.slots,
            order: &self.m.order,
            free: &self.m.free,
            last_lines: &self.m.last_lines,
            choices: &self.m.choices,
            drafts: &self.m.drafts,
            cell_aspect: self.cell_aspect,
            tile_cols: self.default_cols(),
            focus: self.m.focus.as_ref(),
            selection: &self.m.selection,
            hover: &self.hover,
            focus_light,
            drag: drag.as_ref(),
            overlays: &self.overlays,
            reduce_motion: self.cfg.reduce_motion,
            anim: &self.m.anim,
            hooks: &self.m.hooks,
            modifier_label: &label,
            fullscreen: self.fullscreen.as_ref().map(|f| &f.0),
            fs_exit: self.fs_exit,
            hidden: &self.m.hidden,
            host_since: &self.m.host_since,
            typing_into: typing_into.as_deref(),
            links: &links,
            flights: &flights,
        };
        f(&ui)
    }

    fn hit_at(&self, p: Vec2) -> Hit {
        self.with_ui(|ui| tc_ui::hit_test(ui, p))
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use super::*;
    use tc_types::{AgentStatus, HostState, HostView, SessionInfo, WindowInfo};

    pub fn test_opts() -> CoreOpts {
        // Created by `tc_tmux::start`; no host uses it. One fixed dir so runs leave no litter.
        let dir = std::env::temp_dir().join("tc-core-unit");
        CoreOpts {
            config: Config::default(),
            hosts: vec![],
            ssh: SshOpts {
                control_dir: dir,
                connect_timeout: 5,
                local_env: vec![],
            },
            spawn_tiles: false,
            warnings: vec![],
            layout: None,
        }
    }

    pub fn core() -> AppCore {
        let mut c = AppCore::new(test_opts(), Arc::new(|| {}));
        c.set_viewport(Vec2::new(1600.0, 1000.0));
        c
    }

    pub fn key(h: HostId, i: usize) -> SessionKey {
        SessionKey {
            host: h,
            id: format!("${i}"),
        }
    }

    pub fn session(h: HostId, i: usize, name: &str, status: AgentStatus) -> SessionInfo {
        SessionInfo {
            key: key(h, i),
            name: name.into(),
            cols: 80,
            rows: 25,
            windows: vec![WindowInfo {
                id: format!("@{i}"),
                index: 0,
                name: "sh".into(),
                active: true,
                cols: 80,
                rows: 25,
            }],
            active_pane: format!("%{i}"),
            command: "sh".into(),
            status,
            task: String::new(),
            since: None,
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

    pub fn host(h: HostId, sessions: Vec<SessionInfo>) -> TmuxEvent {
        TmuxEvent::Host(HostView {
            id: h,
            name: if h == 0 {
                "localhost".into()
            } else {
                format!("host{h}")
            },
            state: HostState::Online,
            sessions,
            usage: Vec::new(),
        })
    }

    /// Host `h` with sessions $0..$n named s0.., no status.
    pub fn plain(h: HostId, n: usize) -> TmuxEvent {
        host(
            h,
            (0..n)
                .map(|i| session(h, i, &format!("s{i}"), AgentStatus::None))
                .collect(),
        )
    }

    /// All springs snapped, then the docks shut (the ticks may have seen the camera move).
    pub fn settle(c: &mut AppCore) {
        for _ in 0..100 {
            c.tick(0.05);
        }
        c.dock.close();
        c.overlays.dock_open = c.dock.value();
    }

    pub fn near_cam(a: Camera, b: Camera) -> bool {
        (a.zoom - b.zoom).abs() / b.zoom < 0.01 && (a.center - b.center).len() * b.zoom < 2.0
    }

    /// First screen point over tile `k`'s screen rect whose hit matches `pred`.
    pub fn find_hit(c: &AppCore, k: &SessionKey, pred: impl Fn(&Hit) -> bool) -> Vec2 {
        let r = c.camera.rect_to_screen(c.m.tiles_now[k], c.viewport);
        let mut y = r.y.max(0.0);
        while y < r.bottom().min(c.viewport.y) {
            let mut x = r.x.max(0.0);
            while x < r.right().min(c.viewport.x) {
                let p = Vec2::new(x, y);
                if pred(&c.hit_at(p)) {
                    return p;
                }
                x += 1.0;
            }
            y += 1.0;
        }
        panic!("no matching hit over {k:?}");
    }

    pub fn click(c: &mut AppCore, p: Vec2, mods: Mods) -> Vec<Effect> {
        let mut fx = c.on_pointer(PointerInput::Move { pos: p, mods });
        fx.extend(c.on_pointer(PointerInput::Down {
            pos: p,
            button: Button::Left,
            mods,
        }));
        fx.extend(c.on_pointer(PointerInput::Up {
            pos: p,
            button: Button::Left,
            mods,
        }));
        fx
    }

    pub fn app_mods() -> Mods {
        Config::default().modifier
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::*;
    use super::*;
    use tc_types::AgentStatus;

    #[test]
    fn identical_host_view_is_not_a_change() {
        let mut c = core();
        c.inject(plain(0, 2));
        assert!(c.take_changed());
        c.inject(plain(0, 2));
        assert!(!c.take_changed());
    }

    #[test]
    fn changed_host_view_marks_changed() {
        let mut c = core();
        c.inject(plain(0, 2));
        c.take_changed();
        let mut ss: Vec<_> = (0..2)
            .map(|i| session(0, i, &format!("s{i}"), AgentStatus::None))
            .collect();
        ss[1].status = AgentStatus::Asking;
        c.inject(host(0, ss));
        assert!(c.take_changed());
    }

    #[test]
    fn input_marks_changed() {
        let mut c = core();
        c.take_changed();
        assert!(!c.take_changed());
        c.on_pointer(PointerInput::Move {
            pos: Vec2::new(5.0, 5.0),
            mods: Mods::default(),
        });
        assert!(c.take_changed());
    }

    /// `script` in place of cava.
    fn fake_cava(script: &str) -> Audio {
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg(script);
        Audio::spawn(cmd, Arc::new(|| {})).unwrap()
    }

    /// Pumps until `done`, at most 5 s.
    fn pump_until(c: &mut AppCore, done: impl Fn(&AppCore) -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done(c) {
            assert!(Instant::now() < end, "timed out");
            c.pump();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    const LOUD: &str = "head -c 40 /dev/zero | tr '\\0' '\\377'";

    #[test]
    fn sound_marks_changed() {
        let mut c = core();
        // With no hosts the service ends, and every pump after that marks a change.
        c.svc = None;
        c.take_changed();
        c.audio = Some(fake_cava("head -c 40 /dev/zero; exec sleep 60"));
        let end = Instant::now() + Duration::from_secs(5);
        while c.audio.as_ref().unwrap().frames.is_empty() {
            assert!(Instant::now() < end, "no frame");
            std::thread::yield_now();
        }
        c.pump();
        assert!(!c.take_changed(), "silence draws nothing");
        c.audio = Some(fake_cava(&format!("{LOUD}; exec sleep 60")));
        pump_until(&mut c, |c| c.sky.live());
        assert!(c.take_changed());
    }

    #[test]
    fn cava_ending_reports_once_and_fades_out() {
        let mut c = core();
        c.audio = Some(fake_cava(LOUD));
        pump_until(&mut c, |c| c.audio.is_none());
        c.tick(1.0 / 30.0);
        assert!(c.overlays.sky.bars[0] > 0.3, "eases in, lit within a frame");
        assert_eq!(c.overlays.sky.falling.len(), 1);
        for _ in 0..150 {
            c.pump();
            c.tick(1.0 / 30.0);
        }
        assert_eq!(c.overlays.sky, tc_types::Sky::default());
        let told = |t: &&Toast| t.title.contains("cava stopped");
        assert_eq!(c.overlays.toasts.iter().filter(told).count(), 1);
    }

    #[test]
    fn reduced_motion_never_starts_audio() {
        let mut c = core();
        c.cfg.reduce_motion = true;
        c.start_audio();
        assert!(c.audio.is_none() && c.overlays.toasts.is_empty());
        assert_eq!(c.background_period(), None);
    }

    #[test]
    fn full_screen_keeps_the_slow_tick() {
        let mut c = core();
        assert_eq!(c.background_period(), Some(Duration::from_millis(100)));
        c.sky.hear(&[1.0; tc_types::BARS]);
        assert_eq!(c.background_period(), Some(Duration::from_millis(16)));
        c.fullscreen = Some((key(0, 0), (80, 25)));
        assert_eq!(c.background_period(), Some(Duration::from_millis(100)));
    }

    #[test]
    fn config_warnings_become_toasts() {
        let mut o = test_opts();
        o.warnings = vec!["theme.asking is not a color".into()];
        let c = AppCore::new(o, Arc::new(|| {}));
        assert!(
            c.toasts_for_test()
                .iter()
                .any(|t| t.title == "Config: theme.asking is not a color")
        );
    }

    #[test]
    fn many_config_warnings_are_summarised() {
        let mut o = test_opts();
        o.warnings = (0..5).map(|i| format!("w{i}")).collect();
        let c = AppCore::new(o, Arc::new(|| {}));
        let t: Vec<_> = c
            .toasts_for_test()
            .iter()
            .map(|t| t.title.as_str())
            .collect();
        assert_eq!(t.len(), 3);
        assert!(t.contains(&"Config: 3 more warnings — see the log"));
    }

    #[test]
    fn dead_service_makes_one_toast() {
        let mut c = core();
        // A service whose far ends are gone, as after a crash of the service threads.
        let (cmds, _) = crossbeam_channel::unbounded();
        let (_, events) = crossbeam_channel::unbounded();
        c.svc = Some(TmuxService { cmds, events });
        c.send(TmuxCmd::Retry(0));
        c.send(TmuxCmd::Retry(0));
        let n = |c: &AppCore| {
            c.toasts_for_test()
                .iter()
                .filter(|t| t.title.contains("tmux service stopped"))
                .count()
        };
        assert_eq!(n(&c), 1);
        c.pump();
        assert_eq!(n(&c), 1);
    }

    #[test]
    fn dead_event_channel_makes_one_toast() {
        let mut c = core();
        let (cmds, _keep) = crossbeam_channel::unbounded();
        let (_, events) = crossbeam_channel::unbounded();
        c.svc = Some(TmuxService { cmds, events });
        c.pump();
        c.pump();
        let n = c
            .toasts_for_test()
            .iter()
            .filter(|t| t.title.contains("tmux service stopped"))
            .count();
        assert_eq!(n, 1);
    }

    #[test]
    fn badge_only_when_focus_is_off_screen() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        let k = key(0, 0);
        c.focus(&k);
        let typing = |c: &AppCore| c.with_ui(|ui| ui.typing_into.map(str::to_owned));
        c.camera.center = c.m.tiles_now[&k].center();
        assert_eq!(typing(&c), None);
        c.camera.center = Vec2::new(1.0e6, 1.0e6);
        assert_eq!(typing(&c), Some("s0".to_owned()));
        c.camera.center = c.m.tiles_now[&k].center();
        assert_eq!(typing(&c), None);
    }

    #[test]
    fn focus_in_retries_offline_hosts() {
        let mut c = core();
        let mut h = match host(1, vec![]) {
            TmuxEvent::Host(v) => v,
            _ => unreachable!(),
        };
        h.state = tc_types::HostState::Offline { error: "x".into() };
        c.inject(TmuxEvent::Host(h));
        c.inject(plain(2, 1));
        c.sent.clear();
        c.on_window_focus(true);
        assert!(c.sent.contains(&TmuxCmd::Retry(1)));
        assert!(!c.sent.contains(&TmuxCmd::Retry(2)));
    }

    #[test]
    fn focus_in_retry_is_rate_limited() {
        let mut c = core();
        let mut h = match host(1, vec![]) {
            TmuxEvent::Host(v) => v,
            _ => unreachable!(),
        };
        h.state = tc_types::HostState::Offline { error: "x".into() };
        c.inject(TmuxEvent::Host(h));
        let retries = |c: &mut AppCore| {
            c.sent.clear();
            c.on_window_focus(false);
            c.on_window_focus(true);
            c.sent.iter().filter(|s| **s == TmuxCmd::Retry(1)).count()
        };
        assert_eq!(retries(&mut c), 1);
        assert_eq!(
            retries(&mut c),
            0,
            "an alt-tab right after does not re-probe"
        );
        // 30 s later it does.
        *c.focus_retry.get_mut(&1).unwrap() -= FOCUS_RETRY_SECS;
        assert_eq!(retries(&mut c), 1);
    }

    #[test]
    fn utc_offset_parses_date_output() {
        assert_eq!(parse_utc_offset("+0530\n"), Some(19800));
        assert_eq!(parse_utc_offset("-0800"), Some(-28800));
        assert_eq!(parse_utc_offset("+0000"), Some(0));
        for bad in ["", "garbage", "+05:30", "0530", "+053", "-08000", "+0é30"] {
            assert_eq!(parse_utc_offset(bad), None, "{bad:?}");
        }
    }
}
