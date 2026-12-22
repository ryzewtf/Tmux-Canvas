//! User actions: kill/rename/new-session, menus, dialogs and overlay clicks.

use tc_term::text::selection_text;
use tc_types::{AgentStatus, HostState, SessionKey, TmuxCmd, Vec2};
use tc_ui::input::{Dialog, Hit, Menu, MenuItem};

use super::{AppCore, Effect};

impl AppCore {
    /// The sessions a kill on tile `k` means: the whole selection when `k` is part of a
    /// selection of several, else just `k`. Sorted.
    pub(super) fn kill_targets(&self, k: &SessionKey) -> Vec<SessionKey> {
        if self.m.selection.len() > 1 && self.m.selection.contains(k) {
            let mut v: Vec<_> = self.m.selection.iter().cloned().collect();
            v.sort();
            v
        } else {
            vec![k.clone()]
        }
    }

    /// Asks to kill `keys` (those that still exist); nothing is sent until confirmed.
    pub(super) fn ask_kill(&mut self, keys: &[SessionKey]) {
        let keys: Vec<SessionKey> = keys
            .iter()
            .filter(|k| self.m.session(k).is_some())
            .cloned()
            .collect();
        let (title, body) = match keys.as_slice() {
            [] => return,
            [k] => {
                let s = self.m.session(k).expect("filtered");
                (
                    format!("Kill session {} on {}?", s.name, self.host_name(k.host)),
                    format!("Running: {}", s.command),
                )
            }
            many => (
                format!("Kill {} sessions?", many.len()),
                many.iter()
                    .map(|k| {
                        let name = self.m.session(k).map_or("", |s| s.name.as_str());
                        format!("{name} on {}", self.host_name(k.host))
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        };
        self.overlays.dialog = Some(Dialog::Kill { keys, title, body });
    }

    /// Hides tile `k` (the × button); the dock item brings it back.
    pub(super) fn hide(&mut self, k: &SessionKey) {
        if self.fullscreen.as_ref().is_some_and(|f| &f.0 == k) {
            self.exit_fullscreen();
        }
        self.m.hidden.insert(k.clone());
        if self.m.focus.as_ref() == Some(k) {
            self.m.focus = None;
        }
        self.m.relayout(self.cfg.reduce_motion);
        self.sync_tiles(k.host); // drops the hidden tile's PTY now
    }

    pub(super) fn start_rename(&mut self, k: &SessionKey) {
        if self.m.session(k).is_none() {
            return;
        }
        self.exit_fullscreen(); // full screen doesn't draw the rename field
        let Some(s) = self.m.session(k) else { return };
        let text = s.name.clone();
        self.overlays.rename = Some(tc_ui::input::RenameEdit {
            key: k.clone(),
            cursor: text.chars().count(),
            text,
            error: None,
        });
    }

    /// Picker / canvas-menu hosts: Online or Idle.
    pub(super) fn new_session_hosts(&self) -> Vec<(tc_types::HostId, String)> {
        self.m
            .hosts
            .iter()
            .filter(|h| matches!(h.state, HostState::Online | HostState::Idle))
            .map(|h| (h.id, h.name.clone()))
            .collect()
    }

    pub(super) fn open_menu(&mut self, at: Vec2, hit: &Hit) {
        let items = if let Some(k) = hit.tile() {
            self.focus(k);
            let mut v = vec![MenuItem::Copy, MenuItem::Paste];
            if self.m.session(k).is_some() {
                v.extend([
                    MenuItem::ZoomToTile(k.clone()),
                    MenuItem::Rename(k.clone()),
                    MenuItem::Hide(k.clone()),
                    MenuItem::NewSessionOn(k.host),
                    MenuItem::KillSessions(self.kill_targets(k)),
                ]);
            }
            v
        } else {
            match hit {
                Hit::FrameHeader(h) | Hit::FrameAction(h) => {
                    let mut v = vec![
                        MenuItem::NewSessionOn(*h),
                        MenuItem::SortByName(*h),
                        MenuItem::InstallHook(*h),
                    ];
                    if self
                        .m
                        .host(*h)
                        .is_some_and(|v| matches!(v.state, HostState::Offline { .. }))
                    {
                        v.push(MenuItem::Retry(*h));
                    }
                    v
                }
                Hit::Canvas => self
                    .new_session_hosts()
                    .into_iter()
                    .map(|(h, _)| MenuItem::NewSessionOn(h))
                    .collect(),
                _ => vec![],
            }
        };
        if !items.is_empty() {
            self.overlays.menu = Some(Menu {
                at,
                items,
                hover: None,
                selected: None,
            });
        }
    }

    pub(super) fn run_menu_item(&mut self, item: MenuItem, fx: &mut Vec<Effect>) {
        match item {
            MenuItem::Copy => {
                if let Some(s) = self.focused_selection() {
                    fx.push(Effect::Copy(s));
                }
            }
            MenuItem::Paste => fx.push(Effect::RequestPaste),
            MenuItem::ZoomToTile(k) => self.zoom_toggle(&k),
            MenuItem::Rename(k) => self.start_rename(&k),
            MenuItem::NewSessionOn(h) => self.send(TmuxCmd::NewSession {
                host: h,
                command: None,
            }),
            MenuItem::KillSessions(keys) => self.ask_kill(&keys),
            MenuItem::InstallHook(h) => self.send(TmuxCmd::PrepareHook(h)),
            MenuItem::Retry(h) => self.send(TmuxCmd::Retry(h)),
            MenuItem::Hide(k) => self.hide(&k),
            MenuItem::SortByName(h) => self.m.sort_by_name(h),
        }
    }

    pub(super) fn focused_selection(&self) -> Option<String> {
        let k = self.m.focus.as_ref()?;
        let t = self.rt.map.get(k)?.tile.as_ref()?;
        selection_text(&t.term.lock())
    }

    /// Dialog confirm: kill or install.
    pub(super) fn confirm_dialog(&mut self) {
        match self.overlays.dialog.take() {
            Some(Dialog::Kill { keys, .. }) => {
                // Sessions that vanished while the dialog was open are skipped.
                let live: Vec<_> = keys
                    .into_iter()
                    .filter(|k| self.m.session(k).is_some())
                    .collect();
                for k in live {
                    self.send(TmuxCmd::Kill(k));
                }
            }
            Some(Dialog::InstallHook { host, settings, .. }) => {
                self.send(TmuxCmd::InstallHook { host, settings })
            }
            None => {}
        }
    }

    pub(super) fn pick_host(&mut self, n: usize) {
        if let Some(p) = self.overlays.picker.take()
            && let Some((h, _)) = p.hosts.get(n)
        {
            self.send(TmuxCmd::NewSession {
                host: *h,
                command: None,
            });
        }
    }

    /// Jump picker row `n`: closes the picker, unhides the session, shows its asking pane when it
    /// needs you, focuses it and flies to it.
    /// Brings a hidden tile back (grid slot and PTY); false if it wasn't hidden.
    pub(super) fn unhide(&mut self, k: &SessionKey) -> bool {
        if !self.m.hidden.remove(k) {
            return false;
        }
        self.m.relayout(self.cfg.reduce_motion);
        self.sync_tiles(k.host);
        true
    }

    pub(super) fn jump_to(&mut self, n: usize) {
        let j = self.overlays.jump.take();
        let Some(k) = j.and_then(|j| j.matches.get(n).cloned()) else {
            return;
        };
        self.unhide(&k);
        if !self.m.rects.contains_key(&k) {
            return;
        }
        let st = self.m.session(&k).map(|s| s.status);
        let urgent = matches!(st, Some(AgentStatus::Asking | AgentStatus::Exited));
        if urgent {
            self.reveal_urgent_pane(&k); // focuses and flies too
        } else {
            self.focus(&k);
            self.zoom_to(&k);
        }
    }

    pub(super) fn overlay_click(&mut self, h: Hit, fx: &mut Vec<Effect>) {
        match h {
            Hit::Toast(n) => {
                let Some(t) = self.overlays.toasts.get(n) else {
                    return;
                };
                let k = t.key.clone();
                let urgent = matches!(t.kind, AgentStatus::Asking | AgentStatus::Exited);
                if k.id == "!more" {
                    // "+N more need you": take the user to the next one; the count updates as
                    // they answer.
                    self.next_attention();
                    return;
                }
                if urgent {
                    self.unhide(&k); // the agent is asking: a hidden tile comes back
                }
                if self.m.rects.contains_key(&k) {
                    if urgent {
                        self.reveal_urgent_pane(&k);
                    }
                    self.focus(&k);
                    self.zoom_to(&k);
                } else {
                    self.overlays.toasts.remove(n);
                }
            }
            Hit::ToastClose(n) => {
                if n < self.overlays.toasts.len() {
                    self.overlays.toasts.remove(n);
                }
            }
            Hit::MenuItem(n) => {
                if let Some(m) = self.overlays.menu.take()
                    && let Some(item) = m.items.get(n).cloned()
                {
                    self.run_menu_item(item, fx);
                }
            }
            Hit::DialogConfirm => self.confirm_dialog(),
            Hit::DialogCancel => self.overlays.dialog = None,
            Hit::DialogBlank => {
                // Outside a picker closes it; a dialog's blank area does nothing.
                if self.overlays.dialog.is_none() {
                    if self.overlays.picker.is_some() {
                        self.overlays.picker = None;
                    } else {
                        self.overlays.jump = None;
                    }
                }
            }
            Hit::PickerItem(n) => self.pick_host(n),
            Hit::JumpItem(n) => self.jump_to(n),
            Hit::DockSession(k) => {
                self.unhide(&k);
                if self.m.rects.contains_key(&k) {
                    self.focus(&k);
                    self.zoom_to(&k);
                }
            }
            Hit::DockHost(h) => {
                if let Some(r) = self.m.frame_target(h) {
                    let c = self.fit_cam(r, 48.0);
                    self.zoomed = None;
                    self.fly_to(c);
                }
            }
            Hit::DockToggle => self.dock.show(self.now()),
            Hit::HelpButton => self.overlays.help = true,
            Hit::HelpClose => self.overlays.help = false,
            Hit::FrameAction(h) => match self.m.host(h).map(|v| v.state.clone()) {
                Some(HostState::NeedsAuth | HostState::HostKeyChanged) => self.open_login(h),
                Some(HostState::Offline { .. } | HostState::NoTmux | HostState::TooOld { .. }) => {
                    self.send(TmuxCmd::Retry(h))
                }
                Some(HostState::Online) => self.send(TmuxCmd::PrepareHook(h)),
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::PointerInput;
    use super::super::test_util::*;
    use super::*;
    use tc_types::{Mods, TmuxEvent};
    use tc_ui::input::TileButton;

    #[test]
    fn toast_click_reveals_the_urgent_pane() {
        let mut c = core();
        c.inject(plain(0, 2));
        let mut v = plain(0, 2);
        if let TmuxEvent::Host(h) = &mut v {
            h.sessions[1].status = AgentStatus::Asking;
            h.sessions[1].urgent_pane = "%2".into();
            h.sessions[1].urgent_window = "@1".into();
        }
        c.inject(v);
        assert_eq!(c.toasts_for_test().len(), 1);
        assert_eq!(c.toasts_for_test()[0].title, "s1 needs you");
        settle(&mut c);
        let p = Vec2::new(c.viewport.x - 200.0, 30.0);
        assert_eq!(c.hit_at(p), Hit::Toast(0));
        click(&mut c, p, Mods::default());
        let k = key(0, 1);
        assert!(
            c.sent
                .contains(&TmuxCmd::SelectPane(k.clone(), "%2".into())),
            "{:?}",
            c.sent
        );
        assert_eq!(c.m.focus, Some(k.clone()));
        assert!(c.toasts_for_test().is_empty());
        c.tick(1.0);
        let want = c.tile_cam(c.m.target(&k).unwrap());
        assert!(near_cam(c.camera, want));
    }

    #[test]
    fn toast_for_a_hidden_tile_unhides_and_goes_there() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let k = key(0, 1);
        c.hide(&k);
        let mut v = plain(0, 2);
        if let TmuxEvent::Host(h) = &mut v {
            h.sessions[1].status = AgentStatus::Asking;
        }
        c.inject(v);
        settle(&mut c);
        let p = Vec2::new(c.viewport.x - 200.0, 30.0);
        assert_eq!(c.hit_at(p), Hit::Toast(0));
        click(&mut c, p, Mods::default());
        assert!(!c.m.hidden.contains(&k), "the asking tile comes back");
        assert_eq!(c.m.focus, Some(k));
    }

    #[test]
    fn more_summary_click_goes_to_an_asking_session() {
        let mut c = core();
        c.inject(plain(0, 6));
        settle(&mut c);
        let mut v = plain(0, 6);
        if let TmuxEvent::Host(h) = &mut v {
            for s in &mut h.sessions {
                s.status = AgentStatus::Asking;
            }
        }
        c.inject(v);
        settle(&mut c);
        let n = c
            .toasts_for_test()
            .iter()
            .position(|t| t.key.id == "!more")
            .expect("summary");
        let mut fx = vec![];
        c.overlay_click(Hit::Toast(n), &mut fx);
        let f = c.m.focus.clone().expect("went somewhere");
        assert_eq!(c.m.session(&f).map(|s| s.status), Some(AgentStatus::Asking));
        assert!(
            c.toasts_for_test().iter().any(|t| t.key.id == "!more"),
            "summary stays"
        );
    }

    #[test]
    fn kill_needs_confirm() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        let k = key(0, 0);
        let r = c.camera.rect_to_screen(c.m.tiles_now[&k], c.viewport);
        c.on_pointer(PointerInput::Move {
            pos: r.center(),
            mods: Mods::default(),
        });
        c.ask_kill(std::slice::from_ref(&k));
        assert_eq!(
            c.overlays.dialog,
            Some(Dialog::Kill {
                keys: vec![k.clone()],
                title: "Kill session s0 on localhost?".into(),
                body: "Running: sh".into(),
            })
        );
        assert!(c.sent.is_empty(), "{:?}", c.sent);
        // Find the confirm button on screen.
        let mut at = None;
        'o: for y in (0..1000).step_by(2) {
            for x in (0..1600).step_by(2) {
                let q = Vec2::new(x as f32, y as f32);
                if c.hit_at(q) == Hit::DialogConfirm {
                    at = Some(q);
                    break 'o;
                }
            }
        }
        click(&mut c, at.unwrap(), Mods::default());
        assert_eq!(c.sent, vec![TmuxCmd::Kill(k)]);
        assert!(c.overlays.dialog.is_none());
    }

    #[test]
    fn close_button_hides_without_killing() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let k = key(0, 0);
        c.focus(&k);
        let r = c.camera.rect_to_screen(c.m.tiles_now[&k], c.viewport);
        c.on_pointer(PointerInput::Move {
            pos: r.center(),
            mods: Mods::default(),
        });
        let close = find_hit(&c, &k, |h| *h == Hit::Button(k.clone(), TileButton::Close));
        click(&mut c, close, Mods::default());
        assert!(c.m.hidden.contains(&k));
        assert_ne!(c.m.focus, Some(k.clone()));
        assert!(c.overlays.dialog.is_none(), "{:?}", c.overlays.dialog);
        assert!(
            !c.sent.iter().any(|m| matches!(m, TmuxCmd::Kill(_))),
            "{:?}",
            c.sent
        );
    }

    #[test]
    fn dock_click_unhides() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let k = key(0, 1);
        let mut fx = vec![];
        c.run_menu_item(MenuItem::Hide(k.clone()), &mut fx);
        assert!(c.m.hidden.contains(&k));
        c.overlay_click(Hit::DockSession(k.clone()), &mut fx);
        assert!(!c.m.hidden.contains(&k));
        assert_eq!(c.m.focus, Some(k));
    }

    #[test]
    fn tile_menu_offers_hide() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        let k = key(0, 0);
        c.open_menu(Vec2::new(10.0, 10.0), &Hit::Title(k.clone()));
        let items = &c.overlays.menu.as_ref().unwrap().items;
        let rename = items.iter().position(|i| *i == MenuItem::Rename(k.clone()));
        assert_eq!(
            items.get(rename.unwrap() + 1),
            Some(&MenuItem::Hide(k)),
            "{items:?}"
        );
    }

    #[test]
    fn tile_menu_has_hide_and_it_works() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let k = key(0, 1);
        c.open_menu(Vec2::new(10.0, 10.0), &Hit::Title(k.clone()));
        let items = c.overlays.menu.take().unwrap().items;
        assert!(items.contains(&MenuItem::Hide(k.clone())), "{items:?}");
        let mut fx = vec![];
        c.run_menu_item(MenuItem::Hide(k.clone()), &mut fx);
        assert!(c.m.hidden.contains(&k));
        assert!(c.sent.is_empty(), "{:?}", c.sent);
    }

    #[test]
    fn sort_by_name_from_the_frame_menu() {
        let mut c = core();
        c.inject(plain(0, 3));
        settle(&mut c);
        c.open_menu(Vec2::new(10.0, 10.0), &Hit::FrameHeader(0));
        let items = c.overlays.menu.take().unwrap().items;
        assert!(items.contains(&MenuItem::SortByName(0)), "{items:?}");
        c.m.order
            .insert(0, vec!["$2".into(), "$0".into(), "$1".into()]);
        let mut fx = vec![];
        c.run_menu_item(MenuItem::SortByName(0), &mut fx);
        let want: Vec<String> = vec!["$0".into(), "$1".into(), "$2".into()];
        assert_eq!(c.m.order[&0], want);
    }

    #[test]
    fn too_old_frame_button_retries() {
        let mut c = core();
        let mut v = plain(0, 0);
        if let TmuxEvent::Host(h) = &mut v {
            h.state = HostState::TooOld {
                found: "3.0".into(),
            };
        }
        c.inject(v);
        let mut fx = vec![];
        c.overlay_click(Hit::FrameAction(0), &mut fx);
        assert!(c.sent.contains(&TmuxCmd::Retry(0)), "{:?}", c.sent);
    }

    #[test]
    fn kill_confirm_skips_vanished_sessions() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let (a, b) = (key(0, 0), key(0, 1));
        let mut fx = vec![];
        c.run_menu_item(MenuItem::KillSessions(vec![a.clone(), b.clone()]), &mut fx);
        c.inject(plain(0, 1));
        assert!(c.m.session(&b).is_none());
        c.confirm_dialog();
        assert_eq!(c.sent, vec![TmuxCmd::Kill(a)]);
    }

    #[test]
    fn menu_on_a_selected_tile_kills_the_whole_selection() {
        let mut c = core();
        c.inject(plain(0, 3));
        settle(&mut c);
        let (a, b, other) = (key(0, 0), key(0, 1), key(0, 2));
        c.m.selection = [a.clone(), b.clone()].into_iter().collect();
        c.open_menu(Vec2::new(10.0, 10.0), &Hit::Title(b.clone()));
        let items = &c.overlays.menu.as_ref().unwrap().items;
        assert!(
            items.contains(&MenuItem::KillSessions(vec![a.clone(), b.clone()])),
            "{items:?}"
        );
        let mut fx = vec![];
        c.run_menu_item(MenuItem::KillSessions(vec![a.clone(), b.clone()]), &mut fx);
        assert_eq!(
            c.overlays.dialog,
            Some(Dialog::Kill {
                keys: vec![a.clone(), b.clone()],
                title: "Kill 2 sessions?".into(),
                body: "s0 on localhost, s1 on localhost".into(),
            })
        );
        assert!(c.sent.is_empty());
        c.confirm_dialog();
        assert_eq!(c.sent, vec![TmuxCmd::Kill(a), TmuxCmd::Kill(b)]);
        // A tile outside the selection only offers itself.
        c.open_menu(Vec2::new(10.0, 10.0), &Hit::Title(other.clone()));
        let items = &c.overlays.menu.as_ref().unwrap().items;
        assert!(
            items.contains(&MenuItem::KillSessions(vec![other])),
            "{items:?}"
        );
    }

    #[test]
    fn clicking_a_jump_row_jumps() {
        let mut c = core();
        c.inject(plain(0, 3));
        settle(&mut c);
        let k = key(0, 2);
        c.hide(&k);
        c.overlays.jump = Some(tc_ui::input::JumpPicker {
            query: String::new(),
            matches: vec![key(0, 1), k.clone()],
            selected: 0,
        });
        let mut at = None;
        'o: for y in (0..1000).step_by(4) {
            for x in (0..1600).step_by(4) {
                let q = Vec2::new(x as f32, y as f32);
                if c.hit_at(q) == Hit::JumpItem(1) {
                    at = Some(q);
                    break 'o;
                }
            }
        }
        click(&mut c, at.expect("a second row"), Mods::default());
        assert!(c.overlays.jump.is_none());
        assert!(!c.m.hidden.contains(&k), "unhidden");
        assert_eq!(c.m.focus, Some(k));
    }

    #[test]
    fn the_question_mark_opens_the_shortcuts() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        let r = c.with_ui(tc_ui::help::button_rect);
        click(&mut c, r.center(), Mods::default());
        assert!(c.overlays.help);
        let scrim = Vec2::new(c.viewport.x - 5.0, 5.0);
        click(&mut c, scrim, Mods::default());
        assert!(!c.overlays.help, "a click on the scrim closes it");
    }

    #[test]
    fn the_question_mark_shows_a_pointer() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        let r = c.with_ui(tc_ui::help::button_rect);
        let fx = c.on_pointer(PointerInput::Move {
            pos: r.center(),
            mods: Mods::default(),
        });
        assert!(
            fx.iter()
                .any(|e| matches!(e, Effect::Cursor(super::super::CursorKind::Pointer))),
            "{fx:?}"
        );
    }
}
