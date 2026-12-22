//! Applies `Interact` intents to the model and camera.

use tc_types::{Rect, SessionKey, TmuxCmd};
use tc_ui::input::TileButton;
use tc_ui::interact::Intent;

use super::{AppCore, Effect};

impl AppCore {
    pub(super) fn apply(&mut self, i: Intent, fx: &mut Vec<Effect>) {
        let rm = self.cfg.reduce_motion;
        match i {
            Intent::Focus(k) => self.focus(&k),
            Intent::ZoomToggle(k) => self.zoom_toggle(&k),
            Intent::StartRename(k) => self.start_rename(&k),
            Intent::OpenCard(k) => {
                self.focus(&k);
                self.zoom_to(&k);
            }
            Intent::MoveGroup(moves) => {
                let mut regrid = false;
                for (key, pos) in moves {
                    self.m.dragging.insert(key.clone());
                    // Out of its grid, if it was in one: it is a free tile now.
                    if let Some(o) = self.m.order.get_mut(&key.host)
                        && o.contains(&key.id)
                    {
                        o.retain(|id| *id != key.id);
                        regrid = true;
                    }
                    self.m.free.insert(key.clone(), pos);
                    if let Some(r) = self.m.rects.get_mut(&key) {
                        let v = r.value();
                        r.jump(Rect::new(pos.x, pos.y, v.w, v.h));
                    }
                }
                if regrid {
                    self.m.relayout(rm);
                }
                self.m.refresh_now();
            }
            Intent::DragTo { key, pos } => {
                self.m.dragging.insert(key.clone());
                if let Some(p) = self.m.free.get_mut(&key) {
                    *p = pos;
                }
                if let Some(r) = self.m.rects.get_mut(&key) {
                    let v = r.value();
                    r.jump(Rect::new(pos.x, pos.y, v.w, v.h));
                }
                self.m.refresh_now();
            }
            Intent::Reorder { key, index } => {
                if let Some(o) = self.m.order.get_mut(&key.host) {
                    o.retain(|id| *id != key.id);
                    o.insert(index.min(o.len()), key.id.clone());
                }
                self.m.relayout(rm);
            }
            Intent::BreakOut { key, pos } => {
                if let Some(o) = self.m.order.get_mut(&key.host) {
                    o.retain(|id| *id != key.id);
                }
                self.m.free.insert(key, pos);
                self.m.relayout(rm);
            }
            Intent::SnapBack { key, index } => {
                self.m.free.remove(&key);
                let o = self.m.order.entry(key.host).or_default();
                o.retain(|id| *id != key.id);
                o.insert(index.min(o.len()), key.id.clone());
                self.m.magnet = Some(key);
                self.m.dragging.clear();
                self.m.relayout(rm);
            }
            Intent::EndDrag(_) => {
                self.m.dragging.clear();
                self.m.relayout(rm);
            }
            Intent::SetSelection(keys) => {
                let now = self.now();
                for k in &keys {
                    if !self.m.selection.contains(k) {
                        self.m.anim.entry(k.clone()).or_default().selected_at = Some(now);
                    }
                }
                self.m.selection = keys.into_iter().collect();
            }
            Intent::ScaleTiles { keys, factor } => {
                let (cap, _) = self.capture();
                for k in keys {
                    let s0 = cap.get(&k).copied().unwrap_or(1.0);
                    self.m.scales.insert(k, s0 * factor);
                }
                self.m.relayout(rm);
            }
            Intent::ScaleAll { factor } => {
                let (_, c0) = self.capture();
                self.m.cell_scale = c0 * factor;
                self.m.relayout(rm);
            }
            Intent::EndResize => self.scale_capture = None,
            Intent::Pan(d) => self.pan(d),
            Intent::Button(k, b) => match b {
                TileButton::Close => self.hide(&k),
                TileButton::Reset => {
                    self.m.scales.remove(&k);
                    self.m.relayout(rm);
                }
                TileButton::FullScreen => self.enter_fullscreen(&k),
            },
            // Select only; the next poll reports the new window's client size and the tile
            // follows it. Resizing first would shrink the old window (verified on tmux 3.7c).
            Intent::Tab(k, w) => self.send(TmuxCmd::SelectWindow(k, w)),
            Intent::ToggleCheck(k) => {
                if !self.m.selection.remove(&k) {
                    self.m.anim.entry(k.clone()).or_default().selected_at = Some(self.now());
                    self.m.selection.insert(k);
                }
            }
            Intent::Terminal {
                key,
                kind,
                world,
                button,
                mods,
                clicks,
            } => self.terminal_pointer(&key, kind, world, button, mods, clicks, fx),
            Intent::OpenMenu { at, hit } => self.open_menu(at, &hit),
            Intent::Overlay(h) => self.overlay_click(h, fx),
            Intent::CardAct(k, a) => {
                if self.card_act(k.clone(), a) {
                    self.apply(Intent::OpenCard(k), fx);
                }
            }
        }
    }

    fn capture(&mut self) -> (std::collections::HashMap<SessionKey, f32>, f32) {
        let (m, c) = self
            .scale_capture
            .get_or_insert_with(|| (self.m.scales.clone(), self.m.cell_scale));
        (m.clone(), *c)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use tc_types::{Camera, Mods};
    use tc_ui::input::Hit;

    #[test]
    fn card_click_zooms_and_focuses() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let k = key(0, 1);
        c.camera = Camera {
            center: c.m.tiles_now[&k].center(),
            zoom: 0.2,
        };
        c.cam_touched = true;
        let p = find_hit(&c, &k, |h| *h == Hit::Card(k.clone()));
        click(&mut c, p, Mods::default());
        assert_eq!(c.m.focus, Some(k.clone()));
        c.tick(1.0);
        let want = c.tile_cam(c.m.target(&k).unwrap());
        assert!(near_cam(c.camera_for_test(), want), "{:?}", c.camera);
    }
    #[test]
    fn more_row_click_focuses_like_the_card() {
        let mut c = core();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut s = session(0, 1, "s1", tc_types::AgentStatus::Working);
        s.subs = (0..5)
            .map(|n| tc_types::Subagent {
                id: format!("a{n}"),
                kind: format!("k{n}"),
                start: now - 10,
                end: None,
            })
            .collect();
        c.inject(host(
            0,
            vec![session(0, 0, "s0", tc_types::AgentStatus::None), s],
        ));
        settle(&mut c);
        let k = key(0, 1);
        c.camera = Camera {
            center: c.m.tiles_now[&k].center(),
            zoom: 0.2,
        };
        c.cam_touched = true;
        let p = find_hit(&c, &k, |h| *h == Hit::Subs(k.clone()));
        click(&mut c, p, Mods::default());
        assert_eq!(c.m.focus, Some(k.clone()));
    }
}
