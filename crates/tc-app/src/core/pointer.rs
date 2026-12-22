//! Pointer gestures: clicks, drags, hit testing, cursor shape and terminal mouse.

use std::time::Instant;

use tc_layout::{content_rect, letterbox};
use tc_term::mouse::{MouseKind, sgr_button, wants_drag, wants_mouse};
use tc_term::text::{SelKind, select_start, select_update, selection_text};
use tc_term::urls::url_at;
use tc_types::{Button, Mods, Rect, SessionKey, Vec2};
use tc_ui::input::Hit;
use tc_ui::interact::{Intent, InteractCtx, PointerEv, PtrKind};

use super::{AppCore, CursorKind, Effect, PointerInput};
const MULTI_CLICK_SECS: f32 = 0.4;
const MULTI_CLICK_PX: f32 = 4.0;

impl AppCore {
    // ---- pointer ----

    /// Counts a press as a single, double or triple click.
    fn count_clicks(&mut self, pos: Vec2, button: Button) -> u8 {
        let now = Instant::now();
        let clicks = match self.last_down {
            Some((t, at, b, n))
                if b == button
                    && (now - t).as_secs_f32() <= MULTI_CLICK_SECS
                    && (pos - at).len() <= MULTI_CLICK_PX =>
            {
                n % 3 + 1
            }
            _ => 1,
        };
        self.last_down = Some((now, pos, button, clicks));
        clicks
    }

    /// Full screen: the pointer works the terminal (screen points), or the exit button.
    /// None = an overlay (toast, dialog, shortcuts) takes the event through the usual path.
    fn fullscreen_pointer(&mut self, p: PointerInput) -> Option<Vec<Effect>> {
        let k = self.fullscreen.as_ref()?.0.clone();
        let mut fx = Vec::new();
        let world = |c: &AppCore, pos: Vec2| c.view().to_world(pos, c.viewport);
        match p {
            PointerInput::Move { pos, mods } => {
                self.fs_exit = tc_ui::fullscreen::reveal_zone(self.viewport).contains(pos);
                self.hover = self.hit_at(pos);
                if let Some(button) = self.fs_btn {
                    let w = world(self, pos);
                    self.terminal_pointer(&k, PtrKind::Drag, w, button, mods, 1, &mut fx);
                }
            }
            PointerInput::Down { pos, button, mods } => {
                let hit = self.hit_at(pos);
                if !matches!(hit, Hit::FullscreenTerm(..) | Hit::ExitFullscreen) {
                    return None;
                }
                if hit == Hit::ExitFullscreen {
                    if button == Button::Left {
                        self.exit_fullscreen();
                    }
                    return Some(fx);
                }
                let clicks = self.count_clicks(pos, button);
                self.fs_btn = Some(button);
                let w = world(self, pos);
                self.terminal_pointer(&k, PtrKind::Press, w, button, mods, clicks, &mut fx);
            }
            PointerInput::Up { pos, button, mods } => {
                if self.fs_btn != Some(button) {
                    return None;
                }
                self.fs_btn = None;
                let w = world(self, pos);
                self.terminal_pointer(&k, PtrKind::Release, w, button, mods, 1, &mut fx);
            }
            PointerInput::Leave => {
                self.fs_exit = false;
                self.hover = Hit::None;
            }
        }
        Some(fx)
    }

    /// Ends any pointer gesture at the last pointer position and returns what it released.
    pub(super) fn abort_pointer(&mut self) -> Vec<Intent> {
        self.btn_held = false;
        let pos = self.last_pos;
        let gi = self.m.grid_index();
        let cx = InteractCtx {
            camera: self.view(),
            viewport: self.viewport,
            tiles: &self.m.tiles_now,
            frames: &self.m.frames_now,
            slots: &self.m.slots,
            grid_index: &gi,
            selection: &self.m.selection,
            app_mods: self.cfg.modifier,
        };
        self.interact.abort(pos, &cx)
    }

    pub(super) fn pointer(&mut self, p: PointerInput) -> Vec<Effect> {
        match p {
            PointerInput::Down { pos, .. }
            | PointerInput::Move { pos, .. }
            | PointerInput::Up { pos, .. } => self.last_pos = pos,
            PointerInput::Leave => {}
        }
        match p {
            PointerInput::Down { .. } => self.btn_held = true,
            PointerInput::Up { .. } => self.btn_held = false,
            _ => {}
        }
        if let Some(fx) = self.fullscreen_pointer(p) {
            return fx;
        }
        let mut fx = Vec::new();
        let ev = match p {
            PointerInput::Down { pos, button, mods } => {
                // Two passes: hover first, so hover-only buttons can be hit.
                self.hover = self.hit_at(pos);
                let hit = self.hit_at(pos);
                if self.overlays.menu.is_some() && !matches!(hit, Hit::MenuItem(_) | Hit::MenuBlank)
                {
                    self.overlays.menu = None;
                    return fx;
                }
                self.overlays.rename = None;
                let clicks = self.count_clicks(pos, button);
                PointerEv::Down {
                    pos,
                    button,
                    mods,
                    hit,
                    clicks,
                }
            }
            PointerInput::Move { pos, mods } => {
                self.hover = self.hit_at(pos);
                if let Some(m) = &mut self.overlays.menu {
                    m.hover = match self.hover {
                        Hit::MenuItem(n) => Some(n),
                        _ => None,
                    };
                }
                let trail_ok = self.hover == Hit::Canvas && !self.cfg.reduce_motion;
                self.backdrop.moved(pos, trail_ok, &mut self.overlays.trail);
                PointerEv::Move { pos, mods }
            }
            PointerInput::Up { pos, button, mods } => PointerEv::Up { pos, button, mods },
            PointerInput::Leave => {
                self.backdrop.left();
                self.hover = Hit::None;
                return fx;
            }
        };
        let intents = {
            let gi = self.m.grid_index();
            let cx = InteractCtx {
                camera: self.view(),
                viewport: self.viewport,
                tiles: &self.m.tiles_now,
                frames: &self.m.frames_now,
                slots: &self.m.slots,
                grid_index: &gi,
                selection: &self.m.selection,
                app_mods: self.cfg.modifier,
            };
            self.interact.handle(ev, &cx)
        };
        for i in intents {
            self.apply(i, &mut fx);
        }
        let cursor = self.cursor_kind();
        if cursor != self.cursor {
            self.cursor = cursor;
            fx.push(Effect::Cursor(cursor));
        }
        fx
    }

    fn cursor_kind(&self) -> CursorKind {
        if self
            .interact
            .visual()
            .is_some_and(|v| v.slots_for.is_some())
        {
            return CursorKind::Grabbing;
        }
        match &self.hover {
            Hit::Terminal(..) => CursorKind::Text,
            Hit::Title(_) | Hit::Name(_) => CursorKind::Grab,
            Hit::Resize(_) => CursorKind::Resize,
            Hit::Button(..)
            | Hit::Check(_)
            | Hit::Tab(..)
            | Hit::Card(_)
            | Hit::Subs(_)
            | Hit::CardAct(..)
            | Hit::FrameAction(_)
            | Hit::DockHost(_)
            | Hit::DockSession(_)
            | Hit::DockToggle
            | Hit::HelpButton
            | Hit::HelpClose
            | Hit::Toast(_)
            | Hit::ToastClose(_)
            | Hit::MenuItem(_)
            | Hit::DialogConfirm
            | Hit::DialogCancel
            | Hit::PickerItem(_)
            | Hit::JumpItem(_) => CursorKind::Pointer,
            _ => CursorKind::Default,
        }
    }

    /// Viewport cell under a world point, clamped into the terminal.
    pub(super) fn cell(&self, k: &SessionKey, world: Vec2) -> Option<(u16, u16)> {
        let (cols, rows) = self.rt.map.get(k)?.tile.as_ref()?.size();
        if cols == 0 || rows == 0 {
            return None;
        }
        if self.fullscreen.as_ref().is_some_and(|f| &f.0 == k) {
            // Full screen draws the terminal in screen space.
            let lb = self.with_ui(tc_ui::fullscreen::rect)?;
            let s = self.view().to_screen(world, self.viewport);
            return Some(clamp_cell(lb, cols, rows, s));
        }
        let (sc, sr) = self.grid_of(k);
        let lb = letterbox(
            content_rect(*self.m.tiles_now.get(k)?),
            sc,
            sr,
            self.cell_aspect,
        );
        Some(clamp_cell(lb, cols, rows, world))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn terminal_pointer(
        &mut self,
        k: &SessionKey,
        kind: PtrKind,
        world: Vec2,
        button: Button,
        mods: Mods,
        clicks: u8,
        fx: &mut Vec<Effect>,
    ) {
        let Some((col, row)) = self.cell(k, world) else {
            return;
        };
        let Some(t) = self.rt.map.get(k).and_then(|rt| rt.tile.as_ref()) else {
            return;
        };
        let mut term = t.term.lock();
        if kind == PtrKind::Press
            && mods.ctrl
            && let Some(url) = url_at(&term, col, row)
        {
            fx.push(Effect::OpenUrl(url));
            self.term_fwd = Some(false); // the app never saw this press: keep its release local
            return;
        }
        let mode = *term.mode();
        // Shift bypasses the app's mouse mode for a local selection (and middle paste). The
        // press decides for the whole gesture: Shift changing mid-gesture can't split it.
        let now = wants_mouse(mode) && !mods.shift;
        let fwd = match kind {
            PtrKind::Press => now,
            _ => self.term_fwd.unwrap_or(now),
        };
        self.term_fwd = (kind != PtrKind::Release).then_some(fwd);
        if fwd {
            let mk = match kind {
                PtrKind::Press => MouseKind::Press,
                PtrKind::Drag if wants_drag(mode) => MouseKind::Drag,
                // Click-only apps (1000) get no motion reports.
                PtrKind::Drag => return,
                PtrKind::Release => MouseKind::Release,
            };
            drop(term);
            t.write(sgr_button(mk, button, col, row, mods));
            return;
        }
        if button == Button::Middle {
            if kind == PtrKind::Release {
                // shortcut: middle-click pastes the clipboard, not the primary selection; add
                // Effect::RequestPrimary when missed.
                fx.push(Effect::RequestPaste);
            }
            return;
        }
        // Plain drag-select copies (§2).
        match kind {
            PtrKind::Press => {
                let sk = match clicks {
                    2 => SelKind::Word,
                    3 => SelKind::Line,
                    _ => SelKind::Simple,
                };
                select_start(&mut term, col, row, sk);
                if sk != SelKind::Simple {
                    select_update(&mut term, col, row);
                }
            }
            PtrKind::Drag => select_update(&mut term, col, row),
            PtrKind::Release => {
                if let Some(s) = selection_text(&term) {
                    fx.push(Effect::Copy(s));
                }
            }
        }
    }
}

/// Cell under `world` in terminal rect `lb`; points outside snap to the nearest edge cell.
fn clamp_cell(lb: Rect, cols: u16, rows: u16, world: Vec2) -> (u16, u16) {
    // `as u16` saturates: left/above gives 0; `min` handles right/below and float error.
    let col = ((world.x - lb.x) / lb.w * cols as f32) as u16;
    let row = ((world.y - lb.y) / lb.h * rows as f32) as u16;
    (
        col.min(cols.saturating_sub(1)),
        row.min(rows.saturating_sub(1)),
    )
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tc_term::text::{feed, screen_lines};
    use tc_types::{Camera, Rect, Spawn};
    use tc_ui::input::{Hit, TileButton};

    #[test]
    fn breakout_and_snapback_keep_layout_valid() {
        let mut c = core();
        c.inject(plain(0, 4));
        settle(&mut c);
        let k = key(0, 0);
        let start = find_hit(&c, &k, |h| *h == Hit::Title(k.clone()));
        let m = Mods::default();
        c.on_pointer(PointerInput::Down {
            pos: start,
            button: Button::Left,
            mods: m,
        });
        // Far out of the frame: breaks out.
        let mut p = start;
        for _ in 0..30 {
            p = p + Vec2::new(-20.0, -20.0);
            c.on_pointer(PointerInput::Move { pos: p, mods: m });
        }
        assert!(c.m.free.contains_key(&k), "broke out");
        // Back to where it started: magnet, then drop.
        for _ in 0..30 {
            p = p + Vec2::new(20.0, 20.0);
            c.on_pointer(PointerInput::Move { pos: p, mods: m });
        }
        c.on_pointer(PointerInput::Up {
            pos: p,
            button: Button::Left,
            mods: m,
        });
        assert!(!c.m.free.contains_key(&k), "snapped back");
        for _ in 0..100 {
            c.tick(0.05);
        }
        let v: Vec<Rect> = c.tiles_for_test().values().copied().collect();
        assert_eq!(v.len(), 4);
        for (i, a) in v.iter().enumerate() {
            for b in &v[i + 1..] {
                assert!(!a.intersects(b), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn scale_all_then_reset_one() {
        let mut c = core();
        c.inject(plain(0, 4));
        settle(&mut c);
        let (k0, k1) = (key(0, 0), key(0, 1));
        let none = Mods::default();
        // Give k0 its own scale with its corner handle.
        let corner = find_hit(&c, &k0, |h| *h == Hit::Resize(k0.clone()));
        c.on_pointer(PointerInput::Move {
            pos: corner,
            mods: none,
        });
        c.on_pointer(PointerInput::Down {
            pos: corner,
            button: Button::Left,
            mods: none,
        });
        c.on_pointer(PointerInput::Move {
            pos: corner + Vec2::new(-60.0, -40.0),
            mods: none,
        });
        c.on_pointer(PointerInput::Up {
            pos: corner + Vec2::new(-60.0, -40.0),
            button: Button::Left,
            mods: none,
        });
        assert!(c.m.scales.contains_key(&k0));
        settle(&mut c);
        let w0 = |c: &AppCore, k: &SessionKey| c.m.target(k).unwrap().w;
        let (a0, a1) = (w0(&c, &k0), w0(&c, &k1));
        // Modifier-drag up 300 px: everything e× wider.
        let at = Vec2::new(800.0, 500.0);
        let am = app_mods();
        c.on_pointer(PointerInput::Down {
            pos: at,
            button: Button::Left,
            mods: am,
        });
        c.on_pointer(PointerInput::Move {
            pos: at + Vec2::new(0.0, -300.0),
            mods: am,
        });
        c.on_pointer(PointerInput::Up {
            pos: at + Vec2::new(0.0, -300.0),
            button: Button::Left,
            mods: am,
        });
        let e = std::f32::consts::E;
        assert!((w0(&c, &k0) / a0 - e).abs() < 0.01, "{}", w0(&c, &k0) / a0);
        assert!((w0(&c, &k1) / a1 - e).abs() < 0.01);
        settle(&mut c);
        c.cam_touched = true;
        c.camera = c.fit_cam(c.m.target(&k0).unwrap(), 24.0);
        let p = {
            let r = c.camera.rect_to_screen(c.m.tiles_now[&k0], c.viewport);
            Vec2::new(r.center().x, r.y + 14.0 * c.camera.zoom)
        };
        c.on_pointer(PointerInput::Move { pos: p, mods: none });
        let reset = find_hit(&c, &k0, |h| {
            *h == Hit::Button(k0.clone(), TileButton::Reset)
        });
        click(&mut c, reset, none);
        assert!(!c.m.scales.contains_key(&k0));
        let want = tc_layout::CELL_W * c.m.cell_scale;
        assert!((w0(&c, &k0) - want).abs() < 0.01);
    }

    #[test]
    fn a_dragged_selection_moves_together_and_stays() {
        let mut c = core();
        c.inject(plain(0, 4));
        settle(&mut c);
        let (a, b) = (key(0, 0), key(0, 1));
        c.m.selection = [a.clone(), b.clone()].into_iter().collect();
        let (ra, rb) = (c.m.tiles_now[&a], c.m.tiles_now[&b]);
        let start = find_hit(&c, &a, |h| *h == Hit::Title(a.clone()));
        let m = Mods::default();
        c.on_pointer(PointerInput::Down {
            pos: start,
            button: Button::Left,
            mods: m,
        });
        let mut p = start;
        // 1200 px: below the two tiles left behind (side by side, columns first).
        for _ in 0..40 {
            p = p + Vec2::new(0.0, 30.0);
            c.on_pointer(PointerInput::Move { pos: p, mods: m });
        }
        c.on_pointer(PointerInput::Up {
            pos: p,
            button: Button::Left,
            mods: m,
        });
        for _ in 0..100 {
            c.tick(0.05);
        }
        let dy = 1200.0 / c.camera.zoom;
        let (na, nb) = (c.m.tiles_now[&a], c.m.tiles_now[&b]);
        assert!(
            c.m.free.contains_key(&a) && c.m.free.contains_key(&b),
            "both free"
        );
        assert!(
            (na.y - (ra.y + dy)).abs() < 1.0 && (na.x - ra.x).abs() < 1.0,
            "{ra:?} -> {na:?}"
        );
        assert!(
            (nb.y - (rb.y + dy)).abs() < 1.0 && (nb.x - rb.x).abs() < 1.0,
            "{rb:?} -> {nb:?}"
        );
        // The rest of the grid closed up and nothing overlaps.
        let v: Vec<Rect> = c.tiles_for_test().values().copied().collect();
        for (i, x) in v.iter().enumerate() {
            for y in &v[i + 1..] {
                assert!(!x.intersects(y), "{x:?} overlaps {y:?}");
            }
        }
    }

    #[test]
    fn dragging_to_the_bottom_edge_does_not_open_it() {
        let mods = Mods::default();
        // A tile drag, then a text selection, which `Interact::busy` leaves out.
        for select in [false, true] {
            let mut c = core();
            c.inject(plain(0, 1));
            settle(&mut c);
            let k = key(0, 0);
            if select {
                c.camera = Camera {
                    center: c.m.tiles_now[&k].center(),
                    zoom: 1.0,
                };
                settle(&mut c);
            }
            let start = find_hit(&c, &k, |h| match h {
                Hit::Terminal(..) => select,
                Hit::Title(_) => !select,
                _ => false,
            });
            let button = Button::Left;
            c.on_pointer(PointerInput::Move { pos: start, mods });
            c.on_pointer(PointerInput::Down {
                pos: start,
                button,
                mods,
            });
            let pos = Vec2::new(start.x, c.viewport.y - 2.0);
            c.on_pointer(PointerInput::Move { pos, mods });
            c.tick(0.05);
            assert_eq!(c.overlays.dock_open, 0.0, "select: {select}");
            // Let go there: the edge works again.
            c.on_pointer(PointerInput::Up { pos, button, mods });
            c.tick(0.05);
            assert!(c.overlays.dock_open > 0.0, "select: {select}");
        }
    }

    #[test]
    fn full_screen_ends_when_its_session_goes() {
        let mut c = core();
        c.inject(plain(0, 2));
        settle(&mut c);
        c.enter_fullscreen(&key(0, 1));
        assert!(c.fullscreen.is_some());
        c.inject(plain(0, 1));
        c.tick(0.05);
        assert!(c.fullscreen.is_none(), "back to the canvas");
    }

    #[test]
    fn focus_loss_releases_a_held_terminal_button() {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        let k = key(0, 0);
        c.camera = Camera {
            center: c.m.tiles_now[&k].center(),
            zoom: 1.0,
        };
        let p = find_hit(&c, &k, |h| matches!(h, Hit::Terminal(..)));
        let mods = Mods::default();
        c.on_pointer(PointerInput::Move { pos: p, mods });
        c.on_pointer(PointerInput::Down {
            pos: p,
            button: Button::Left,
            mods,
        });
        c.on_window_focus(false);
        // The focus loss already ended the gesture: nothing is left to release.
        assert!(c.abort_pointer().is_empty());
        // A fresh press is held again, and aborting releases it.
        c.on_pointer(PointerInput::Down {
            pos: p,
            button: Button::Left,
            mods,
        });
        let i = c.abort_pointer();
        assert!(
            matches!(
                i.as_slice(),
                [Intent::Terminal {
                    kind: PtrKind::Release,
                    ..
                }]
            ),
            "{i:?}"
        );
        // A click on the canvas works afterwards.
        let empty = Vec2::new(5.0, 990.0);
        assert_eq!(c.hit_at(empty), Hit::Canvas);
        click(&mut c, empty, mods);
        assert!(c.abort_pointer().is_empty());
    }

    impl AppCore {
        /// Spawns a live terminal for `k` whose child (`sh`, raw tty) records every byte the
        /// tile writes to its PTY into the returned file. Returns once the child is ready
        /// (it prints `ready` on row 0 first). Read the bytes back with `pty_input`.
        pub(crate) fn insert_test_tile(&mut self, k: &SessionKey, cols: u16, rows: u16) -> PathBuf {
            static N: AtomicUsize = AtomicUsize::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let log = std::env::temp_dir().join(format!("tc-pty-{}-{n}", std::process::id()));
            let sp = Spawn {
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    r#"stty raw -echo; printf ready; exec cat > "$0""#.into(),
                    log.display().to_string(),
                ],
                env: vec![],
            };
            self.spawn_tile(k, &sp, cols, rows, 0);
            let t = self.rt.map[k].tile.as_ref().expect("terminal spawned");
            wait_for(|| screen_lines(&t.term.lock())[0] == "ready");
            log
        }
    }

    /// Everything the tile wrote to its PTY so far (a sentinel write marks the end).
    pub(crate) fn pty_input(c: &AppCore, k: &SessionKey, log: &Path) -> Vec<u8> {
        const END: &[u8] = b"<end>";
        c.rt.map[k].tile.as_ref().unwrap().write(END.to_vec());
        let mut got = Vec::new();
        wait_for(|| {
            got = std::fs::read(log).unwrap_or_default();
            got.ends_with(END)
        });
        got.truncate(got.len() - END.len());
        let _ = std::fs::remove_file(log);
        got
    }

    #[test]
    fn pty_output_marks_changed() {
        let mut c = core();
        c.inject(plain(0, 1));
        let k = key(0, 0);
        let sp = Spawn {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                "stty -echo; printf ready; read x; printf more; exec sleep 5".into(),
            ],
            env: vec![],
        };
        c.spawn_tile(&k, &sp, 80, 25, 0);
        let row0 =
            |c: &AppCore| screen_lines(&c.rt.map[&k].tile.as_ref().unwrap().term.lock())[0].clone();
        wait_for(|| row0(&c) == "ready");
        std::thread::sleep(Duration::from_millis(100));
        c.pump();
        c.take_changed();
        c.rt.map[&k].tile.as_ref().unwrap().write(b"\n".to_vec());
        wait_for(|| row0(&c) == "readymore");
        let mut changed = false;
        wait_for(|| {
            c.pump();
            changed |= c.take_changed();
            changed
        });
    }

    fn wait_for(mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn feed_tile(c: &AppCore, k: &SessionKey, bytes: &[u8]) {
        let mut term = c.rt.map[k].tile.as_ref().unwrap().term.lock();
        feed(&mut *term, bytes);
    }

    /// One laid-out 80x25 session with a live, recording terminal.
    fn term_core() -> (AppCore, SessionKey, PathBuf) {
        let mut c = core();
        c.inject(plain(0, 1));
        settle(&mut c);
        let k = key(0, 0);
        let log = c.insert_test_tile(&k, 80, 25);
        (c, k, log)
    }

    fn term_rect(c: &AppCore, k: &SessionKey) -> Rect {
        let (sc, sr) = c.grid_of(k);
        letterbox(content_rect(c.m.tiles_now[k]), sc, sr, c.cell_aspect)
    }

    /// World centre of cell (`col`, `row`).
    fn at(c: &AppCore, k: &SessionKey, col: u16, row: u16) -> Vec2 {
        let (lb, (cols, rows)) = (term_rect(c, k), c.grid_of(k));
        Vec2::new(
            lb.x + (col as f32 + 0.5) * lb.w / cols as f32,
            lb.y + (row as f32 + 0.5) * lb.h / rows as f32,
        )
    }

    const MOUSE_1000: &[u8] = b"\x1b[?1000h\x1b[?1006h";

    #[test]
    fn shift_drag_selects_even_with_mouse_mode() {
        let (mut c, k, log) = term_core();
        feed_tile(&c, &k, MOUSE_1000);
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let mut fx = Vec::new();
        let (a, b) = (at(&c, &k, 0, 0), at(&c, &k, 4, 0));
        c.terminal_pointer(&k, PtrKind::Press, a, Button::Left, shift, 1, &mut fx);
        c.terminal_pointer(&k, PtrKind::Drag, b, Button::Left, shift, 1, &mut fx);
        c.terminal_pointer(&k, PtrKind::Release, b, Button::Left, shift, 1, &mut fx);
        assert_eq!(fx, [Effect::Copy("ready".into())]);
        assert!(pty_input(&c, &k, &log).is_empty());
        c.shutdown_tiles();
    }

    #[test]
    fn shift_let_go_mid_gesture_keeps_the_press_route() {
        let (mut c, k, log) = term_core();
        feed_tile(&c, &k, MOUSE_1000);
        let (plain, mut fx) = (Mods::default(), Vec::new());
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let a = at(&c, &k, 2, 1);
        // Shift press is a local selection: its release must not reach the app.
        c.terminal_pointer(&k, PtrKind::Press, a, Button::Left, shift, 1, &mut fx);
        c.terminal_pointer(&k, PtrKind::Release, a, Button::Left, plain, 1, &mut fx);
        // A plain press goes to the app: so does its release, Shift or not.
        c.terminal_pointer(&k, PtrKind::Press, a, Button::Left, plain, 1, &mut fx);
        c.terminal_pointer(&k, PtrKind::Release, a, Button::Left, shift, 1, &mut fx);
        assert_eq!(pty_input(&c, &k, &log), b"\x1b[<0;3;2M\x1b[<4;3;2m");
        c.shutdown_tiles();
    }

    #[test]
    fn ctrl_click_on_a_url_sends_the_app_nothing() {
        let (mut c, k, log) = term_core();
        feed_tile(&c, &k, b"\r\nhttps://example.com/x ");
        feed_tile(&c, &k, MOUSE_1000);
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let mut fx = Vec::new();
        let u = at(&c, &k, 3, 1);
        c.terminal_pointer(&k, PtrKind::Press, u, Button::Left, ctrl, 1, &mut fx);
        c.terminal_pointer(
            &k,
            PtrKind::Release,
            u,
            Button::Left,
            Mods::default(),
            1,
            &mut fx,
        );
        assert_eq!(fx, vec![Effect::OpenUrl("https://example.com/x".into())]);
        assert_eq!(pty_input(&c, &k, &log), b"", "no unmatched release");
        c.shutdown_tiles();
    }

    #[test]
    fn click_only_app_gets_no_drag_events() {
        let (mut c, k, log) = term_core();
        feed_tile(&c, &k, MOUSE_1000);
        let (m, mut fx) = (Mods::default(), Vec::new());
        let (a, b) = (at(&c, &k, 2, 1), at(&c, &k, 6, 1));
        c.terminal_pointer(&k, PtrKind::Press, a, Button::Left, m, 1, &mut fx);
        c.terminal_pointer(&k, PtrKind::Drag, b, Button::Left, m, 1, &mut fx);
        c.terminal_pointer(&k, PtrKind::Release, b, Button::Left, m, 1, &mut fx);
        assert_eq!(pty_input(&c, &k, &log), b"\x1b[<0;3;2M\x1b[<0;7;2m");
        c.shutdown_tiles();
    }

    #[test]
    fn selection_drag_past_the_bottom_clamps() {
        let (mut c, k, log) = term_core();
        let (m, mut fx) = (Mods::default(), Vec::new());
        let a = at(&c, &k, 3, 2);
        let below = Vec2::new(a.x, term_rect(&c, &k).bottom() + 50.0 / c.camera.zoom);
        c.terminal_pointer(&k, PtrKind::Press, a, Button::Left, m, 1, &mut fx);
        c.terminal_pointer(&k, PtrKind::Drag, below, Button::Left, m, 1, &mut fx);
        let end = {
            let term = c.rt.map[&k].tile.as_ref().unwrap().term.lock();
            let sel = term.selection.as_ref().expect("selecting");
            sel.to_range(&*term).expect("non-empty").end.line.0
        };
        assert_eq!(end, 24);
        c.shutdown_tiles();
        let _ = std::fs::remove_file(log);
    }

    #[test]
    fn clamp_cell_edges() {
        let lb = Rect {
            x: 10.0,
            y: 20.0,
            w: 100.0,
            h: 50.0,
        };
        let cell = |x, y| clamp_cell(lb, 10, 5, Vec2::new(x, y));
        assert_eq!(cell(0.0, 0.0), (0, 0));
        assert_eq!(cell(0.0, 40.0), (0, 2));
        assert_eq!(cell(500.0, 500.0), (9, 4));
        assert_eq!(cell(110.0, 70.0), (9, 4));
        assert_eq!(cell(500.0, 0.0), (9, 0));
        assert_eq!(cell(55.0, 32.0), (4, 1));
    }

    #[test]
    fn middle_click_pastes_unless_the_app_wants_the_mouse() {
        let (mut c, k, log) = term_core();
        let middle = |c: &mut AppCore, mods: Mods| {
            let (p, mut fx) = (at(c, &k, 2, 1), Vec::new());
            c.terminal_pointer(&k, PtrKind::Press, p, Button::Middle, mods, 1, &mut fx);
            c.terminal_pointer(&k, PtrKind::Release, p, Button::Middle, mods, 1, &mut fx);
            fx
        };
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        assert_eq!(middle(&mut c, Mods::default()), [Effect::RequestPaste]);
        feed_tile(&c, &k, MOUSE_1000);
        assert_eq!(middle(&mut c, shift), [Effect::RequestPaste]);
        assert!(middle(&mut c, Mods::default()).is_empty());
        assert_eq!(pty_input(&c, &k, &log), b"\x1b[<1;3;2M\x1b[<1;3;2m");
        c.shutdown_tiles();
    }
}
