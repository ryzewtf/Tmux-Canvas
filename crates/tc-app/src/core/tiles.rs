//! Tile lifecycle: spawn, resize to follow the session, respawn on exit, drop, terminal render prep.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use tc_layout::{content_rect, fit_rows, letterbox, tile_card_alpha};
use tc_render::{Gpu, Renderer};
use tc_term::scroll::ScrollAccum;
use tc_term::text::{last_lines, prompt_choices, screen_lines};
use tc_term::{Tile, TileEvent};
use tc_tmux::{SLOT0_TILES, TILES_PER_MASTER};
use tc_types::{AgentStatus, HostId, HostState, Rect, SessionKey, Spawn, TmuxCmd, Vec2};
use tc_ui::input::Toast;
use tc_ui::toasts::MAX_TOASTS;

/// Screen lines kept per tile for its summary card, which shows as many as fit.
const CARD_LINES: usize = 16;

use super::model::LOGIN;
use super::{AppCore, Effect};

const RESPAWN_DELAY: Duration = Duration::from_secs(1);
/// A login tile asks its host to probe again this long after it opens, so auth that needs no
/// typing (key, agent) goes Online without the user typing `exit`.
const LOGIN_RETRY: Duration = Duration::from_secs(3);
/// How long a bell toast stays.
const BELL_SECS: f64 = 6.0;
/// At most this many respawns per minute [call].
const RESPAWNS_PER_MIN: usize = 5;
/// Past that, one retry a minute: a tile whose own ssh master died recovers while its host
/// stays Online.
const GAVE_UP_RETRY: Duration = Duration::from_secs(60);
const LINES_EVERY: Duration = Duration::from_millis(250);
/// Login tiles' PTY size.
const LOGIN_SIZE: (u16, u16) = (100, 30);

pub(super) struct TileRt {
    pub tile: Option<Tile>,
    /// Generation of the live child; events from older ones are ignored.
    epoch: u64,
    exits: Vec<Instant>,
    respawn_at: Option<Instant>,
    pub scroll: ScrollAccum,
    lines_at: Option<Instant>,
    /// When the app itself last gave this tile a grid (see `want_grid`).
    grid_set_at: Option<Instant>,
    /// `fit_to_tile`: the columns the tile has when it follows no other client (opening
    /// width, or the text size the user picked).
    own_cols: u16,
    /// ssh master this tile attaches through (`HostSpec::attach`); 0 for login tiles.
    slot: usize,
    /// A login tile whose ssh ended: kept so its last screen can be read.
    pub exited: bool,
    /// Hit `RESPAWNS_PER_MIN` and toasted; cleared once a respawn stays up.
    gave_up: bool,
}

pub(super) struct Tiles {
    pub map: HashMap<SessionKey, TileRt>,
    tx: Sender<(SessionKey, u64, TileEvent)>,
    rx: Receiver<(SessionKey, u64, TileEvent)>,
    epoch: u64,
    /// Keys whose cached textures `prepare_render` must drop.
    removed: Vec<SessionKey>,
    /// Hosts whose last view was Online, to spot the transition into Online.
    online: HashSet<HostId>,
    /// The renderer's `next_redraw` after the last frame.
    redraw_at: Option<Instant>,
}

impl Default for Tiles {
    fn default() -> Tiles {
        let (tx, rx) = unbounded();
        Tiles {
            map: HashMap::new(),
            tx,
            rx,
            epoch: 0,
            removed: Vec::new(),
            online: HashSet::new(),
            redraw_at: None,
        }
    }
}

/// How long after the app itself resized a tile the follow rule stays off.
const FOLLOW_GRACE: Duration = Duration::from_secs(2);

/// The grid a live tile should have after a host view. `session` is tmux's size for it,
/// `elsewhere` whether another client (or `resize-window`) sizes it too, `own` the tile's own
/// grid. `fit_to_tile`: a window larger than `own` that another client sized is followed
/// exactly, so tmux doesn't show a cropped corner; otherwise, and once that client leaves,
/// the tile has its own grid again. `recent` (we resized the tile ourselves a moment ago,
/// e.g. leaving full screen) means a big size is our own stale one: no following. Without
/// `fit_to_tile` the tile takes its session's size.
fn want_grid(
    fit: bool,
    session: (u16, u16),
    elsewhere: bool,
    recent: bool,
    own: (u16, u16),
) -> (u16, u16) {
    if !fit {
        return session;
    }
    let fits = session.0 <= own.0 && session.1 <= own.1;
    if fits || recent || !elsewhere {
        own
    } else {
        session
    }
}

impl AppCore {
    /// When the event loop must wake next on its own; `None` = no timer pending.
    pub fn next_deadline(&self) -> Option<Instant> {
        let respawn = self.rt.map.values().filter_map(|rt| rt.respawn_at).min();
        let dock = self.dock.deadline();
        let dock = dock.map(|t| self.start + Duration::from_secs_f64(t));
        respawn
            .into_iter()
            .chain(self.rt.redraw_at)
            .chain(dock)
            .min()
    }

    /// The grid a session tile's terminal should have. `fit_to_tile`: keep the columns and
    /// fill the tile's shape (tmux then fits the window to it). Else: the session's size.
    fn tile_grid(&self, cols: u16, rows: u16) -> (u16, u16) {
        if self.cfg.fit_to_tile {
            (cols, fit_rows(cols, self.cell_aspect))
        } else {
            (cols, rows)
        }
    }

    /// Columns a new tile opens with: a terminal as wide as the window at the font size, so
    /// zooming into the tile shows normal text and the overview shows small text (or cards).
    pub(super) fn default_cols(&self) -> u16 {
        if self.viewport.x > 0.0 {
            self.fullscreen_grid().0
        } else {
            80
        }
    }

    /// A new tile's grid: `tile_grid`, at least `default_cols` wide with `fit_to_tile`, so a
    /// small client (e.g. a phone) that was latest when it opened can't leave it that narrow.
    fn open_grid(&self, cols: u16, rows: u16) -> (u16, u16) {
        let min = if self.cfg.fit_to_tile {
            self.default_cols()
        } else {
            0
        };
        self.tile_grid(cols.max(min), rows)
    }

    /// The grid for respawning tile `k`: the window's while it is full screen; with
    /// `fit_to_tile`, the columns it had (the session may still be at a size we gave it, e.g.
    /// full screen's); else its session's.
    fn respawn_grid(&self, k: &SessionKey, cols: u16, rows: u16) -> (u16, u16) {
        if self.fullscreen.as_ref().is_some_and(|f| f.0 == *k) {
            return self.fullscreen_grid();
        }
        match self.rt.map.get(k) {
            Some(rt) if self.cfg.fit_to_tile => self.tile_grid(rt.own_cols, rows),
            _ => self.open_grid(cols, rows),
        }
    }

    /// Line height in px: `[font] size` (default 18), at least 4.
    pub(super) fn line_px(&self) -> f32 {
        const LINE_PX: f32 = 18.0;
        self.font_px
            .or(self.cfg.font_size)
            .unwrap_or(LINE_PX)
            .max(4.0)
    }

    /// A plain terminal's grid for the window: `[font] size` (default 18 px) lines, cells of
    /// the measured aspect.
    pub(super) fn fullscreen_grid(&self) -> (u16, u16) {
        let line = self.line_px();
        let cols = (self.viewport.x / (line * self.cell_aspect))
            .floor()
            .max(20.0) as u16;
        let rows = (self.viewport.y / line).floor().max(5.0) as u16;
        (cols, rows)
    }

    /// Gives tile `k`'s terminal this grid (its PTY size; tmux fits the window to it).
    pub(super) fn set_term_grid(&mut self, k: &SessionKey, g: (u16, u16)) {
        if let Some(rt) = self.rt.map.get_mut(k) {
            rt.grid_set_at = Some(Instant::now());
            if let Some(t) = rt.tile.as_mut()
                && t.size() != g
            {
                t.resize(g.0, g.1);
            }
        }
        self.m.anim.entry(k.clone()).or_default().grid = Some(g);
    }

    /// Ctrl + "+" (step 1), "-" (-1) or "0" (0): bigger, smaller or default text in the
    /// focused terminal, like a terminal app. Full screen: the font size. A tile
    /// (`fit_to_tile`): fewer or more columns in the same space; default is `default_cols`.
    pub(super) fn text_size(&mut self, step: i8) {
        const STEP: f32 = 1.1;
        let Some(k) = self.m.focus.clone().filter(|k| k.id != LOGIN) else {
            return;
        };
        if self.fullscreen.as_ref().is_some_and(|f| f.0 == k) {
            self.font_px = match step {
                0 => None,
                s => Some((self.line_px() * STEP.powi(s.signum().into())).clamp(8.0, 72.0)),
            };
            let g = self.fullscreen_grid();
            self.set_term_grid(&k, g);
        } else if self.cfg.fit_to_tile {
            let cols = self.grid_of(&k).0 as f32;
            let c = match step {
                0 => self.default_cols(),
                s => (cols / STEP.powi(s.signum().into()))
                    .round()
                    .clamp(20.0, 500.0) as u16,
            };
            if let Some(rt) = self.rt.map.get_mut(&k) {
                rt.own_cols = c;
            }
            let g = self.tile_grid(c, 0);
            self.set_term_grid(&k, g);
        }
    }

    /// Fills the window with tile `k`'s terminal.
    pub(super) fn enter_fullscreen(&mut self, k: &SessionKey) {
        if self.fullscreen.is_some() || k.id == LOGIN || !self.m.rects.contains_key(k) {
            return;
        }
        let saved = self.grid_of(k);
        self.focus(k);
        self.overlays.menu = None;
        self.overlays.rename = None;
        self.fullscreen = Some((k.clone(), saved));
        let g = self.fullscreen_grid();
        self.set_term_grid(k, g);
    }

    /// Back to the canvas; the tile gets its grid back.
    pub(super) fn exit_fullscreen(&mut self) {
        if let Some((k, saved)) = self.fullscreen.take() {
            self.fs_exit = false;
            self.fs_btn = None;
            if saved != (0, 0) {
                self.set_term_grid(&k, saved);
            }
        }
    }

    /// The grid a tile shows: its terminal's, else its session's, else none (0x0).
    pub(super) fn grid_of(&self, k: &SessionKey) -> (u16, u16) {
        self.m
            .anim
            .get(k)
            .and_then(|a| a.grid)
            .or_else(|| self.m.session(k).map(|s| (s.cols, s.rows)))
            .unwrap_or((0, 0))
    }

    /// After a host view: spawn tiles for its listed sessions, resize to follow, never more.
    pub(super) fn sync_tiles(&mut self, h: HostId) {
        let Some(v) = self.m.host(h) else { return };
        if v.state != HostState::Online {
            self.rt.online.remove(&h);
            return;
        }
        let sessions: Vec<_> = v
            .sessions
            .iter()
            .map(|s| (s.key.clone(), s.cols, s.rows, s.sized_elsewhere))
            .collect();
        let came_online = self.rt.online.insert(h);
        if came_online {
            // Tiles that gave up respawning get a fresh start; `pump_tiles` respawns them.
            let now = Instant::now();
            for (k, ..) in &sessions {
                if let Some(rt) = self.rt.map.get_mut(k)
                    && rt.tile.is_none()
                    && (rt.respawn_at.is_none() || rt.gave_up)
                {
                    rt.exits.clear();
                    rt.gave_up = false;
                    rt.respawn_at = Some(now);
                }
            }
            (self.wake)();
        }
        // Hidden sessions keep no PTY.
        let mut shown = Vec::with_capacity(sessions.len());
        for s in sessions {
            if !self.m.is_hidden(&s.0) {
                shown.push(s);
            } else if self.rt.map.contains_key(&s.0) {
                self.drop_tile(&s.0);
            }
        }
        // Logged in: the login tile has done its job.
        let login = SessionKey {
            host: h,
            id: LOGIN.into(),
        };
        if self.rt.map.contains_key(&login) {
            self.drop_tile(&login);
            self.m.forget(&login);
            self.m.relayout(self.cfg.reduce_motion);
        }
        if !self.spawn_tiles {
            return;
        }
        let Some(spec) = self.specs.iter().find(|s| s.id == h).cloned() else {
            return;
        };
        let fit = self.cfg.fit_to_tile;
        let full = self.fullscreen.as_ref().map(|f| f.0.clone());
        for (k, cols, rows, elsewhere) in shown {
            // A full-screen terminal keeps the window's grid until it leaves full screen.
            if full.as_ref() == Some(&k) {
                continue;
            }
            let live = self.rt.map.get(&k).and_then(|rt| {
                let recent = rt.grid_set_at.is_some_and(|t| t.elapsed() < FOLLOW_GRACE);
                rt.tile.as_ref().map(|t| (t.size(), recent, rt.own_cols))
            });
            match live {
                Some((now, recent, own_cols)) => {
                    // Fit: the tile keeps its own columns; rows follow only a new cell aspect
                    // (`want_grid` has the follow rule). Else the only reason a tile
                    // resizes: its session's client size changed.
                    let own = self.tile_grid(own_cols, now.1);
                    let want = want_grid(fit, (cols, rows), elsewhere, recent, own);
                    if now != want
                        && let Some(t) = self.rt.map.get_mut(&k).and_then(|rt| rt.tile.as_mut())
                    {
                        t.resize(want.0, want.1);
                        self.m.anim.entry(k.clone()).or_default().grid = Some(want);
                    }
                }
                None if !self.rt.map.contains_key(&k) => {
                    let slot = self.free_slot(h);
                    let sp = spec.attach(&k.id, fit, slot, &self.ssh);
                    let (c, r) = self.open_grid(cols, rows);
                    self.spawn_tile(&k, &sp, c, r, slot);
                }
                // A dead tile waiting to respawn: `pump_tiles` owns it.
                None => {}
            }
        }
    }

    /// The smallest ssh master slot with room for another tile of host `h`: `SLOT0_TILES` on
    /// the warm slot 0, `TILES_PER_MASTER` on the others (map entries are live or respawning).
    fn free_slot(&self, h: HostId) -> usize {
        (0..)
            .find(|&n| {
                let used = self
                    .rt
                    .map
                    .iter()
                    .filter(|(k, rt)| k.host == h && rt.slot == n);
                used.count()
                    < if n == 0 {
                        SLOT0_TILES
                    } else {
                        TILES_PER_MASTER
                    }
            })
            .expect("unbounded range")
    }

    pub(super) fn spawn_tile(
        &mut self,
        k: &SessionKey,
        sp: &Spawn,
        cols: u16,
        rows: u16,
        slot: usize,
    ) {
        self.rt.epoch += 1;
        let epoch = self.rt.epoch;
        let (tx, wake, key) = (self.rt.tx.clone(), self.wake.clone(), k.clone());
        let on_event = Arc::new(move |ev: TileEvent| {
            if ev != TileEvent::Wakeup {
                let _ = tx.send((key.clone(), epoch, ev));
            }
            wake();
        });
        let line_px = 16.0;
        let rt = self.rt.map.entry(k.clone()).or_insert_with(|| TileRt {
            tile: None,
            epoch,
            exits: Vec::new(),
            respawn_at: None,
            scroll: ScrollAccum::new(line_px),
            lines_at: None,
            grid_set_at: None,
            own_cols: cols,
            slot,
            exited: false,
            gave_up: false,
        });
        rt.epoch = epoch;
        rt.respawn_at = None;
        rt.exited = false;
        match Tile::spawn(sp, cols, rows, on_event) {
            Ok(t) => {
                rt.tile = Some(t);
                if k.id != LOGIN {
                    self.m.anim.entry(k.clone()).or_default().grid = Some((cols, rows));
                }
            }
            Err(e) => {
                let name = self.m.session(k).map_or(k.id.clone(), |s| s.name.clone());
                self.error_toast(k.host, format!("Couldn't start a terminal for {name}: {e}"));
            }
        }
    }

    /// Opens a temporary login tile for a host that needs a password or 2FA [call].
    pub(super) fn open_login(&mut self, h: HostId) {
        let k = SessionKey {
            host: h,
            id: LOGIN.into(),
        };
        match self.rt.map.get(&k).map(|rt| rt.exited) {
            // Check now: the user may have logged in.
            Some(false) => {
                self.focus(&k);
                self.send(TmuxCmd::Retry(h));
                return;
            }
            // Connect again after a failed login: a fresh login tile.
            Some(true) => self.drop_tile(&k),
            None => {}
        }
        let Some(spec) = self.specs.iter().find(|s| s.id == h).cloned() else {
            return;
        };
        let c = self.view().to_world(self.viewport * 0.5, self.viewport);
        let (w, h2) = (tc_layout::CELL_W, tc_layout::CELL_H);
        self.m
            .free
            .insert(k.clone(), Vec2::new(c.x - w / 2.0, c.y - h2 / 2.0));
        self.m.relayout(self.cfg.reduce_motion);
        let sp = spec.login(&self.ssh);
        self.spawn_tile(&k, &sp, LOGIN_SIZE.0, LOGIN_SIZE.1, 0);
        if let Some(rt) = self.rt.map.get_mut(&k)
            && rt.tile.is_some()
        {
            rt.respawn_at = Some(Instant::now() + LOGIN_RETRY);
        }
        self.focus(&k);
    }

    pub(super) fn drop_tile(&mut self, k: &SessionKey) {
        if let Some(rt) = self.rt.map.remove(k)
            && let Some(t) = rt.tile
        {
            t.shutdown();
        }
        self.rt.removed.push(k.clone());
        self.m.choices.remove(k);
    }

    /// Stops every tile before waiting on any, so one slow ssh doesn't hold up the rest.
    pub(super) fn shutdown_tiles(&mut self) {
        let tiles: Vec<_> = self.rt.map.drain().filter_map(|(_, rt)| rt.tile).collect();
        tiles.iter().for_each(|t| t.stop());
        tiles.into_iter().for_each(|t| t.shutdown());
    }

    pub(super) fn pump_tiles(&mut self, fx: &mut Vec<Effect>) {
        let evs: Vec<_> = self.rt.rx.try_iter().collect();
        for (k, epoch, ev) in evs {
            self.changed = true;
            match ev {
                TileEvent::Clipboard(s) => fx.push(Effect::Copy(s)),
                TileEvent::Exited => self.on_exit(&k, epoch),
                TileEvent::Wakeup | TileEvent::Title(_) => {}
                TileEvent::Bell => self.on_bell(&k),
            }
        }
        let now = Instant::now();
        let due: Vec<SessionKey> = self
            .rt
            .map
            .iter()
            .filter(|(_, rt)| rt.respawn_at.is_some_and(|t| t <= now))
            .map(|(k, _)| k.clone())
            .collect();
        for k in due {
            self.changed = true;
            if k.id == LOGIN {
                if let Some(rt) = self.rt.map.get_mut(&k) {
                    rt.respawn_at = None;
                }
                self.send(TmuxCmd::Retry(k.host));
                continue;
            }
            let online = self
                .m
                .host(k.host)
                .is_some_and(|v| v.state == HostState::Online);
            let s = self.m.session(&k).map(|s| (s.cols, s.rows));
            let spec = self.specs.iter().find(|s| s.id == k.host).cloned();
            let hidden = self.m.is_hidden(&k);
            match (online, s, spec) {
                (true, Some((cols, rows)), Some(spec)) if !hidden => {
                    let slot = self.rt.map.get(&k).map_or(0, |rt| rt.slot);
                    let sp = spec.attach(&k.id, self.cfg.fit_to_tile, slot, &self.ssh);
                    let (c, r) = self.respawn_grid(&k, cols, rows);
                    self.spawn_tile(&k, &sp, c, r, slot);
                    // Our grid, not the session's (possibly stale) size: no following yet.
                    if let Some(rt) = self.rt.map.get_mut(&k) {
                        rt.grid_set_at = Some(Instant::now());
                    }
                }
                // Not online now: the next Online view respawns it via `sync_tiles`. Hidden:
                // dropped, like `sync_tiles` does.
                _ => {
                    self.rt.map.remove(&k);
                    self.m.choices.remove(&k);
                    self.rt.removed.push(k);
                }
            }
        }
        for (k, rt) in &mut self.rt.map {
            // Up for a minute since the retry after the last exit: a later failure toasts again.
            if rt.gave_up
                && rt.tile.is_some()
                && rt.exits.last().is_none_or(|t| now - *t > GAVE_UP_RETRY * 2)
            {
                rt.gave_up = false;
            }
            // Stale labels would answer a later prompt with an old digit.
            if rt.tile.is_none() && self.m.choices.remove(k).is_some() {
                self.changed = true;
            }
            if rt.lines_at.is_some_and(|t| now - t < LINES_EVERY) {
                continue;
            }
            if let Some(t) = &rt.tile {
                rt.lines_at = Some(now);
                let term = t.term.lock();
                let lines = last_lines(&term, CARD_LINES);
                let choices = prompt_choices(&screen_lines(&term));
                drop(term);
                if self.m.choices.get(k) != Some(&choices) {
                    self.changed = true;
                    self.m.choices.insert(k.clone(), choices);
                }
                if self.m.last_lines.get(k) != Some(&lines) {
                    self.changed = true;
                    self.m.last_lines.insert(k.clone(), lines);
                }
            }
        }
    }

    /// `Exited` can arrive twice per exit; the generation check counts it once.
    fn on_exit(&mut self, k: &SessionKey, epoch: u64) {
        let Some(rt) = self.rt.map.get_mut(k) else {
            return;
        };
        if rt.epoch != epoch {
            return;
        }
        // Retire the generation (real ones start at 1): a second `Exited` no longer matches.
        rt.epoch = 0;
        if let Some(t) = rt.tile.take() {
            t.shutdown();
        }
        if k.id == LOGIN {
            // Kept, last screen and all, so the user can read why ssh ended.
            rt.exited = true;
            rt.respawn_at = None;
            self.send(TmuxCmd::Retry(k.host));
            return;
        }
        let Some(label) = self.m.session(k).map(|s| s.label().to_string()) else {
            return;
        };
        let now = Instant::now();
        rt.exits.retain(|t| now - *t < Duration::from_secs(60));
        // `pump_tiles` respawns it once `respawn_at` passes; the loop wakes by `next_deadline`.
        if rt.exits.len() < RESPAWNS_PER_MIN {
            rt.exits.push(now);
            rt.respawn_at = Some(now + RESPAWN_DELAY);
            return;
        }
        rt.respawn_at = Some(now + GAVE_UP_RETRY);
        if !std::mem::replace(&mut rt.gave_up, true) {
            self.error_toast(
                k.host,
                format!("{label} keeps exiting — retrying every minute"),
            );
        }
    }

    /// A bell from a tile the user isn't looking at: pulse its status and say so.
    fn on_bell(&mut self, k: &SessionKey) {
        if self.window_focused && self.m.focus.as_ref() == Some(k) {
            return;
        }
        let Some(label) = self.m.session(k).map(|s| s.label().to_string()) else {
            return;
        };
        let now = self.now();
        self.m.anim.entry(k.clone()).or_default().status_at = now;
        let toasts = &mut self.overlays.toasts;
        // A newer bell replaces this session's last one.
        toasts.retain(|t| !(t.key == *k && t.kind == AgentStatus::Done));
        toasts.insert(
            0,
            Toast {
                key: k.clone(),
                kind: AgentStatus::Done,
                title: format!("{label} rang the bell"),
                body: String::new(),
                deadline: Some(now + BELL_SECS),
                appear: if self.cfg.reduce_motion { 1.0 } else { 0.0 },
            },
        );
        // Over the cap, drop the oldest timed toast (maybe this one), never a sticky one.
        while toasts.len() > MAX_TOASTS
            && let Some(i) = toasts.iter().rposition(|t| t.deadline.is_some())
        {
            toasts.remove(i);
        }
    }

    /// Renderer's measured aspect; re-derives the font-size layout only when it changed.
    pub(super) fn set_cell_aspect(&mut self, a: f32) {
        if a == self.cell_aspect {
            return;
        }
        self.cell_aspect = a;
        if self.cfg.font_size.is_some() {
            self.sync_font_base();
            self.m.relayout(self.cfg.reduce_motion);
        }
    }

    pub(super) fn render_terms(&mut self, r: &mut Renderer, gpu: &Gpu, scale: f32) {
        self.set_cell_aspect(r.terms.cell_aspect());
        for k in self.rt.removed.drain(..) {
            r.terms.remove(&k);
        }
        let now = Instant::now();
        self.rt.redraw_at = None;
        if let Some((k, _)) = &self.fullscreen {
            // Only the full-screen terminal is visible, at the window's size.
            let (Some(rect), Some(t)) = (
                self.with_ui(tc_ui::fullscreen::rect),
                self.rt.map.get(k).and_then(|rt| rt.tile.as_ref()),
            ) else {
                return;
            };
            let px = (
                (rect.w * scale).round() as u32,
                (rect.h * scale).round() as u32,
            );
            let cursor = self.window_focused;
            let mut term = t.term.lock();
            r.terms
                .update_capped(gpu, k, &mut term, px, true, cursor, &self.cfg.theme, now);
            drop(term);
            self.rt.redraw_at = r.terms.next_redraw();
            return;
        }
        let zoom = self.view().zoom;
        let vp = tc_types::Rect::new(0.0, 0.0, self.viewport.x, self.viewport.y);
        let settled = self.zoom_changed.elapsed() >= Duration::from_millis(100);
        for (k, rt) in &self.rt.map {
            let (Some(t), Some(rect)) = (&rt.tile, self.m.tiles_now.get(k)) else {
                continue;
            };
            if !self
                .view()
                .rect_to_screen(*rect, self.viewport)
                .intersects(&vp)
            {
                continue;
            }
            // Same size source as the chrome: the tile's grid (none for login tiles).
            let (cols, rows) = self.grid_of(k);
            let lb = letterbox(content_rect(*rect), cols, rows, self.cell_aspect);
            if tile_card_alpha(*rect, zoom, self.cell_aspect, self.default_cols()) >= 1.0 {
                continue;
            }
            let px = (
                (lb.w * zoom * scale).round() as u32,
                (lb.h * zoom * scale).round() as u32,
            );
            let cursor = self.window_focused && self.m.focus.as_ref() == Some(k);
            let mut term = t.term.lock();
            r.terms
                .update_capped(gpu, k, &mut term, px, settled, cursor, &self.cfg.theme, now);
        }
        self.rt.redraw_at = r.terms.next_redraw();
    }

    /// The focused terminal's cursor cell in logical window pixels, for the IME candidate box.
    pub fn ime_cursor_rect(&self) -> Option<Rect> {
        let k = self.m.focus.as_ref()?;
        let t = self.rt.map.get(k)?.tile.as_ref()?;
        let (cols, rows) = t.size();
        let (col, line) = {
            let term = t.term.lock();
            let g = term.grid();
            (
                g.cursor.point.column.0,
                g.cursor.point.line.0 + g.display_offset() as i32,
            )
        };
        // Scrolled back past the cursor: it is not on screen.
        if cols == 0 || !(0..rows as i32).contains(&line) {
            return None;
        }
        let col = col.min(cols as usize - 1) as u16;
        // Same rects as drawing and `cell`: full screen is in screen space, tiles in world space.
        match &self.fullscreen {
            Some((f, _)) if f != k => None,
            Some(_) => {
                let lb = self.with_ui(tc_ui::fullscreen::rect)?;
                Some(cell_rect(lb, cols, rows, col, line as u16))
            }
            None => {
                let (sc, sr) = self.grid_of(k);
                let tile = content_rect(*self.m.tiles_now.get(k)?);
                let lb = letterbox(tile, sc, sr, self.cell_aspect);
                let cell = cell_rect(lb, cols, rows, col, line as u16);
                Some(self.view().rect_to_screen(cell, self.viewport))
            }
        }
    }
}

/// Cell (`col`, `row`) of a `cols`×`rows` grid drawn into `lb`.
fn cell_rect(lb: Rect, cols: u16, rows: u16, col: u16, row: u16) -> Rect {
    let (w, h) = (lb.w / cols as f32, lb.h / rows as f32);
    Rect::new(lb.x + col as f32 * w, lb.y + row as f32 * h, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_util::*;
    use tc_types::{HostView, TmuxEvent};

    fn dead(respawn_at: Option<Instant>) -> TileRt {
        TileRt {
            tile: None,
            epoch: 0,
            exits: vec![Instant::now(); RESPAWNS_PER_MIN],
            respawn_at,
            scroll: ScrollAccum::new(16.0),
            lines_at: None,
            grid_set_at: None,
            own_cols: 80,
            slot: 0,
            exited: false,
            gave_up: false,
        }
    }

    fn login(h: HostId) -> SessionKey {
        SessionKey {
            host: h,
            id: LOGIN.into(),
        }
    }

    #[test]
    fn next_deadline_is_the_earliest_respawn() {
        let mut c = core();
        // The docks wait to hide, counted from the app's start.
        assert_eq!(c.next_deadline(), Some(c.start + Duration::from_secs(3)));
        c.dock.close();
        assert_eq!(c.next_deadline(), None);
        let t = Instant::now();
        c.rt.map
            .insert(key(0, 0), dead(Some(t + Duration::from_secs(3))));
        c.rt.map
            .insert(key(0, 1), dead(Some(t + Duration::from_secs(1))));
        c.rt.map.insert(key(0, 2), dead(None));
        assert_eq!(c.next_deadline(), Some(t + Duration::from_secs(1)));
    }

    #[test]
    fn a_tile_that_gave_up_retries_each_minute_and_toasts_once() {
        let mut c = core();
        c.inject(plain(0, 1));
        let k = key(0, 0);
        c.rt.map.insert(
            k.clone(),
            TileRt {
                exits: Vec::new(),
                ..dead(None)
            },
        );
        let exit = |c: &mut AppCore| {
            let epoch = c.rt.map[&k].epoch;
            c.on_exit(&k, epoch);
        };
        for _ in 0..=RESPAWNS_PER_MIN {
            exit(&mut c);
        }
        let toasts = |c: &AppCore| {
            c.toasts_for_test()
                .iter()
                .filter(|t| t.title.contains("keeps exiting"))
                .count()
        };
        assert_eq!(toasts(&c), 1);
        let wait = c.rt.map[&k].respawn_at.expect("retries later") - Instant::now();
        assert!(
            wait > Duration::from_secs(59) && wait <= Duration::from_secs(60),
            "{wait:?}"
        );
        // Still failing at the retry: no second toast.
        exit(&mut c);
        assert_eq!(toasts(&c), 1);
    }

    #[test]
    fn a_tile_that_gave_up_respawns_when_its_host_reconnects() {
        let mut c = core();
        c.inject(plain(0, 1));
        let k = key(0, 0);
        let later = Instant::now() + GAVE_UP_RETRY;
        c.rt.map.insert(
            k.clone(),
            TileRt {
                gave_up: true,
                ..dead(Some(later))
            },
        );
        c.rt.online.remove(&0); // the host dropped, and is Online again
        c.sync_tiles(0);
        let rt = &c.rt.map[&k];
        assert!(
            rt.respawn_at.is_some_and(|t| t < later),
            "waits out the minute"
        );
        assert!(rt.exits.is_empty() && !rt.gave_up);
    }

    #[test]
    fn duplicate_exit_counts_once() {
        let mut c = core();
        c.inject(plain(0, 1));
        let k = key(0, 0);
        c.rt.map.insert(
            k.clone(),
            TileRt {
                exits: Vec::new(),
                epoch: 7,
                ..dead(None)
            },
        );
        c.on_exit(&k, 7);
        c.on_exit(&k, 7);
        assert_eq!(c.rt.map[&k].exits.len(), 1);
    }

    #[test]
    fn login_tile_survives_exit() {
        let mut c = core();
        let k = login(1);
        c.rt.map.insert(k.clone(), dead(None));
        c.on_exit(&k, 0);
        assert!(c.rt.map[&k].exited);
        assert_eq!(c.sent, [TmuxCmd::Retry(1)]);
        // Online drops it.
        c.inject(plain(1, 1));
        assert!(!c.rt.map.contains_key(&k));
    }

    #[test]
    fn login_retries_once_when_due() {
        let mut c = core();
        c.dock.close(); // open docks have a deadline too
        let k = login(1);
        c.rt.map.insert(k.clone(), dead(Some(Instant::now())));
        c.pump_tiles(&mut Vec::new());
        c.pump_tiles(&mut Vec::new());
        assert_eq!(c.sent, [TmuxCmd::Retry(1)]);
        assert!(c.rt.map.contains_key(&k) && c.next_deadline().is_none());
    }

    #[test]
    fn bell_on_unfocused_tile_toasts() {
        let mut c = core();
        c.inject(plain(0, 2));
        c.focus(&key(0, 1));
        let k = key(0, 0);
        c.rt.tx.send((k.clone(), 0, TileEvent::Bell)).unwrap();
        c.pump_tiles(&mut Vec::new());
        let t = c.toasts_for_test();
        assert!(
            t.iter()
                .any(|t| t.key == k && t.title == "s0 rang the bell")
        );
        assert!(
            t.iter()
                .all(|t| t.kind == AgentStatus::Done && t.deadline.is_some())
        );
        // The focused tile in a focused window: no toast.
        c.rt.tx.send((key(0, 1), 0, TileEvent::Bell)).unwrap();
        c.pump_tiles(&mut Vec::new());
        assert_eq!(c.toasts_for_test().len(), 1);
    }

    #[test]
    fn hidden_session_has_no_tile() {
        let mut c = core();
        c.inject(plain(0, 2));
        let k = key(0, 0);
        c.rt.map.insert(k.clone(), dead(None));
        c.rt.map.insert(key(0, 1), dead(None));
        c.m.hidden.insert(k.clone());
        c.sync_tiles(0);
        assert!(!c.rt.map.contains_key(&k) && c.rt.map.contains_key(&key(0, 1)));
    }

    #[test]
    fn choices_are_dropped_with_the_tile() {
        let mut c = core();
        let k = key(0, 0);
        c.rt.map.insert(k.clone(), dead(None));
        c.m.choices.insert(k.clone(), vec!["Yes".into()]);
        c.changed = false;
        c.pump_tiles(&mut Vec::new());
        assert!(!c.m.choices.contains_key(&k) && c.changed);
        c.m.choices.insert(k.clone(), vec!["Yes".into()]);
        c.drop_tile(&k);
        assert!(!c.m.choices.contains_key(&k));
    }

    #[test]
    fn tiles_fill_the_warm_master_first() {
        let mut c = core();
        let mut slots = Vec::new();
        for i in 0..15 {
            let slot = c.free_slot(1);
            c.rt.map.insert(key(1, i), TileRt { slot, ..dead(None) });
            slots.push(slot);
        }
        assert_eq!(slots, [0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 2]);
        c.rt.map.remove(&key(1, 0));
        assert_eq!(c.free_slot(1), 0);
    }

    #[test]
    fn set_cell_aspect_relayouts_only_with_font_size() {
        let line = |c: &crate::core::AppCore, a: f32| {
            let r = c.m.rects[&key(0, 0)].target();
            let (cols, rows) = (c.cfg.new_cols, c.cfg.new_rows);
            tc_layout::letterbox(tc_layout::content_rect(r), cols, rows, a).h / rows as f32
        };
        let mut c = core();
        c.cfg.font_size = Some(16.0);
        c.inject(plain(0, 1));
        c.set_cell_aspect(0.6);
        let want = 16.0 * 1.2;
        assert!(
            (line(&c, 0.6) / want - 1.0).abs() < 0.01,
            "{}",
            line(&c, 0.6)
        );

        let mut c = core();
        c.inject(plain(0, 1));
        let r = c.m.rects[&key(0, 0)].target();
        c.set_cell_aspect(0.6);
        assert_eq!(c.m.rects[&key(0, 0)].target(), r);
    }

    #[test]
    fn given_up_tile_revives_when_host_comes_back_online() {
        let mut c = core();
        c.inject(plain(0, 1));
        let k = key(0, 0);
        c.rt.map.insert(k.clone(), dead(None));
        // Still Online, no transition: stays dead.
        c.inject(plain(0, 1));
        assert!(c.rt.map[&k].respawn_at.is_none());
        c.inject(TmuxEvent::Host(HostView {
            id: 0,
            name: "localhost".into(),
            state: HostState::Probing,
            sessions: vec![],
            usage: Vec::new(),
        }));
        c.inject(plain(0, 1));
        let rt = &c.rt.map[&k];
        assert!(rt.respawn_at.is_some() && rt.exits.is_empty());
    }

    #[test]
    fn respawn_in_fullscreen_uses_the_window_grid() {
        let mut c = core();
        c.cfg.fit_to_tile = true;
        c.inject(plain(0, 1));
        let k = key(0, 0);
        assert_ne!(c.respawn_grid(&k, 80, 25), c.fullscreen_grid());
        c.fullscreen = Some((k.clone(), (80, 25)));
        assert_eq!(c.respawn_grid(&k, 80, 25), c.fullscreen_grid());
        assert_ne!(c.respawn_grid(&key(0, 1), 80, 25), c.fullscreen_grid());
    }

    #[test]
    fn respawn_after_fullscreen_keeps_the_tile_grid() {
        // The tile died in full screen; tmux still reports the full-screen size.
        let mut c = core();
        c.cfg.fit_to_tile = true;
        c.inject(plain(0, 1));
        let k = key(0, 0);
        c.rt.map.insert(k.clone(), dead(None));
        assert_eq!(c.respawn_grid(&k, 177, 55), c.tile_grid(80, 55));
        // Without fit_to_tile the tile mirrors its session.
        c.cfg.fit_to_tile = false;
        assert_eq!(c.respawn_grid(&k, 177, 55), (177, 55));
    }

    #[test]
    fn tile_opens_window_wide() {
        // 1600 px window, 18 px lines of 0.5-aspect cells: a 177-column terminal.
        let mut c = core();
        c.cfg.fit_to_tile = true;
        assert_eq!(c.default_cols(), 177);
        // A phone (74 wide) was the latest client: the tile still opens window wide.
        assert_eq!(c.open_grid(74, 21).0, 177);
        assert_eq!(c.open_grid(240, 40).0, 240);
        let k = key(0, 0);
        assert_eq!(c.respawn_grid(&k, 74, 21).0, 177);
        // Without fit_to_tile the tile mirrors its session.
        c.cfg.fit_to_tile = false;
        assert_eq!(c.open_grid(74, 21), (74, 21));
    }

    #[test]
    fn pinch_in_fullscreen_keeps_camera() {
        let mut c = core();
        c.inject(plain(0, 1));
        c.enter_fullscreen(&key(0, 0));
        assert!(c.fullscreen.is_some());
        let (cam, touched) = (c.camera, c.cam_touched);
        c.on_pinch(Vec2::new(300.0, 300.0), 0.5);
        assert_eq!((c.camera, c.cam_touched), (cam, touched));
        c.exit_fullscreen();
        c.on_pinch(Vec2::new(300.0, 300.0), 0.5);
        assert_ne!(c.camera, cam);
    }

    #[test]
    fn follow_rule_follows_only_while_another_client_sizes_it() {
        let own = (80, 25);
        // Another client made the window bigger: followed exactly, never reshaped.
        assert_eq!(want_grid(true, (67, 40), true, false, own), (67, 40));
        // Unless we just resized the tile ourselves: that big size is our own stale one.
        assert_eq!(want_grid(true, (67, 40), true, true, own), own);
        // That client left: back to the tile's own grid, not the columns it was following.
        assert_eq!(want_grid(true, (67, 40), false, false, own), own);
        // A window that fits in the tile: its own grid.
        assert_eq!(want_grid(true, (60, 20), true, false, own), own);
        // Without fit_to_tile the tile always takes its session's size.
        assert_eq!(want_grid(false, (67, 40), false, true, own), (67, 40));
    }

    #[test]
    fn not_online_respawn_records_removed_texture() {
        let mut c = core();
        let k = key(3, 0);
        c.rt.map.insert(k.clone(), dead(Some(Instant::now())));
        c.pump_tiles(&mut Vec::new());
        assert!(!c.rt.map.contains_key(&k) && c.rt.removed.contains(&k));
    }

    #[test]
    fn cell_rect_divides_the_letterbox() {
        let lb = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(
            cell_rect(lb, 10, 5, 0, 0),
            Rect::new(10.0, 20.0, 10.0, 10.0)
        );
        assert_eq!(
            cell_rect(lb, 10, 5, 9, 4),
            Rect::new(100.0, 60.0, 10.0, 10.0)
        );
    }

    #[test]
    fn ime_cursor_rect_is_on_the_cursor_cell() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        let k = key(0, 0);
        assert_eq!(c.ime_cursor_rect(), None, "no focus");
        c.focus(&k);
        assert_eq!(c.ime_cursor_rect(), None, "no terminal");
        // The child prints `ready`: the cursor is on column 5 of row 0.
        let log = c.insert_test_tile(&k, 80, 25);
        let _ = std::fs::remove_file(log);
        let at = |c: &AppCore| {
            let r = c.ime_cursor_rect().expect("cursor rect");
            let mid = Vec2::new(r.x + r.w / 2.0, r.y + r.h / 2.0);
            c.cell(&k, c.camera.to_world(mid, c.viewport))
        };
        assert_eq!(at(&c), Some((5, 0)));
        c.enter_fullscreen(&k);
        assert!(c.fullscreen.is_some());
        assert_eq!(at(&c), Some((5, 0)));
    }
}
