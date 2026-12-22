//! Keyboard: dialog, pickers, rename field, menu, app shortcuts, copy/paste, then the terminal.

use alacritty_terminal::term::TermMode;
use tc_layout::{TITLE_H, neighbor};
use tc_term::keys::{encode_key, encode_paste};
use tc_term::text::select_clear;
use tc_types::{AgentStatus, Dir, Mods, Rect, SessionKey, TmuxCmd};
use tc_ui::input::{Hit, HostPicker, JumpPicker};
use tc_ui::menu::menu_move;
use winit::keyboard::{Key, NamedKey};

use super::{AppCore, Effect, KeyInput};

const RENAME_ERROR: &str = "Names can't be empty or contain : or .";

fn named(k: &Key) -> Option<NamedKey> {
    match k {
        Key::Named(n) => Some(*n),
        _ => None,
    }
}

/// The lowercase letter of a character key: the layout-independent base key when known.
fn letter(k: &KeyInput) -> Option<char> {
    let c = match &k.key {
        Key::Character(c) => k.base.or_else(|| c.chars().next())?,
        _ => return None,
    };
    Some(c.to_ascii_lowercase())
}

impl AppCore {
    pub(super) fn key(&mut self, k: KeyInput) -> Vec<Effect> {
        let mut fx = Vec::new();
        if !k.pressed {
            return fx;
        }
        let nk = named(&k.key);
        let esc = nk == Some(NamedKey::Escape);
        let enter = nk == Some(NamedKey::Enter);
        // 1. Dialog (modal).
        if self.overlays.dialog.is_some() {
            if enter {
                self.confirm_dialog();
            } else if esc {
                self.overlays.dialog = None;
            }
            return fx;
        }
        // 1b. Shortcuts window (modal): Esc or the help key closes it; nothing else acts.
        if self.overlays.help {
            let help_key = k.mods.contains(self.cfg.modifier)
                && self.cfg.modifier != Mods::default()
                && matches!(letter(&k), Some('/' | '?'));
            if esc || help_key {
                self.overlays.help = false;
            }
            return fx;
        }
        // 2. Host picker (modal).
        if let Some(p) = &mut self.overlays.picker {
            match nk {
                Some(NamedKey::ArrowUp) => p.selected = p.selected.saturating_sub(1),
                Some(NamedKey::ArrowDown) => {
                    p.selected = (p.selected + 1).min(p.hosts.len().saturating_sub(1))
                }
                Some(NamedKey::Enter) => {
                    let n = p.selected;
                    self.pick_host(n);
                }
                Some(NamedKey::Escape) => self.overlays.picker = None,
                _ => {}
            }
            return fx;
        }
        // 2b. Jump picker (modal).
        if self.overlays.jump.is_some() {
            self.jump_key(&k);
            return fx;
        }
        // 3. Rename field.
        if self.overlays.rename.is_some() {
            self.rename_key(&k);
            return fx;
        }
        // 4. Menu (modal): arrows move the highlight, Enter runs it, Esc closes.
        if let Some(m) = &mut self.overlays.menu {
            match nk {
                Some(NamedKey::ArrowUp) => menu_move(m, -1),
                Some(NamedKey::ArrowDown) => menu_move(m, 1),
                Some(NamedKey::Enter) => {
                    if let Some(item) = m.selected.and_then(|n| m.items.get(n).cloned()) {
                        self.overlays.menu = None;
                        self.run_menu_item(item, &mut fx);
                    }
                }
                Some(NamedKey::Escape) => self.overlays.menu = None,
                _ => {}
            }
            return fx;
        }
        // 5. App modifier, in full screen too.
        let m = self.cfg.modifier;
        if m != Mods::default() && k.mods.contains(m) && self.app_key(&k) {
            return fx;
        }
        // 6–7. Copy / paste.
        let cs = k.mods.ctrl && k.mods.shift && !k.mods.alt;
        if cs && letter(&k) == Some('c') {
            if let Some(s) = self.focused_selection() {
                fx.push(Effect::Copy(s));
            }
            return fx;
        }
        if cs && letter(&k) == Some('v') {
            fx.push(Effect::RequestPaste);
            return fx;
        }
        // 7b. Plain Ctrl + "+", "-", "0": the focused terminal's text size, like a terminal app.
        if k.mods.ctrl && !k.mods.alt && !k.mods.logo {
            let step = match (letter(&k), k.mods.shift) {
                (Some('=' | '+'), _) => Some(1),
                (Some('-'), false) => Some(-1),
                (Some('0'), false) => Some(0),
                _ => None,
            };
            if let Some(s) = step {
                self.text_size(s);
                return fx;
            }
        }
        // 8. Esc cancels a drag.
        if esc && self.interact.busy() {
            for i in self.interact.cancel() {
                self.apply(i, &mut fx);
            }
            return fx;
        }
        // 9. The focused terminal. Typing clears any local selection.
        let Some(f) = self.m.focus.clone() else {
            return fx;
        };
        let down = self.m.anim.get(&f).is_some_and(|a| a.disconnected);
        let enc = |mode| encode_key(&k.key, k.base, k.text.as_deref(), k.mods, mode, k.numpad);
        if let Some(t) = self.focused_tile().filter(|_| !down) {
            let mut term = t.term.lock();
            if let Some(bytes) = enc(*term.mode()) {
                select_clear(&mut term);
                drop(term);
                t.write(bytes);
            }
            return fx;
        }
        // Dead, respawning or disconnected: say so instead of dropping (or queueing) keys.
        if enc(TermMode::empty()).is_some() {
            let label = self
                .m
                .session(&f)
                .map_or_else(|| self.host_name(f.host), |s| s.label().to_owned());
            self.report_error(format!("{label} is not connected — keys are not sent"));
        }
        fx
    }

    fn focused_tile(&self) -> Option<&tc_term::Tile> {
        let k = self.m.focus.as_ref()?;
        self.rt.map.get(k)?.tile.as_ref()
    }

    pub(super) fn paste(&mut self, text: &str) {
        if let Some(r) = &mut self.overlays.rename {
            let at = r
                .text
                .char_indices()
                .nth(r.cursor)
                .map_or(r.text.len(), |(i, _)| i);
            let clean: String = text.chars().filter(|c| !c.is_control()).collect();
            r.text.insert_str(at, &clean);
            r.cursor += clean.chars().count();
            return;
        }
        if let Some(t) = self.focused_tile() {
            let bytes = encode_paste(text, *t.term.lock().mode());
            t.write(bytes);
        }
    }

    fn rename_key(&mut self, k: &KeyInput) {
        let Some(r) = &mut self.overlays.rename else {
            return;
        };
        let byte = |t: &str, n: usize| t.char_indices().nth(n).map_or(t.len(), |(i, _)| i);
        match named(&k.key) {
            Some(NamedKey::Escape) => self.overlays.rename = None,
            Some(NamedKey::Enter) => {
                let t = r.text.clone();
                if t.is_empty() || t.contains([':', '.']) || t.chars().count() > 64 {
                    r.error = Some(RENAME_ERROR.into());
                } else {
                    let key = r.key.clone();
                    self.overlays.rename = None;
                    self.send(TmuxCmd::Rename(key, t));
                }
            }
            Some(NamedKey::Backspace) => {
                if r.cursor > 0 {
                    r.cursor -= 1;
                    let at = byte(&r.text, r.cursor);
                    r.text.remove(at);
                }
            }
            Some(NamedKey::Delete) => {
                if r.cursor < r.text.chars().count() {
                    let at = byte(&r.text, r.cursor);
                    r.text.remove(at);
                }
            }
            Some(NamedKey::ArrowLeft) => r.cursor = r.cursor.saturating_sub(1),
            Some(NamedKey::ArrowRight) => r.cursor = (r.cursor + 1).min(r.text.chars().count()),
            Some(NamedKey::Home) => r.cursor = 0,
            Some(NamedKey::End) => r.cursor = r.text.chars().count(),
            _ => {
                let Some(t) = k.text.as_deref().filter(|_| !k.mods.ctrl) else {
                    return;
                };
                let clean: String = t.chars().filter(|c| !c.is_control()).collect();
                let at = byte(&r.text, r.cursor);
                r.text.insert_str(at, &clean);
                r.cursor += clean.chars().count();
                r.error = None;
            }
        }
    }

    /// Jump picker keys: arrows move, Enter jumps, Esc closes, text edits the query.
    fn jump_key(&mut self, k: &KeyInput) {
        let Some(j) = &mut self.overlays.jump else {
            return;
        };
        match named(&k.key) {
            Some(NamedKey::ArrowUp) => j.selected = j.selected.saturating_sub(1),
            Some(NamedKey::ArrowDown) => {
                j.selected = (j.selected + 1).min(j.matches.len().saturating_sub(1))
            }
            Some(NamedKey::Enter) => {
                let n = j.selected;
                self.jump_to(n);
            }
            Some(NamedKey::Escape) => self.overlays.jump = None,
            Some(NamedKey::Backspace) => {
                j.query.pop();
                self.refilter_jump();
            }
            _ => {
                let Some(t) = k.text.as_deref().filter(|_| !k.mods.ctrl) else {
                    return;
                };
                j.query.extend(t.chars().filter(|c| !c.is_control()));
                self.refilter_jump();
            }
        }
    }

    /// Recomputes the jump picker's matches for its query; the first is selected.
    fn refilter_jump(&mut self) {
        let Some(q) = self.overlays.jump.as_ref().map(|j| j.query.clone()) else {
            return;
        };
        let matches = self.with_ui(|i| tc_ui::jump::jump_matches(i, &q));
        if let Some(j) = &mut self.overlays.jump {
            j.matches = matches;
            j.selected = 0;
        }
    }

    /// True if the key is an app shortcut.
    fn app_key(&mut self, ki: &KeyInput) -> bool {
        let key = &ki.key;
        let dir = match named(key) {
            Some(NamedKey::ArrowLeft) => Some(Dir::Left),
            Some(NamedKey::ArrowRight) => Some(Dir::Right),
            Some(NamedKey::ArrowUp) => Some(Dir::Up),
            Some(NamedKey::ArrowDown) => Some(Dir::Down),
            _ => None,
        };
        if let Some(d) = dir {
            self.focus_dir(d);
            return true;
        }
        if named(key) == Some(NamedKey::Enter) {
            if let Some(k) = self.m.focus.clone() {
                self.zoom_toggle(&k);
            }
            return true;
        }
        let centre = self.viewport * 0.5;
        match (letter(ki), ki.mods.shift) {
            (Some('=' | '+'), false) => self.text_size(1),
            (Some('-'), false) => self.text_size(-1),
            (Some('0'), false) => self.text_size(0),
            (Some('=' | '+'), true) => self.zoom_at(centre, 1.25),
            (Some('-' | '_'), true) => self.zoom_at(centre, 0.8),
            (Some('f'), true) => {
                if self.fullscreen.is_some() {
                    self.exit_fullscreen();
                } else if let Some(f) = self.m.focus.clone() {
                    self.enter_fullscreen(&f);
                }
            }
            _ => return self.app_letter(ki),
        }
        true
    }

    /// App shortcuts by letter, Shift or not.
    fn app_letter(&mut self, ki: &KeyInput) -> bool {
        match letter(ki) {
            Some('m') => self.menu_key(),
            Some('w') => self.next_attention(),
            Some('n') => {
                let hosts = self.new_session_hosts();
                if !hosts.is_empty() {
                    self.overlays.picker = Some(HostPicker { hosts, selected: 0 });
                }
            }
            Some('f') => self.fit_key(),
            Some('p') => {
                self.overlays.jump = Some(JumpPicker {
                    query: String::new(),
                    matches: vec![],
                    selected: 0,
                });
                self.refilter_jump();
            }
            Some('b') => self.dock.toggle(self.now()),
            Some('/' | '?') => self.overlays.help = true,
            Some('r') => {
                if let Some(k) = self.m.focus.clone() {
                    self.start_rename(&k);
                }
            }
            Some('a') => {
                let all: std::collections::HashSet<SessionKey> =
                    self.m.tiles_now.keys().cloned().collect();
                let keys: Vec<SessionKey> = if self.m.selection == all {
                    vec![]
                } else {
                    let mut v: Vec<_> = all.into_iter().collect();
                    v.sort();
                    v
                };
                let mut fx = vec![];
                self.apply(tc_ui::interact::Intent::SetSelection(keys), &mut fx);
            }
            Some('k') => {
                let mut keys: Vec<_> = self.m.selection.iter().cloned().collect();
                keys.sort();
                if keys.is_empty() {
                    keys.extend(self.m.focus.clone());
                }
                self.ask_kill(&keys);
            }
            _ => return false,
        }
        true
    }

    /// mod+M: the focused tile's menu at its title bar, else the canvas menu mid-screen;
    /// the first item highlighted for the keyboard.
    fn menu_key(&mut self) {
        self.exit_fullscreen(); // full screen doesn't draw menus
        let (at, hit) = match self.m.focus.clone() {
            Some(k) => {
                let at = match self.m.tiles_now.get(&k) {
                    Some(r) => {
                        let bar = Rect::new(r.x, r.y, r.w, TITLE_H);
                        self.view().rect_to_screen(bar, self.viewport).center()
                    }
                    None => self.viewport * 0.5,
                };
                (at, Hit::Title(k))
            }
            None => (self.viewport * 0.5, Hit::Canvas),
        };
        self.open_menu(at, &hit);
        if let Some(m) = &mut self.overlays.menu {
            m.selected = Some(0);
        }
    }

    fn targets(&self) -> std::collections::HashMap<SessionKey, Rect> {
        self.m
            .rects
            .iter()
            .map(|(k, r)| (k.clone(), r.target()))
            .collect()
    }

    fn focus_dir(&mut self, d: Dir) {
        let Some(from) = self.m.focus.clone() else {
            if let Some(k) = self.m.layout_order().into_iter().next() {
                self.focus(&k);
            }
            return;
        };
        let Some(to) = neighbor(&self.targets(), &from, d) else {
            return;
        };
        self.focus(&to);
        if self.zoomed.is_some() {
            self.zoom_to(&to);
            return;
        }
        // Fly only if the new tile isn't fully visible.
        let r = self.m.target(&to).unwrap_or_default();
        let cam = self.cam_target();
        let s = cam.rect_to_screen(r, self.viewport);
        let visible = s.x >= 0.0
            && s.y >= 0.0
            && s.right() <= self.viewport.x
            && s.bottom() <= self.viewport.y;
        if !visible {
            self.fly_to(tc_types::Camera {
                center: r.center(),
                zoom: cam.zoom,
            });
        }
    }

    /// The sessions that need you, in layout order: Asking first, then Exited, cycling past
    /// the current focus. W (hidden ones too: they come back).
    pub(super) fn next_attention(&mut self) {
        let mut order = self.m.layout_order();
        let mut hidden: Vec<SessionKey> = self.m.hidden.iter().cloned().collect();
        hidden.sort_by(|a, b| (a.host, &a.id).cmp(&(b.host, &b.id)));
        order.extend(hidden);
        let status = |k: &SessionKey| self.m.session(k).map_or(AgentStatus::None, |s| s.status);
        let list: Vec<SessionKey> = [AgentStatus::Asking, AgentStatus::Exited]
            .iter()
            .flat_map(|st| order.iter().filter(move |k| status(k) == *st))
            .cloned()
            .collect();
        if list.is_empty() {
            return;
        }
        let next = match self
            .m
            .focus
            .as_ref()
            .and_then(|f| list.iter().position(|k| k == f))
        {
            Some(i) => list[(i + 1) % list.len()].clone(),
            None => list[0].clone(),
        };
        self.unhide(&next);
        self.reveal_urgent_pane(&next);
    }

    /// Shows the asking pane inside session `k` (select-window + select-pane), then focuses
    /// the tile and flies to it. No keys are sent.
    pub(super) fn reveal_urgent_pane(&mut self, k: &SessionKey) {
        let mut cmds = vec![];
        if let Some(s) = self.m.session(k) {
            let active = s
                .windows
                .iter()
                .find(|w| w.active)
                .map_or("", |w| w.id.as_str());
            if !s.urgent_window.is_empty() && s.urgent_window != active {
                cmds.push(TmuxCmd::SelectWindow(k.clone(), s.urgent_window.clone()));
            }
            if !s.urgent_pane.is_empty() && s.urgent_pane != s.active_pane {
                cmds.push(TmuxCmd::SelectPane(k.clone(), s.urgent_pane.clone()));
            }
        }
        for c in cmds {
            self.send(c);
        }
        self.focus(k);
        self.zoom_to(k);
    }

    /// Fit the current host frame; if already there (within 1 %), fit everything (§5.6).
    fn fit_key(&mut self) {
        let host = match &self.m.focus {
            Some(k) if self.m.has_frame(k.host) => Some(k.host),
            _ => {
                let c = self.cam_target().center;
                self.m
                    .frame_rects
                    .iter()
                    .min_by(|a, b| {
                        a.1.target()
                            .distance_to(c)
                            .total_cmp(&b.1.target().distance_to(c))
                    })
                    .map(|(h, _)| *h)
            }
        };
        let Some(all) = self.m.bounds_all() else {
            return;
        };
        let fit_all = self.fit_cam(all, 48.0);
        let to = match host.and_then(|h| self.m.frame_target(h)) {
            Some(fr) => {
                let fh = self.fit_cam(fr, 48.0);
                let cur = self.cam_target();
                let close = (cur.zoom - fh.zoom).abs() <= 0.01 * fh.zoom
                    && (cur.center - fh.center).len() * fh.zoom <= 0.01 * self.viewport.x;
                if close { fit_all } else { fh }
            }
            None => fit_all,
        };
        self.zoomed = None;
        self.fly_to(to);
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::super::{PointerInput, model::LOGIN};
    use super::*;
    use tc_types::AgentStatus as S;
    use tc_types::{Button, Vec2};
    use tc_ui::input::RenameEdit;
    use tc_ui::input::{Hit, MenuItem, TileButton};

    fn press_base(
        c: &mut AppCore,
        key: Key,
        base: Option<char>,
        text: Option<&str>,
        mods: Mods,
    ) -> Vec<Effect> {
        c.on_key(KeyInput {
            key,
            base,
            numpad: false,
            text: text.map(String::from),
            mods,
            pressed: true,
        })
    }

    fn press(c: &mut AppCore, key: Key, text: Option<&str>, mods: Mods) -> Vec<Effect> {
        press_base(c, key, None, text, mods)
    }

    fn app(c: &mut AppCore, key: Key) {
        press(c, key, None, app_mods());
    }

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    /// mod+Shift+F, as winit reports it (shifted letter, unshifted base).
    fn mod_shift_f(c: &mut AppCore) {
        let mods = Mods {
            shift: true,
            ..app_mods()
        };
        press_base(c, ch("F"), Some('f'), None, mods);
    }

    fn not_connected(c: &AppCore) -> bool {
        c.toasts_for_test()
            .iter()
            .any(|t| t.title.contains("not connected"))
    }

    #[test]
    fn mod_plus_minus_zero_change_text_size() {
        let mut c = core();
        c.cfg.fit_to_tile = true;
        c.inject(plain(0, 1));
        let k = key(0, 0);
        c.focus(&k);
        c.m.anim.entry(k.clone()).or_default().grid = Some((80, 30));
        let m = app_mods();
        let cols = |c: &AppCore| c.grid_of(&k).0;
        // A tile: same space, fewer columns = bigger text.
        press(&mut c, ch("="), Some("="), m);
        assert_eq!(cols(&c), 73);
        press(&mut c, ch("-"), Some("-"), m);
        assert_eq!(cols(&c), 80);
        press(&mut c, ch("+"), Some("+"), m);
        press(&mut c, ch("0"), Some("0"), m);
        assert_eq!(
            cols(&c),
            c.default_cols(),
            "reset to a window-wide terminal"
        );
        // Full screen: the font size; mod+0 is `[font] size` again.
        c.enter_fullscreen(&k);
        let g = c.fullscreen_grid();
        press(&mut c, ch("="), Some("="), m);
        assert!(cols(&c) < g.0, "{} !< {}", cols(&c), g.0);
        press(&mut c, ch("-"), Some("-"), m);
        press(&mut c, ch("-"), Some("-"), m);
        assert!(cols(&c) > g.0);
        press(&mut c, ch("0"), Some("0"), m);
        assert_eq!(c.grid_of(&k), g);
    }

    #[test]
    fn plain_ctrl_plus_minus_zero_change_text_size() {
        let mut c = core();
        c.cfg.fit_to_tile = true;
        c.inject(plain(0, 1));
        let k = key(0, 0);
        c.focus(&k);
        c.m.anim.entry(k.clone()).or_default().grid = Some((80, 30));
        let ctrl = Mods {
            ctrl: true,
            ..Default::default()
        };
        let ctrl_shift = Mods {
            shift: true,
            ..ctrl
        };
        let cols = |c: &AppCore| c.grid_of(&k).0;
        press(&mut c, ch("="), Some("="), ctrl);
        assert_eq!(cols(&c), 73);
        press(&mut c, ch("-"), Some("-"), ctrl);
        assert_eq!(cols(&c), 80);
        // Ctrl + "+" on a layout where "+" is Shift+"=".
        press_base(&mut c, ch("+"), Some('='), Some("+"), ctrl_shift);
        assert_eq!(cols(&c), 73);
        press(&mut c, ch("0"), Some("0"), ctrl);
        assert_eq!(cols(&c), c.default_cols());
        assert!(!not_connected(&c), "the keys stayed in the app");
    }

    #[test]
    fn mod_shift_equals_and_minus_zoom_the_canvas() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        c.camera.zoom = 1.0; // well inside the zoom limits
        let z = c.camera.zoom;
        let shift = Mods {
            shift: true,
            ..app_mods()
        };
        press_base(&mut c, ch("+"), Some('='), Some("+"), shift);
        assert!((c.camera.zoom / z - 1.25).abs() < 0.01, "{}", c.camera.zoom);
        press_base(&mut c, ch("_"), Some('-'), Some("_"), shift);
        assert!((c.camera.zoom / z - 1.0).abs() < 0.01, "{}", c.camera.zoom);
    }

    #[test]
    fn app_shortcuts_use_base_key() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        // Cyrillic layout: the "n" key types "т".
        press_base(&mut c, ch("т"), Some('n'), Some("т"), app_mods());
        assert_eq!(
            c.overlays.picker.as_ref().map(|p| p.hosts.clone()),
            Some(vec![(0, "localhost".to_string())])
        );
    }

    #[test]
    fn f11_reaches_the_terminal() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        c.focus(&key(0, 0));
        press(&mut c, Key::Named(NamedKey::F11), None, Mods::default());
        assert!(c.fullscreen.is_none());
        assert!(not_connected(&c), "the key went to the (missing) terminal");
    }

    #[test]
    fn mod_shift_f_toggles_fullscreen() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let k = key(0, 1);
        c.focus(&k);
        mod_shift_f(&mut c);
        assert_eq!(c.fullscreen.as_ref().map(|f| f.0.clone()), Some(k.clone()));
        mod_shift_f(&mut c);
        assert!(c.fullscreen.is_none(), "the modifier works in full screen");
        // mod+F without Shift is still "fit", not full screen.
        app(&mut c, ch("f"));
        assert!(c.fullscreen.is_none());
    }

    #[test]
    fn menu_is_modal_and_keyboard_driven() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        c.focus(&key(0, 0));
        app(&mut c, ch("m"));
        let m = c.overlays.menu.as_ref().expect("mod+M opens the menu");
        assert_eq!(m.selected, Some(0));
        assert_eq!(m.items[..2], [MenuItem::Copy, MenuItem::Paste]);
        // Any other key is swallowed: nothing reaches the terminal.
        press(&mut c, ch("x"), Some("x"), Mods::default());
        assert!(c.overlays.menu.is_some());
        assert!(!not_connected(&c), "x leaked to the terminal");
        press(
            &mut c,
            Key::Named(NamedKey::ArrowDown),
            None,
            Mods::default(),
        );
        let fx = press(&mut c, Key::Named(NamedKey::Enter), None, Mods::default());
        assert_eq!(fx, vec![Effect::RequestPaste], "the second item ran");
        assert!(c.overlays.menu.is_none());
        // Esc closes.
        app(&mut c, ch("m"));
        press(&mut c, Key::Named(NamedKey::Escape), None, Mods::default());
        assert!(c.overlays.menu.is_none());
    }

    #[test]
    fn w_selects_the_urgent_window_and_pane() {
        let mut c = core();
        let mut s = session(0, 1, "A", S::Asking);
        s.urgent_pane = "%2".into();
        s.urgent_window = "@2".into();
        c.inject(host(0, vec![s]));
        settle(&mut c);
        app(&mut c, ch("w"));
        let k = key(0, 1);
        assert_eq!(c.m.focus, Some(k.clone()));
        assert!(
            c.sent.ends_with(&[
                TmuxCmd::SelectWindow(k.clone(), "@2".into()),
                TmuxCmd::SelectPane(k, "%2".into()),
            ]),
            "{:?}",
            c.sent
        );
    }

    #[test]
    fn w_reaches_a_hidden_asking_session() {
        let mut c = core();
        c.inject(host(0, vec![session(0, 1, "A", S::Asking)]));
        settle(&mut c);
        let k = key(0, 1);
        c.hide(&k);
        app(&mut c, ch("w"));
        assert!(!c.m.hidden.contains(&k));
        assert_eq!(c.m.focus, Some(k));
    }

    #[test]
    fn w_selects_nothing_when_the_urgent_pane_is_active() {
        let mut c = core();
        let mut s = session(0, 1, "A", S::Asking);
        s.urgent_pane = "%1".into();
        s.urgent_window = "@1".into();
        c.inject(host(0, vec![s]));
        settle(&mut c);
        app(&mut c, ch("w"));
        assert!(
            !c.sent
                .iter()
                .any(|t| matches!(t, TmuxCmd::SelectWindow(..) | TmuxCmd::SelectPane(..))),
            "{:?}",
            c.sent
        );
    }

    #[test]
    fn keys_to_a_dead_tile_make_a_toast() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        c.focus(&key(0, 0));
        // A lone modifier encodes to nothing: no toast.
        press(&mut c, Key::Named(NamedKey::Shift), None, Mods::default());
        assert!(!not_connected(&c));
        press(&mut c, ch("a"), Some("a"), Mods::default());
        let titles: Vec<_> = c
            .toasts_for_test()
            .iter()
            .map(|t| t.title.as_str())
            .collect();
        assert!(
            titles.contains(&"s0 is not connected — keys are not sent"),
            "{titles:?}"
        );
    }

    #[test]
    fn next_attention_cycles_asking_first() {
        let mut c = core();
        c.inject(plain(0, 4));
        c.inject(host(
            0,
            vec![
                session(0, 0, "A", S::Exited),
                session(0, 1, "B", S::Asking),
                session(0, 2, "C", S::Asking),
                session(0, 3, "D", S::Working),
            ],
        ));
        let mut got = vec![];
        for _ in 0..4 {
            app(&mut c, ch("w"));
            got.push(c.m.focus.clone().unwrap());
        }
        assert_eq!(got, vec![key(0, 1), key(0, 2), key(0, 0), key(0, 1)]);
    }

    #[test]
    fn fit_key_host_then_all() {
        let mut c = core();
        c.inject(plain(0, 2));
        c.inject(plain(1, 3));
        settle(&mut c);
        c.m.focus = Some(key(1, 0));
        app(&mut c, ch("f"));
        c.tick(1.0);
        let fr = c.m.frame_target(1).unwrap();
        assert!(near_cam(c.camera, c.fit_cam(fr, 48.0)), "{:?}", c.camera);
        app(&mut c, ch("f"));
        c.tick(1.0);
        let all = c.m.frame_target(0).unwrap().union(&fr);
        assert!(near_cam(c.camera, c.fit_cam(all, 48.0)), "{:?}", c.camera);
    }

    #[test]
    fn zoom_toggle_roundtrip() {
        let mut c = core();
        c.inject(plain(0, 4));
        settle(&mut c);
        let orig = c.camera;
        c.m.focus = Some(key(0, 2));
        app(&mut c, Key::Named(NamedKey::Enter));
        c.tick(1.0);
        let want = c.tile_cam(c.m.target(&key(0, 2)).unwrap());
        assert!(near_cam(c.camera, want), "{:?} vs {want:?}", c.camera);
        app(&mut c, Key::Named(NamedKey::Enter));
        c.tick(1.0);
        assert!(near_cam(c.camera, orig), "{:?} vs {orig:?}", c.camera);
    }

    #[test]
    fn zoom_to_tile_fills_the_window_whatever_its_text_size() {
        let mut c = core();
        c.inject(plain(0, 4));
        settle(&mut c);
        let k = key(0, 2);
        let r = c.m.target(&k).unwrap();
        let fill = c.fit_cam(r, 24.0);
        for grid in [(80, 24), (300, 100), (30, 10)] {
            c.m.anim.entry(k.clone()).or_default().grid = Some(grid);
            assert!(near_cam(c.tile_cam(r), fill), "grid {grid:?}");
        }
    }

    #[test]
    fn menu_rename_and_hide_leave_full_screen() {
        // Full screen draws neither the menu nor the rename field: never open them invisibly.
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let k = key(0, 0);
        for step in ["m", "r", "hide"] {
            c.overlays.menu = None;
            c.overlays.rename = None;
            c.focus(&k);
            mod_shift_f(&mut c);
            assert!(c.fullscreen.is_some(), "{step}");
            match step {
                "hide" => c.hide(&k),
                l => {
                    app(&mut c, ch(l));
                }
            }
            assert!(c.fullscreen.is_none(), "{step} leaves full screen");
            c.unhide(&k);
        }
    }

    #[test]
    fn moving_focus_leaves_full_screen() {
        // The modifier works in full screen; keys must never go to a tile you can't see.
        let mut c = core();
        c.inject(plain(0, 4));
        settle(&mut c);
        c.focus(&key(0, 0));
        mod_shift_f(&mut c);
        assert!(c.fullscreen.is_some());
        app(&mut c, Key::Named(NamedKey::ArrowRight));
        assert_eq!(c.m.focus, Some(key(0, 1)));
        assert!(c.fullscreen.is_none());
    }

    #[test]
    fn arrow_moves_focus_to_neighbor() {
        let mut c = core();
        c.inject(plain(0, 4));
        settle(&mut c);
        c.m.focus = Some(key(0, 0));
        app(&mut c, Key::Named(NamedKey::ArrowRight));
        assert_eq!(c.m.focus, Some(key(0, 1)));
        app(&mut c, Key::Named(NamedKey::ArrowDown));
        assert_eq!(c.m.focus, Some(key(0, 3)));
    }

    #[test]
    fn rename_validation() {
        let mut c = core();
        c.inject(plain(0, 1));
        let mut fx = vec![];
        c.apply(tc_ui::interact::Intent::StartRename(key(0, 0)), &mut fx);
        press(&mut c, ch(":"), Some(":"), Mods::default());
        press(&mut c, Key::Named(NamedKey::Enter), None, Mods::default());
        assert_eq!(
            c.overlays.rename,
            Some(RenameEdit {
                key: key(0, 0),
                text: "s0:".into(),
                cursor: 3,
                error: Some("Names can't be empty or contain : or .".into()),
            })
        );
        assert!(c.sent.is_empty());
        press(&mut c, Key::Named(NamedKey::Escape), None, Mods::default());
        assert_eq!(c.overlays.rename, None);
    }

    #[test]
    fn kill_key_asks_about_the_selection_or_the_focused_tile() {
        let mut c = core();
        c.inject(plain(0, 3));
        settle(&mut c);
        let keys = |c: &AppCore| match &c.overlays.dialog {
            Some(tc_ui::input::Dialog::Kill { keys, .. }) => keys.clone(),
            d => panic!("{d:?}"),
        };
        c.focus(&key(0, 2));
        app(&mut c, ch("k"));
        assert_eq!(keys(&c), vec![key(0, 2)], "no selection: the focused tile");
        c.overlays.dialog = None;
        c.m.selection = [key(0, 0), key(0, 1)].into_iter().collect();
        app(&mut c, ch("k"));
        assert_eq!(keys(&c), vec![key(0, 0), key(0, 1)], "the selection wins");
        assert!(c.sent.is_empty(), "only after confirming");
    }

    #[test]
    fn help_key_toggles_the_shortcuts_and_esc_closes_them() {
        let mut c = core();
        app(&mut c, ch("/"));
        assert!(c.overlays.help);
        // Modal: other app keys do nothing while it is open.
        let dock = c.dock.deadline();
        app(&mut c, ch("b"));
        assert_eq!(c.dock.deadline(), dock, "the docks didn't toggle");
        press(&mut c, Key::Named(NamedKey::Escape), None, Mods::default());
        assert!(!c.overlays.help);
        app(&mut c, ch("?"));
        assert!(c.overlays.help, "the shifted key works too");
        app(&mut c, ch("/"));
        assert!(!c.overlays.help, "toggles");
    }

    #[test]
    fn select_all_key_selects_then_clears() {
        let mut c = core();
        c.inject(plain(0, 3));
        settle(&mut c);
        app(&mut c, ch("a"));
        assert_eq!(c.m.selection.len(), 3);
        app(&mut c, ch("a"));
        assert!(c.m.selection.is_empty());
    }

    #[test]
    fn rename_key_renames_the_focused_session() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        c.focus(&key(0, 1));
        app(&mut c, ch("r"));
        assert_eq!(
            c.overlays.rename.as_ref().map(|r| r.key.clone()),
            Some(key(0, 1))
        );
    }

    #[test]
    fn full_screen_button_fills_the_window_and_mod_shift_f_restores() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        let k = key(0, 1);
        let before = c.grid_of(&k);
        let cam = c.camera;
        // The hover button next to × is full screen.
        let r = c.camera.rect_to_screen(c.m.tiles_now[&k], c.viewport);
        c.on_pointer(PointerInput::Move {
            pos: r.center(),
            mods: Mods::default(),
        });
        let b = find_hit(&c, &k, |h| {
            *h == Hit::Button(k.clone(), TileButton::FullScreen)
        });
        click(&mut c, b, Mods::default());
        assert_eq!(c.fullscreen.as_ref().map(|f| f.0.clone()), Some(k.clone()));
        assert_eq!(c.m.focus.as_ref(), Some(&k));
        // A plain terminal's grid for the window: 18 px lines, cells of the measured aspect.
        let want = c.fullscreen_grid();
        assert_eq!(want.1, (c.viewport.y / 18.0).floor() as u16);
        assert_eq!(c.grid_of(&k), want);
        // Clicks and drags go to the terminal, never the canvas.
        let p = Vec2::new(400.0, 300.0);
        c.on_pointer(PointerInput::Move {
            pos: p,
            mods: Mods::default(),
        });
        c.on_pointer(PointerInput::Down {
            pos: p,
            button: Button::Left,
            mods: Mods::default(),
        });
        assert_eq!(
            c.fs_btn,
            Some(Button::Left),
            "the press went to the full-screen terminal"
        );
        c.on_pointer(PointerInput::Move {
            pos: p + Vec2::new(200.0, 200.0),
            mods: Mods::default(),
        });
        c.on_pointer(PointerInput::Up {
            pos: p + Vec2::new(200.0, 200.0),
            button: Button::Left,
            mods: Mods::default(),
        });
        assert_eq!(c.fs_btn, None, "the release ended the terminal press");
        assert!(c.m.selection.is_empty(), "no marquee");
        assert_eq!(c.camera, cam, "no pan");
        // mod+Shift+F leaves full screen and gives the tile its grid back.
        mod_shift_f(&mut c);
        assert!(c.fullscreen.is_none());
        assert_eq!(c.grid_of(&k), before);
        // mod+Shift+F again: the focused tile goes full screen.
        mod_shift_f(&mut c);
        assert_eq!(c.fullscreen.as_ref().map(|f| f.0.clone()), Some(k.clone()));
        // The exit button, shown near the top-right corner, leaves too.
        let corner = Vec2::new(c.viewport.x - 20.0, 20.0);
        c.on_pointer(PointerInput::Move {
            pos: corner,
            mods: Mods::default(),
        });
        let exit = c.with_ui(tc_ui::fullscreen::exit_rect);
        click(&mut c, exit.center(), Mods::default());
        assert!(c.fullscreen.is_none());
    }

    fn type_str(c: &mut AppCore, s: &str) {
        for ch_ in s.chars() {
            let t = ch_.to_string();
            press(c, ch(&t), Some(&t), Mods::default());
        }
    }

    #[test]
    fn jump_picker_filters_and_jumps() {
        let mut c = core();
        c.inject(host(
            0,
            vec![
                session(0, 0, "api", S::None),
                session(0, 1, "web", S::None),
                session(0, 2, "apix", S::Asking),
            ],
        ));
        settle(&mut c);
        app(&mut c, ch("p"));
        let j = c.overlays.jump.as_ref().expect("mod+P opens the picker");
        assert_eq!(j.matches.len(), 3);
        type_str(&mut c, "ap");
        let j = c.overlays.jump.as_ref().unwrap();
        assert_eq!(j.query, "ap");
        assert_eq!(j.matches, vec![key(0, 2), key(0, 0)], "Asking first");
        press(
            &mut c,
            Key::Named(NamedKey::ArrowDown),
            None,
            Mods::default(),
        );
        press(&mut c, Key::Named(NamedKey::ArrowUp), None, Mods::default());
        press(&mut c, Key::Named(NamedKey::Enter), None, Mods::default());
        assert!(c.overlays.jump.is_none());
        assert_eq!(c.m.focus, Some(key(0, 2)));
        // Backspace edits; Esc closes without jumping.
        app(&mut c, ch("p"));
        type_str(&mut c, "wx");
        press(
            &mut c,
            Key::Named(NamedKey::Backspace),
            None,
            Mods::default(),
        );
        assert_eq!(c.overlays.jump.as_ref().unwrap().matches, vec![key(0, 1)]);
        press(&mut c, Key::Named(NamedKey::Escape), None, Mods::default());
        assert!(c.overlays.jump.is_none());
        assert_eq!(c.m.focus, Some(key(0, 2)));
    }

    #[test]
    fn jump_picker_is_modal() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        c.focus(&key(0, 0));
        app(&mut c, ch("p"));
        press(&mut c, ch("x"), Some("x"), Mods::default());
        assert!(!not_connected(&c), "x leaked to the terminal");
        assert_eq!(c.overlays.jump.as_ref().unwrap().query, "x");
        // App shortcuts are swallowed too.
        app(&mut c, ch("b"));
        assert_eq!(c.dock.deadline(), None, "the docks stay shut");
    }

    #[test]
    fn mod_shift_f_on_login_tile_does_nothing() {
        let mut c = core();
        c.inject(plain(0, 1));
        let login = SessionKey {
            host: 0,
            id: LOGIN.into(),
        };
        let r = c.m.rects[&key(0, 0)];
        c.m.rects.insert(login.clone(), r);
        c.focus(&login);
        mod_shift_f(&mut c);
        assert!(c.fullscreen.is_none());
    }
}
