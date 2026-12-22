//! The model: hosts, session order, free tiles, scales, selection, focus, and the animated
//! layout. Also applies `TmuxEvent`s (status → toasts, failures, hook plans).

use std::collections::{HashMap, HashSet};

use tc_layout::{
    Axis, FRAME_HEADER, FrameInput, FreeTile, Gaps, LayoutOut, TILE_GAP, TITLE_H, content_rect,
    layout, letterbox,
};
use tc_motion::{SpringKind, SpringRect};
use tc_types::{
    AgentStatus, Draft, HookState, HostId, HostState, HostView, Rect, SessionInfo, SessionKey,
    TmuxEvent, Vec2,
};
use tc_ui::input::{Dialog, TileAnim};
use tc_ui::toasts;

use super::AppCore;

/// The renderer's line height / font size (`LINE` in tc-render's cells.rs).
const LINE_RATIO: f32 = 1.2;

/// Key id of a temporary login tile.
pub(super) const LOGIN: &str = "login";

pub(super) struct Model {
    /// Every host's last view, by id. Offline hosts that were online keep their last sessions.
    pub hosts: Vec<HostView>,
    /// Hosts whose first Online snapshot is done.
    pub seen: HashSet<HostId>,
    pub was_online: HashSet<HostId>,
    /// Session ids in grid order. New sessions land at their name-sorted place; user reorders
    /// last for the app session [call].
    pub order: HashMap<HostId, Vec<String>>,
    /// Free tiles: world top-left.
    pub free: HashMap<SessionKey, Vec2>,
    pub scales: HashMap<SessionKey, f32>,
    pub cell_scale: f32,
    /// Config `font_size`, the default new-session size and the renderer's cell aspect; see
    /// `font_base`. Synced by `AppCore::sync_font_base`.
    pub font_px: Option<f32>,
    pub new_size: (u16, u16),
    pub cell_aspect: f32,
    pub selection: HashSet<SessionKey>,
    pub focus: Option<SessionKey>,
    /// Views of `AppCore::want_focus`'s host since its `Created`.
    pub want_focus_seen: u8,
    /// Status hook per host, from the host loop's connect-time check.
    pub hooks: HashMap<HostId, HookState>,
    pub rects: HashMap<SessionKey, SpringRect>,
    pub frame_rects: Vec<(HostId, SpringRect)>,
    pub slots: HashMap<HostId, Vec<Rect>>,
    /// Current animated values (what the UI draws).
    pub tiles_now: HashMap<SessionKey, Rect>,
    pub frames_now: Vec<(HostId, Rect)>,
    pub anim: HashMap<SessionKey, TileAnim>,
    pub last_lines: HashMap<SessionKey, Vec<String>>,
    pub choices: HashMap<SessionKey, Vec<String>>,
    /// Half-answered question cards; filled by Task 8.
    pub drafts: HashMap<SessionKey, Draft>,
    /// The tile under the pointer: relayout leaves its rect alone.
    /// Tiles following the pointer (one, or a dragged selection): their rects jump, no spring.
    pub dragging: HashSet<SessionKey>,
    /// Snapping back on the magnet spring.
    pub magnet: Option<SessionKey>,
    /// Sessions hidden with the × button.
    pub hidden: HashSet<SessionKey>,
    /// Unix secs each host entered its current non-Online state.
    pub host_since: HashMap<HostId, u64>,
    /// Each host's last view as received, to tell an unchanged poll from a change.
    pub last_view: HashMap<HostId, HostView>,
    /// Peer links (copy of `Peers::links`): gaps widen to fit their lanes.
    pub links: Vec<(SessionKey, SessionKey)>,
}

impl Default for Model {
    fn default() -> Model {
        Model {
            hosts: Vec::new(),
            seen: HashSet::new(),
            was_online: HashSet::new(),
            order: HashMap::new(),
            free: HashMap::new(),
            scales: HashMap::new(),
            cell_scale: 1.0,
            font_px: None,
            new_size: (200, 50),
            cell_aspect: 0.5,
            selection: HashSet::new(),
            focus: None,
            want_focus_seen: 0,
            hooks: HashMap::new(),
            rects: HashMap::new(),
            frame_rects: Vec::new(),
            slots: HashMap::new(),
            tiles_now: HashMap::new(),
            frames_now: Vec::new(),
            anim: HashMap::new(),
            last_lines: HashMap::new(),
            choices: HashMap::new(),
            drafts: HashMap::new(),
            dragging: HashSet::new(),
            magnet: None,
            hidden: HashSet::new(),
            host_since: HashMap::new(),
            last_view: HashMap::new(),
            links: Vec::new(),
        }
    }
}

/// Each frame's header band (name line + usage rows): routes keep out of it.
pub(super) fn header_bands(frames: &[FrameInput], out: &LayoutOut) -> Vec<Rect> {
    out.frames
        .iter()
        .map(|(h, f)| {
            let extra = frames
                .iter()
                .find(|x| x.host == *h)
                .map_or(0.0, |x| x.header_extra);
            Rect::new(f.x, f.y, f.w, FRAME_HEADER + extra)
        })
        .collect()
}

/// Online/Probing with sessions, Offline after being Online, TooOld (header only).
fn framed(h: &HostView, was_online: bool) -> bool {
    match h.state {
        HostState::Online | HostState::Probing => !h.sessions.is_empty(),
        HostState::Offline { .. } => was_online,
        HostState::TooOld { .. } => true,
        _ => false,
    }
}

impl Model {
    pub fn host(&self, h: HostId) -> Option<&HostView> {
        self.hosts.iter().find(|v| v.id == h)
    }

    pub fn session(&self, k: &SessionKey) -> Option<&SessionInfo> {
        self.host(k.host)?.sessions.iter().find(|s| s.key == *k)
    }

    pub fn has_frame(&self, h: HostId) -> bool {
        self.frame_rects.iter().any(|(id, _)| *id == h)
    }

    /// Target (settled) rect of a tile or frame.
    pub fn target(&self, k: &SessionKey) -> Option<Rect> {
        self.rects.get(k).map(|r| r.target())
    }

    pub fn frame_target(&self, h: HostId) -> Option<Rect> {
        self.frame_rects
            .iter()
            .find(|(id, _)| *id == h)
            .map(|(_, r)| r.target())
    }

    pub fn grid_index(&self) -> HashMap<SessionKey, usize> {
        let mut m = HashMap::new();
        for (h, ids) in &self.order {
            for (i, id) in ids.iter().enumerate() {
                m.insert(
                    SessionKey {
                        host: *h,
                        id: id.clone(),
                    },
                    i,
                );
            }
        }
        m
    }

    /// Framed hosts in id order, grid tiles in order, then free tiles sorted.
    pub fn layout_order(&self) -> Vec<SessionKey> {
        let mut v = Vec::new();
        for h in &self.hosts {
            for id in self.order.get(&h.id).into_iter().flatten() {
                let k = SessionKey {
                    host: h.id,
                    id: id.clone(),
                };
                if self.rects.contains_key(&k) {
                    v.push(k);
                }
            }
        }
        let mut free: Vec<_> = self
            .free
            .keys()
            .filter(|k| !self.is_hidden(k))
            .cloned()
            .collect();
        free.sort();
        v.extend(free);
        v
    }

    /// Bounds of every frame and tile (targets).
    pub fn bounds_all(&self) -> Option<Rect> {
        self.frame_rects
            .iter()
            .map(|(_, r)| r.target())
            .chain(self.rects.values().map(|r| r.target()))
            .reduce(|a, b| a.union(&b))
    }

    /// Cell scale that makes a default-size session's text `font_px` at zoom 1 (1.0 = unset).
    fn font_base(&self) -> f32 {
        let Some(px) = self.font_px else { return 1.0 };
        let cell = Rect::new(0.0, 0.0, tc_layout::CELL_W, tc_layout::CELL_H);
        let (cols, rows) = self.new_size;
        let lb = letterbox(content_rect(cell), cols, rows, self.cell_aspect);
        px * LINE_RATIO / (lb.h / rows as f32)
    }

    /// The layout to animate to. With links: lay out with default gaps, route every link, widen
    /// each gutter to fit the lanes its links need there, and lay out again; repeat on the
    /// widened layout (widening can regroup routes) until nothing grows. Gaps only grow, so
    /// this settles; at most 4 passes.
    pub(super) fn plan_layout(&self) -> (Vec<FrameInput>, LayoutOut) {
        let mut frames: Vec<FrameInput> = self
            .hosts
            .iter()
            .filter(|h| framed(h, self.was_online.contains(&h.id)))
            .map(|h| FrameInput {
                host: h.id,
                tiles: self
                    .order
                    .get(&h.id)
                    .into_iter()
                    .flatten()
                    .map(|id| {
                        let k = SessionKey {
                            host: h.id,
                            id: id.clone(),
                        };
                        let s = self.scales.get(&k).copied().unwrap_or(1.0);
                        (k, s)
                    })
                    .filter(|(k, _)| !self.free.contains_key(k) && !self.is_hidden(k))
                    .collect(),
                header_extra: tc_layout::USAGE_ROW_H * h.usage.len() as f32,
                gaps: Gaps::default(),
            })
            .collect();
        let free: Vec<FreeTile> = self
            .free
            .iter()
            .filter(|(k, _)| !self.is_hidden(k))
            .map(|(k, p)| FreeTile {
                key: k.clone(),
                pos: *p,
                scale: self.scales.get(k).copied().unwrap_or(1.0),
            })
            .collect();
        let cell = self.cell_scale * self.font_base();
        let out = layout(&frames, &free, cell);
        if self.links.is_empty() {
            return (frames, out);
        }
        // Hidden sessions have no tile: their links draw nothing and need no lanes.
        let links: Vec<_> = self
            .links
            .iter()
            .filter(|(a, b)| out.tiles.contains_key(a) && out.tiles.contains_key(b))
            .cloned()
            .collect();
        // Widening can regroup routes, so measure again on the widened layout. Gaps only
        // grow, so this settles; the cap bounds the work on a pathological canvas.
        let mut out = out;
        for _ in 0..4 {
            let demand = tc_ui::route::gutter_demand(
                &out.tiles,
                &header_bands(&frames, &out),
                &links,
                &out.gutters,
            );
            let mut grew = false;
            for (g, n) in out.gutters.iter().zip(demand) {
                let Some(f) = frames.iter_mut().find(|f| f.host == g.host) else {
                    continue;
                };
                let v = match g.axis {
                    Axis::Col => &mut f.gaps.x,
                    Axis::Row => &mut f.gaps.y,
                };
                if v.len() <= g.index {
                    v.resize(g.index + 1, TILE_GAP);
                }
                let mut want = tc_ui::route::gap_for(n);
                // Zoomed out, title bars grow up to TITLE_H / 2 into the row gutter above
                // (chrome::outer_rect); any row gap a link uses reserves that room, or its
                // stub ends cross and the links loop.
                if matches!(g.axis, Axis::Row) && n > 0 {
                    want += TITLE_H * 0.5;
                }
                if want > v[g.index] + 1e-3 {
                    v[g.index] = want;
                    grew = true;
                }
            }
            if !grew {
                break;
            }
            out = layout(&frames, &free, cell);
        }
        (frames, out)
    }

    pub fn relayout(&mut self, reduce_motion: bool) {
        let (_, out) = self.plan_layout();
        self.rects.retain(|k, _| out.tiles.contains_key(k));
        for (k, r) in &out.tiles {
            let kind = if self.magnet.as_ref() == Some(k) {
                SpringKind::Magnet
            } else {
                SpringKind::Glide
            };
            match self.rects.get_mut(k) {
                None => {
                    self.rects.insert(k.clone(), SpringRect::new(*r));
                }
                Some(_) if self.dragging.contains(k) => {}
                Some(s) => {
                    s.set_target(*r, kind);
                    if reduce_motion {
                        s.snap();
                    }
                }
            }
        }
        let old = std::mem::take(&mut self.frame_rects);
        for (h, r) in &out.frames {
            let s = match old.iter().find(|(id, _)| id == h) {
                Some((_, s)) => {
                    let mut s = *s;
                    s.set_target(*r, SpringKind::Glide);
                    if reduce_motion {
                        s.snap();
                    }
                    s
                }
                None => SpringRect::new(*r),
            };
            self.frame_rects.push((*h, s));
        }
        self.slots = out.slots;
        for k in self.rects.keys() {
            let a = self.anim.entry(k.clone()).or_default();
            a.custom_size = self.scales.contains_key(k);
        }
        self.refresh_now();
    }

    pub fn refresh_now(&mut self) {
        self.tiles_now = self
            .rects
            .iter()
            .map(|(k, r)| (k.clone(), r.value()))
            .collect();
        self.frames_now = self
            .frame_rects
            .iter()
            .map(|(h, r)| (*h, r.value()))
            .collect();
    }

    /// Returns true while anything moves.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        let mut moving = false;
        for r in self
            .rects
            .values_mut()
            .chain(self.frame_rects.iter_mut().map(|(_, r)| r))
        {
            if reduce_motion {
                r.snap();
            } else {
                r.step(dt);
            }
            moving |= !r.settled();
        }
        if let Some(k) = &self.magnet
            && self.rects.get(k).is_none_or(|r| r.settled())
        {
            self.magnet = None;
        }
        self.refresh_now();
        moving
    }

    /// Hidden (× button): no grid slot, no PTY.
    pub(super) fn is_hidden(&self, k: &SessionKey) -> bool {
        self.hidden.contains(k)
    }

    /// Resets host `h`'s grid order to session name order.
    pub(super) fn sort_by_name(&mut self, h: HostId) {
        let Some(v) = self.host(h) else { return };
        let mut s: Vec<&SessionInfo> = v.sessions.iter().collect();
        s.sort_by(|a, b| a.name.cmp(&b.name));
        let ids = s.iter().map(|s| s.key.id.clone()).collect();
        self.order.insert(h, ids);
        // `step` snaps the springs when reduce_motion is on.
        self.relayout(false);
    }

    /// Forgets everything about a key (session gone).
    pub fn forget(&mut self, k: &SessionKey) {
        if let Some(o) = self.order.get_mut(&k.host) {
            o.retain(|id| *id != k.id);
        }
        self.free.remove(k);
        self.scales.remove(k);
        self.selection.remove(k);
        self.anim.remove(k);
        self.last_lines.remove(k);
        self.choices.remove(k);
        self.drafts.remove(k);
        if self.focus.as_ref() == Some(k) {
            self.focus = None;
        }
        self.dragging.remove(k);
        self.hidden.remove(k);
    }
}

impl AppCore {
    pub(super) fn apply_event(&mut self, ev: TmuxEvent) {
        let same = matches!(&ev, TmuxEvent::Host(v) if self.m.last_view.get(&v.id) == Some(v));
        self.changed |= !same;
        match ev {
            TmuxEvent::Host(v) => {
                if !same {
                    self.m.last_view.insert(v.id, v.clone());
                }
                self.apply_host(v)
            }
            TmuxEvent::Created(k) => {
                self.want_focus = Some(k);
                self.m.want_focus_seen = 0;
                self.focus_wanted();
            }
            TmuxEvent::Failed { host, message } => self.error_toast(host, message),
            TmuxEvent::ClipboardOff(h) => {
                if self.clip_warned.insert(h) {
                    let name = self.host_name(h);
                    self.error_toast(h, format!(
                        "tmux on {name} has set-clipboard off, so copies inside tmux won't reach your clipboard"
                    ));
                }
            }
            TmuxEvent::HookPlan {
                host,
                diff,
                settings,
            } => {
                let update = self.m.hooks.get(&host) == Some(&HookState::Outdated);
                let verb = if update { "Update" } else { "Install" };
                let title = format!("{verb} status hook on {}?", self.host_name(host));
                self.overlays.dialog = Some(Dialog::InstallHook {
                    host,
                    title,
                    diff,
                    settings,
                    update,
                });
            }
            TmuxEvent::HookInstalled(h) => {
                self.m.hooks.insert(h, HookState::Current);
            }
            TmuxEvent::Hook { host, state } => {
                self.m.hooks.insert(host, state);
            }
        }
    }

    pub(super) fn host_name(&self, h: HostId) -> String {
        self.m
            .host(h)
            .map(|v| v.name.clone())
            .or_else(|| {
                self.specs
                    .iter()
                    .find(|s| s.id == h)
                    .map(|s| s.name.clone())
            })
            .unwrap_or_default()
    }

    /// A sticky error toast (`kind: None`) [call]: failures must be visible. Also logged, since
    /// the toast stack may fold it away.
    pub(super) fn error_toast(&mut self, host: HostId, title: String) {
        log::warn!("{title}");
        self.push_error_toast(host, title);
    }

    /// `error_toast` for an error that was already logged elsewhere.
    pub(super) fn push_error_toast(&mut self, host: HostId, title: String) {
        let appear = if self.cfg.reduce_motion { 1.0 } else { 0.0 };
        toasts::push_error(
            &mut self.overlays.toasts,
            host,
            title,
            &mut self.err_n,
            appear,
        );
    }

    fn apply_host(&mut self, mut v: HostView) {
        let h = v.id;
        let now = self.now();
        let prev = self.m.host(h).cloned();
        if v.state == HostState::Online {
            self.m.host_since.remove(&h);
        } else {
            // Kept through retries (Offline → Probing → Offline): since it stopped being Online.
            let unix_now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            self.m.host_since.entry(h).or_insert(unix_now);
        }
        match v.state {
            HostState::Online => {
                self.m.was_online.insert(h);
            }
            // A reconnect starts over as a first snapshot (no toast floods).
            HostState::Offline { .. } => {
                self.m.seen.remove(&h);
            }
            _ => {}
        }
        // Offline views carry no sessions, and a Retry's Probing view repeats that: keep the
        // last ones so the frame, tiles and order survive until the host answers again.
        if matches!(v.state, HostState::Offline { .. } | HostState::Probing)
            && self.m.was_online.contains(&h)
            && v.sessions.is_empty()
        {
            v.sessions = prev
                .as_ref()
                .map(|p| p.sessions.clone())
                .unwrap_or_default();
            // Usage rows too: dropping them would shrink the header and move every tile.
            v.usage = prev.as_ref().map(|p| p.usage.clone()).unwrap_or_default();
        }
        // Tiles of a host that was Online and is now reconnecting are not live.
        let disconnected = match v.state {
            HostState::Offline { .. } => true,
            HostState::Probing => self.m.was_online.contains(&h),
            _ => false,
        };
        let first = !self.m.seen.contains(&h);
        for s in &v.sessions {
            let old = prev
                .as_ref()
                .and_then(|p| p.sessions.iter().find(|o| o.key == s.key))
                .map_or(AgentStatus::None, |o| o.status);
            let a = self.m.anim.entry(s.key.clone()).or_default();
            a.disconnected = disconnected;
            if old != s.status {
                a.status_at = now;
                let focused = self.m.focus.as_ref() == Some(&s.key);
                if s.status == AgentStatus::Asking && !first && !focused {
                    self.dock.show(now);
                }
                toasts::on_status(
                    &mut self.overlays.toasts,
                    &s.key,
                    s.label(),
                    &s.task,
                    old,
                    s.status,
                    focused,
                    first,
                );
            }
        }
        if v.state == HostState::Online {
            self.m.seen.insert(h);
        }
        let gone: Vec<(SessionKey, String)> = prev
            .iter()
            .flat_map(|p| &p.sessions)
            .filter(|o| !v.sessions.iter().any(|s| s.key == o.key))
            .map(|o| (o.key.clone(), o.name.clone()))
            .collect();
        if let Some(p) = &mut self.persist {
            // Before the order and `m.hosts` change: both read the previous view.
            p.gone(&self.m, &v.name, &gone, v.state == HostState::Online);
            // A session made after the app found no tmux here is new: never start it hidden.
            let idle = prev
                .as_ref()
                .is_some_and(|p| matches!(p.state, HostState::Idle | HostState::NoTmux));
            p.restore(&mut self.m, &v, first && !idle);
        }
        // Order: drop gone sessions; a new one goes right after its name-order predecessor.
        let order = self.m.order.entry(h).or_default();
        order.retain(|id| v.sessions.iter().any(|s| s.key.id == *id));
        let mut by_name: Vec<&SessionInfo> = v.sessions.iter().collect();
        by_name.sort_by(|a, b| a.name.cmp(&b.name));
        let mut at = 0;
        for s in by_name {
            match order.iter().position(|id| *id == s.key.id) {
                Some(p) => at = p + 1,
                None => {
                    order.insert(at, s.key.id.clone());
                    at += 1;
                }
            }
        }
        match self.m.hosts.iter_mut().find(|x| x.id == h) {
            Some(x) => *x = v,
            None => {
                self.m.hosts.push(v);
                self.m.hosts.sort_by_key(|x| x.id);
            }
        }
        // Reduced motion draws no flights: queue none, so the loop doesn't redraw for nothing.
        let animate = !self.cfg.reduce_motion;
        self.peers.on_host(&self.m.hosts, h, first, animate, now);
        // The relayout below widens gaps for a changed link set.
        self.m.links = self.peers.links();
        for (k, _) in gone {
            self.m.forget(&k);
            self.drop_tile(&k);
            self.overlays.toasts.retain(|t| t.key != k);
        }
        self.sync_font_base();
        self.m.relayout(self.cfg.reduce_motion);
        self.sync_tiles(h);
        self.auto_fit();
        self.check_restored_cam();
        self.focus_wanted();
        // A `Created` session that never shows up (killed at once, failed) stops waiting.
        if let Some(k) = self.want_focus.clone().filter(|k| k.host == h) {
            self.m.want_focus_seen = self.m.want_focus_seen.saturating_add(1);
            let present = self.m.session(&k).is_some();
            if !present && self.m.want_focus_seen >= 2 {
                self.want_focus = None;
            }
        }
    }

    /// Copies what `Model::font_base` needs; call before a relayout that follows a change.
    pub(super) fn sync_font_base(&mut self) {
        self.m.font_px = self.cfg.font_size;
        self.m.new_size = (self.cfg.new_cols, self.cfg.new_rows);
        self.m.cell_aspect = self.cell_aspect;
    }

    /// After `Created(k)`: focus and fly to `k` once it appears.
    fn focus_wanted(&mut self) {
        if let Some(k) = self.want_focus.clone()
            && self.m.rects.contains_key(&k)
        {
            self.want_focus = None;
            self.focus(&k);
            self.zoom_to(&k);
        }
    }

    pub(super) fn focus(&mut self, k: &SessionKey) {
        // Focus moving to another tile ends full screen: keys never go to a hidden tile.
        if self.fullscreen.as_ref().is_some_and(|f| &f.0 != k) {
            self.exit_fullscreen();
        }
        self.m.focus = Some(k.clone());
        // Status changes only on a hook event; focus just clears the tile's toast.
        toasts::on_focus(&mut self.overlays.toasts, k);
    }

    /// Until the user moves the camera, keep everything in view as hosts appear.
    pub(super) fn auto_fit(&mut self) {
        if self.cam_touched || self.fly.is_some() || self.viewport.x <= 0.0 {
            return;
        }
        if let Some(b) = self.m.bounds_all() {
            self.camera = self.fit_cam_max(b, 48.0, 1.0);
            self.zoom_changed = std::time::Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use tc_types::{AgentStatus, TmuxEvent};

    /// On-screen line px of a default-size session at zoom 1.
    fn line_px(c: &super::super::AppCore) -> f32 {
        let r = c.m.rects[&key(0, 0)].target();
        let (cols, rows) = (c.cfg.new_cols, c.cfg.new_rows);
        tc_layout::letterbox(tc_layout::content_rect(r), cols, rows, c.cell_aspect).h / rows as f32
    }

    /// Screen point over host `h`'s frame header whose hit is `FrameAction(h)`, if any.
    fn frame_button(c: &super::super::AppCore, h: tc_types::HostId) -> Option<tc_types::Vec2> {
        let r = c.m.frames_now.iter().find(|(id, _)| *id == h)?.1;
        let r = c.camera.rect_to_screen(r, c.viewport);
        let mut x = r.x.max(0.0);
        while x < r.right().min(c.viewport.x) {
            for dy in [12.0, 20.0, 28.0] {
                let p = tc_types::Vec2::new(x, r.y + dy * c.camera.zoom);
                if c.hit_at(p) == tc_ui::input::Hit::FrameAction(h) {
                    return Some(p);
                }
            }
            x += 1.0;
        }
        None
    }

    #[test]
    fn auto_fit_never_magnifies_a_lone_session() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        assert!(!c.cam_touched);
        assert!(c.camera.zoom <= 1.0 + 1e-4, "zoom {}", c.camera.zoom);
    }

    #[test]
    fn frame_button_prepares_the_hook() {
        use tc_types::{HookState, TmuxCmd};
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        assert_eq!(frame_button(&c, 0), None); // not checked yet: no button
        c.inject(TmuxEvent::Hook {
            host: 0,
            state: HookState::Outdated,
        });
        let p = frame_button(&c, 0).expect("update button");
        click(&mut c, p, Default::default());
        assert_eq!(c.sent, vec![TmuxCmd::PrepareHook(0)]);
        c.inject(TmuxEvent::HookPlan {
            host: 0,
            diff: String::new(),
            settings: vec![(".claude".into(), "{}".into())],
        });
        let Some(tc_ui::input::Dialog::InstallHook { title, update, .. }) = &c.overlays.dialog
        else {
            panic!("no dialog")
        };
        assert_eq!(title, "Update status hook on localhost?");
        assert!(*update);
        c.overlays.dialog = None;
        c.inject(TmuxEvent::HookInstalled(0));
        assert_eq!(frame_button(&c, 0), None);
    }

    fn with(status: AgentStatus, since: u64) -> TmuxEvent {
        let mut s = session(0, 0, "s0", status);
        s.since = Some(since);
        host(0, vec![s])
    }

    fn status_of(c: &super::super::AppCore) -> AgentStatus {
        c.m.host(0).unwrap().sessions[0].status
    }

    #[test]
    fn focus_never_changes_status() {
        for st in [AgentStatus::Exited, AgentStatus::Asking] {
            let mut c = core();
            c.inject(with(AgentStatus::Working, 100));
            c.inject(with(st, 200));
            c.focus(&key(0, 0));
            assert_eq!(status_of(&c), st, "only a hook event changes status");
            c.inject(with(st, 200));
            assert_eq!(status_of(&c), st);
        }
    }

    /// Host 0 with sessions named by `names`, ids `$i` from the given numbers.
    fn named(names: &[(usize, &str)]) -> TmuxEvent {
        let v = names
            .iter()
            .map(|(i, n)| session(0, *i, n, AgentStatus::None))
            .collect();
        host(0, v)
    }

    fn host0_order(c: &super::super::AppCore) -> Vec<tc_types::SessionKey> {
        c.m.layout_order()
            .into_iter()
            .filter(|k| k.host == 0)
            .collect()
    }

    #[test]
    fn new_session_lands_in_name_order() {
        let mut c = core();
        c.inject(named(&[(1, "b"), (3, "d")]));
        c.inject(named(&[(1, "b"), (2, "c"), (3, "d")]));
        assert_eq!(host0_order(&c), vec![key(0, 1), key(0, 2), key(0, 3)]);
    }

    #[test]
    fn sort_by_name_undoes_a_reorder() {
        let mut c = core();
        c.inject(named(&[(1, "b"), (2, "c"), (3, "d")]));
        let o = c.m.order.get_mut(&0).unwrap();
        let d = o.pop().unwrap();
        o.insert(0, d);
        c.m.relayout(false);
        assert_eq!(host0_order(&c), vec![key(0, 3), key(0, 1), key(0, 2)]);
        c.m.sort_by_name(0);
        assert_eq!(host0_order(&c), vec![key(0, 1), key(0, 2), key(0, 3)]);
    }

    #[test]
    fn hidden_sessions_get_no_slot() {
        let mut c = core();
        c.inject(plain(0, 2));
        c.m.hidden.insert(key(0, 1));
        c.m.relayout(false);
        assert!(c.m.is_hidden(&key(0, 1)));
        assert_eq!(c.m.layout_order(), vec![key(0, 0)]);
        c.m.forget(&key(0, 1));
        assert!(!c.m.is_hidden(&key(0, 1)));
    }

    #[test]
    fn want_focus_expires() {
        let mut c = core();
        c.inject(plain(0, 1));
        c.inject(TmuxEvent::Created(key(0, 7)));
        c.inject(plain(0, 1));
        assert_eq!(
            c.want_focus,
            Some(key(0, 7)),
            "one view may predate the session"
        );
        c.inject(plain(0, 1));
        assert_eq!(c.want_focus, None);
    }

    fn in_state(state: tc_types::HostState) -> TmuxEvent {
        let TmuxEvent::Host(mut v) = plain(0, 1) else {
            unreachable!()
        };
        v.state = state;
        v.sessions.clear();
        TmuxEvent::Host(v)
    }

    #[test]
    fn probing_after_online_marks_tiles_disconnected() {
        let mut c = core();
        c.inject(plain(0, 1));
        assert!(!c.m.anim[&key(0, 0)].disconnected);
        c.inject(in_state(tc_types::HostState::Probing));
        assert!(c.m.anim[&key(0, 0)].disconnected);
    }

    #[test]
    fn usage_rows_survive_a_reconnect() {
        let mut c = core();
        let tc_types::TmuxEvent::Host(mut v) = plain(0, 1) else {
            unreachable!()
        };
        v.usage = vec![tc_types::AccountUsage {
            name: "claude".into(),
            five: Some(tc_types::UsageWindow {
                pct: 10.0,
                resets: 1,
            }),
            week: None,
            seen: 1,
        }];
        c.inject(tc_types::TmuxEvent::Host(v));
        settle(&mut c);
        let tall = c.m.tiles_now[&key(0, 0)].y;
        let bare = plain(0, 1);
        let tc_types::TmuxEvent::Host(b) = &bare else {
            unreachable!()
        };
        assert!(b.usage.is_empty());
        for st in [
            tc_types::HostState::Probing,
            tc_types::HostState::Offline {
                error: "gone".into(),
            },
        ] {
            c.inject(in_state(st));
            settle(&mut c);
            assert_eq!(c.m.host(0).unwrap().usage.len(), 1);
            assert_eq!(c.m.tiles_now[&key(0, 0)].y, tall);
        }
    }

    #[test]
    fn offline_records_since() {
        let mut c = core();
        c.inject(plain(0, 1));
        c.inject(in_state(tc_types::HostState::Offline {
            error: "gone".into(),
        }));
        assert!(c.m.host_since[&0] > 0);
        c.inject(plain(0, 1));
        assert!(!c.m.host_since.contains_key(&0));
    }

    #[test]
    fn font_size_sets_line_height() {
        for f in [10.0, 16.0, 30.0] {
            let mut c = core();
            c.cfg.font_size = Some(f);
            c.inject(plain(0, 1));
            let want = f * super::LINE_RATIO;
            assert!(
                (line_px(&c) / want - 1.0).abs() < 0.01,
                "{f}: {}",
                line_px(&c)
            );
        }
    }

    #[test]
    fn no_font_size_keeps_cells() {
        let mut c = core();
        c.inject(plain(0, 1));
        let r = c.m.rects[&key(0, 0)].target();
        assert_eq!((r.w, r.h), (tc_layout::CELL_W, tc_layout::CELL_H));
    }

    #[test]
    fn failed_command_shows_error_toast() {
        let mut c = core();
        c.inject(plain(0, 1));
        c.inject(TmuxEvent::Failed {
            host: 0,
            message: "devbox isn't connected".into(),
        });
        let t = &c.toasts_for_test()[0];
        assert_eq!(t.kind, AgentStatus::None);
        assert_eq!(t.title, "devbox isn't connected");
        assert_eq!(t.deadline, None);
        c.inject(TmuxEvent::Failed {
            host: 0,
            message: "devbox isn't connected".into(),
        });
        let t = c.toasts_for_test();
        assert_eq!(t.len(), 1, "a repeat is counted, not stacked");
        assert_eq!(t[0].title, "devbox isn't connected (×2)");
    }

    #[test]
    fn every_error_is_logged_once() {
        use std::cell::RefCell;
        thread_local!(static LINES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) });
        // Lines are per thread, so parallel tests don't see each other's.
        struct Cap;
        impl log::Log for Cap {
            fn enabled(&self, _: &log::Metadata) -> bool {
                true
            }
            fn log(&self, r: &log::Record) {
                LINES.with(|l| l.borrow_mut().push(r.args().to_string()));
            }
            fn flush(&self) {}
        }
        static CAP: Cap = Cap;
        let _ = log::set_logger(&CAP);
        log::set_max_level(log::LevelFilter::Warn);
        let mut c = core();
        LINES.with(|l| l.borrow_mut().clear());
        c.report_error("boom".into());
        c.service_died();
        assert_eq!(LINES.with(|l| l.take()), ["boom", "tmux service stopped"]);
    }

    /// 8 sessions on host 0, $i owning /s/i; with `all`, each received one message from
    /// every other (28 links).
    fn peers8(all: bool) -> TmuxEvent {
        let v = (0..8)
            .map(|i| {
                let mut s = session(0, i, &format!("s{i}"), AgentStatus::None);
                s.peer_socks = vec![format!("/s/{i}")];
                if all {
                    s.recv = (0..8)
                        .filter(|&j| j != i)
                        .map(|j| (format!("uds:/s/{j}"), format!("{j} p")))
                        .collect();
                }
                s
            })
            .collect();
        host(0, v)
    }

    /// Each tile's gap to its nearest neighbour to the right and below.
    fn neighbour_gaps(c: &super::super::AppCore) -> Vec<f32> {
        let rs: Vec<tc_types::Rect> = c.m.rects.values().map(|r| r.target()).collect();
        let mut out = Vec::new();
        for a in &rs {
            let right = rs
                .iter()
                .filter(|b| b.y < a.bottom() && a.y < b.bottom() && b.x >= a.right())
                .map(|b| b.x - a.right())
                .reduce(f32::min);
            let below = rs
                .iter()
                .filter(|b| b.x < a.right() && a.x < b.right() && b.y >= a.bottom())
                .map(|b| b.y - a.bottom())
                .reduce(f32::min);
            out.extend(right.into_iter().chain(below));
        }
        out
    }

    #[test]
    fn all_to_all_gets_own_lanes() {
        use tc_types::{Rect, Vec2};
        let mut c = core();
        c.inject(peers8(true));
        assert_eq!(c.peers.links().len(), 28);
        let gaps = neighbour_gaps(&c);
        assert!(gaps.iter().any(|g| *g > 48.5), "gaps {gaps:?}");
        // The routes as the app draws them on the final layout (tc-ui links::compute_routes):
        // no two routes may share a line where their spans overlap.
        let (frames, out) = c.m.plan_layout();
        let mut pairs: Vec<_> =
            c.m.links
                .iter()
                .map(|(a, b)| if a <= b { (a, b) } else { (b, a) })
                .collect();
        pairs.sort();
        pairs.dedup();
        for zoom in [1.0f32, 0.25] {
            let s = tc_ui::chrome::chrome_scale(zoom);
            let bar_h = tc_layout::TITLE_H * s;
            let up = tc_layout::TITLE_H * (s - 1.0);
            // chrome::outer_rect: the title bar grows up out of the tile.
            let tiles: Vec<(&tc_types::SessionKey, Rect)> = out
                .tiles
                .iter()
                .map(|(k, r)| (k, Rect::new(r.x, r.y - up, r.w, r.h + up)))
                .collect();
            // Mirrors tc-ui frames::band (pub(crate)): constants SIZE 14, MIN_SCREEN 11,
            // MAX_SIZE 85, BAND_PAD 4, DIVIDER_GAP 6 px capped at 8.
            let bands: Vec<Rect> = super::header_bands(&frames, &out)
                .into_iter()
                .map(|r| {
                    let bottom = r.y + r.h - up - (6.0 / zoom).min(8.0);
                    let h = ((11.0 / zoom).clamp(14.0, 85.0) * 1.2 + 4.0).max(bottom - r.y);
                    Rect::new(r.x, bottom - h, r.w, h)
                })
                .collect();
            let all: Vec<Rect> = tiles.iter().map(|t| t.1).chain(bands.clone()).collect();
            let rect_of = |k: &tc_types::SessionKey| tiles.iter().find(|t| t.0 == k).map(|t| t.1);
            let (mut routes, mut ends) = (Vec::new(), Vec::new());
            for (a, b) in &pairs {
                let (ra, rb) = (rect_of(a).unwrap(), rect_of(b).unwrap());
                let others: Vec<Rect> = tiles
                    .iter()
                    .filter(|t| t.0 != *a && t.0 != *b)
                    .map(|t| t.1)
                    .chain(bands.iter().copied())
                    .collect();
                let r = tc_ui::route::route(ra, rb, &others, bar_h);
                routes.push(r.unwrap_or_else(|| panic!("zoom {zoom}: {a:?}-{b:?} unroutable")));
                ends.push((ra, rb));
            }
            tc_ui::route::assign_lanes(&mut routes, &ends, &all);
            // (route, vertical, line coord, lo, hi) per segment.
            let segs: Vec<(usize, bool, f32, f32, f32)> = routes
                .iter()
                .enumerate()
                .flat_map(|(ri, r)| {
                    r.pts.windows(2).map(move |w| {
                        let (p, q): (Vec2, Vec2) = (w[0], w[1]);
                        if (p.x - q.x).abs() < 1e-3 {
                            (ri, true, p.x, p.y.min(q.y), p.y.max(q.y))
                        } else {
                            (ri, false, p.y, p.x.min(q.x), p.x.max(q.x))
                        }
                    })
                })
                .collect();
            for (i, s) in segs.iter().enumerate() {
                for t in &segs[i + 1..] {
                    let overlap = s.4.min(t.4) - s.3.max(t.3);
                    assert!(
                        s.0 == t.0 || s.1 != t.1 || (s.2 - t.2).abs() > 1e-3 || overlap <= 1e-3,
                        "zoom {zoom}: routes {} and {} share a line: {s:?} {t:?}",
                        s.0,
                        t.0
                    );
                }
            }
        }
    }

    #[test]
    fn relayout_is_stable() {
        let mut c = core();
        c.inject(peers8(true));
        let snap = |c: &super::super::AppCore| {
            let mut t: Vec<_> =
                c.m.rects
                    .iter()
                    .map(|(k, r)| (k.clone(), r.target()))
                    .collect();
            t.sort_by(|a, b| a.0.cmp(&b.0));
            let f: Vec<_> =
                c.m.frame_rects
                    .iter()
                    .map(|(h, r)| (*h, r.target()))
                    .collect();
            (t, f)
        };
        let before = snap(&c);
        c.m.relayout(false);
        c.m.relayout(false);
        assert_eq!(snap(&c), before);
    }

    #[test]
    fn no_links_keeps_48() {
        let mut c = core();
        c.inject(peers8(false));
        assert!(c.peers.links().is_empty());
        let gaps = neighbour_gaps(&c);
        assert!(!gaps.is_empty());
        assert!(
            gaps.iter().all(|g| (g - 48.0).abs() < 0.01),
            "gaps {gaps:?}"
        );
    }

    #[test]
    fn new_link_triggers_relayout() {
        let mut c = core();
        c.inject(peers8(false));
        assert!(neighbour_gaps(&c).iter().all(|g| (g - 48.0).abs() < 0.01));
        c.inject(peers8(true));
        assert_eq!(c.m.links.len(), 28);
        let gaps = neighbour_gaps(&c);
        assert!(gaps.iter().any(|g| *g > 48.5), "gaps {gaps:?}");
    }
}
