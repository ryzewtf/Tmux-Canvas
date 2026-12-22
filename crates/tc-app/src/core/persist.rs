//! Matches the saved layout to live sessions by host and session name, and writes it back.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use tc_config::{SavedHost, SavedLayout, SavedTile};
use tc_types::{Camera, HostState, HostView, SessionInfo, SessionKey};

use super::model::Model;

/// Seconds between two checks for something to save.
const SAVE_EVERY: f64 = 1.0;

pub(super) struct Persist {
    path: PathBuf,
    /// False for `--snapshot`: places are restored, never saved.
    pub writable: bool,
    /// By host name. `order` also keeps the names that are live, as anchors for late sessions;
    /// `tiles` holds only sessions that aren't live, so a place is applied once.
    /// shortcut: entries for sessions ended while the app was closed are kept forever; prune if the file grows
    hosts: BTreeMap<String, SavedHost>,
    written: SavedLayout,
    next_check: f64,
}

impl Persist {
    pub fn new(path: PathBuf, saved: SavedLayout) -> Persist {
        Persist {
            path,
            writable: true,
            hosts: saved.hosts.clone(),
            written: saved,
            next_check: 0.0,
        }
    }

    /// Seats each newly seen session by name. Call after `gone`, before the order update, while
    /// `m.hosts` still holds the host's previous view.
    pub fn restore(&mut self, m: &mut Model, v: &HostView, first: bool) {
        let prev = m.host(v.id);
        let was_online = prev.is_some_and(|p| p.state == HostState::Online);
        let mut renamed: HashMap<String, String> = HashMap::new();
        let mut reused: Vec<(SessionKey, String)> = Vec::new();
        let mut fresh: Vec<&SessionInfo> = Vec::new();
        for s in &v.sessions {
            match prev.and_then(|p| p.sessions.iter().find(|o| o.key == s.key)) {
                Some(o) if o.name == s.name => {}
                Some(o) if was_online => {
                    renamed.insert(o.name.clone(), s.name.clone());
                }
                // After a reconnect tmux may have restarted: the same id can be another session.
                old => {
                    reused.extend(old.map(|o| (o.key.clone(), o.name.clone())));
                    fresh.push(s);
                }
            }
        }
        if !reused.is_empty() {
            self.stash(m, &v.name, &reused);
            for (k, _) in &reused {
                if let Some(o) = m.order.get_mut(&k.host) {
                    o.retain(|id| *id != k.id);
                }
                m.free.remove(k);
                m.scales.remove(k);
                m.hidden.remove(k);
            }
        }
        let Some(saved) = self.hosts.get_mut(&v.name) else {
            return;
        };
        if !renamed.is_empty() {
            let taken = |n: &String| renamed.values().any(|x| x == n);
            saved.tiles.retain(|n, _| !taken(n));
            saved.order.retain(|n| renamed.contains_key(n) || !taken(n));
            for n in &mut saved.order {
                if let Some(new) = renamed.get(n.as_str()) {
                    *n = new.clone();
                }
            }
        }
        fresh.retain(|s| saved.order.contains(&s.name) || saved.tiles.contains_key(&s.name));
        if fresh.is_empty() {
            return;
        }
        // In saved order, so each one can anchor the next.
        fresh.sort_by_key(|s| {
            let at = saved.order.iter().position(|n| *n == s.name);
            at.unwrap_or(saved.order.len())
        });
        let order = m.order.entry(v.id).or_default();
        order.retain(|id| v.sessions.iter().any(|s| s.key.id == *id));
        // Parallel to `order`.
        let mut names: Vec<String> = order
            .iter()
            .filter_map(|id| v.sessions.iter().find(|s| s.key.id == *id))
            .map(|s| s.name.clone())
            .collect();
        for s in fresh {
            let at = seat(&names, &s.name, &saved.order);
            names.insert(at, s.name.clone());
            order.insert(at, s.key.id.clone());
            let Some(t) = saved.tiles.remove(&s.name) else {
                continue;
            };
            if let Some(p) = t.pos {
                m.free.insert(s.key.clone(), p);
            }
            if let Some(x) = t.scale {
                m.scales.insert(s.key.clone(), x);
            }
            if first && t.hidden {
                m.hidden.insert(s.key.clone());
            }
        }
    }

    /// Sessions that left the view, with their last names. `server_up` = the new view is Online.
    /// Call before `restore`, while `m` still holds the sessions.
    pub fn gone(&mut self, m: &Model, host: &str, gone: &[(SessionKey, String)], server_up: bool) {
        let Some((k, _)) = gone.first() else { return };
        // Online again after a reconnect: tmux may have restarted, so nothing proves a kill.
        let ended = server_up && m.host(k.host).is_some_and(|h| h.state == HostState::Online);
        if !ended {
            self.stash(m, host, gone);
        } else if let Some(saved) = self.hosts.get_mut(host) {
            for (_, name) in gone {
                saved.order.retain(|n| n != name);
                saved.tiles.remove(name);
            }
        }
    }

    /// Puts these sessions' current places back among the unmatched entries.
    fn stash(&mut self, m: &Model, host: &str, sessions: &[(SessionKey, String)]) {
        let saved = self.hosts.entry(host.to_string()).or_default();
        for (k, name) in sessions {
            put_tile(&mut saved.tiles, m, k, name);
        }
        if let Some(v) = sessions.first().and_then(|(k, _)| m.host(k.host)) {
            saved.order = merged_order(m, v, &saved.order);
        }
    }

    pub fn snapshot(&self, m: &Model, camera: Option<Camera>) -> SavedLayout {
        let mut hosts = self.hosts.clone();
        for v in &m.hosts {
            let mut h = hosts.remove(&v.name).unwrap_or_default();
            h.order = merged_order(m, v, &h.order);
            for s in &v.sessions {
                put_tile(&mut h.tiles, m, &s.key, &s.name);
            }
            if h != SavedHost::default() {
                hosts.insert(v.name.clone(), h);
            }
        }
        SavedLayout {
            camera,
            cell_scale: m.cell_scale,
            hosts,
        }
    }

    /// At most once a second, or now with `force`; writes only when different. A failed write
    /// is tried again at the next check.
    pub fn save(
        &mut self,
        m: &Model,
        camera: Option<Camera>,
        now: f64,
        force: bool,
    ) -> std::io::Result<()> {
        if !self.writable || (!force && now < self.next_check) {
            return Ok(());
        }
        self.next_check = now + SAVE_EVERY;
        let l = self.snapshot(m, camera);
        if l != self.written {
            tc_config::save_layout(&self.path, &l)?;
            self.written = l;
        }
        Ok(())
    }
}

/// Where `name` goes in `names`: right after its nearest saved predecessor that is present, else
/// before its nearest present successor, else after its name-order predecessor (the rule for
/// new sessions).
fn seat(names: &[String], name: &str, saved: &[String]) -> usize {
    let at = |n: &String| names.iter().position(|x| x == n);
    if let Some(i) = saved.iter().position(|n| n == name) {
        let after = saved[..i].iter().rev().find_map(at).map(|p| p + 1);
        if let Some(p) = after.or_else(|| saved[i + 1..].iter().find_map(at)) {
            return p;
        }
    }
    names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.as_str() < name)
        .max_by_key(|&(_, n)| n)
        .map_or(0, |(p, _)| p + 1)
}

/// The host's live names in grid order, with the saved names that aren't live in their seats.
fn merged_order(m: &Model, v: &HostView, saved: &[String]) -> Vec<String> {
    let ids = m.order.get(&v.id).into_iter().flatten();
    let mut names: Vec<String> = ids
        .filter_map(|id| v.sessions.iter().find(|s| s.key.id == *id))
        .map(|s| s.name.clone())
        .collect();
    for n in saved {
        if !names.contains(n) {
            names.insert(seat(&names, n, saved), n.clone());
        }
    }
    names
}

/// Records `k`'s place under `name`; a plain grid tile has none.
fn put_tile(tiles: &mut BTreeMap<String, SavedTile>, m: &Model, k: &SessionKey, name: &str) {
    let t = SavedTile {
        pos: m.free.get(k).copied(),
        scale: m.scales.get(k).copied().filter(|s| (s - 1.0).abs() > 1e-3),
        hidden: m.is_hidden(k),
    };
    if t != SavedTile::default() {
        tiles.insert(name.to_string(), t);
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{host, key, session};
    use super::*;
    use tc_types::{AgentStatus, TmuxEvent, Vec2};

    fn view(h: usize, state: HostState, names: &[(usize, &str)]) -> HostView {
        let ss = names
            .iter()
            .map(|(i, n)| session(h, *i, n, AgentStatus::None))
            .collect();
        let TmuxEvent::Host(mut v) = host(h, ss) else {
            unreachable!()
        };
        v.state = state;
        v
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn saved(order: &[&str], tiles: &[(&str, SavedTile)]) -> SavedLayout {
        let h = SavedHost {
            order: strings(order),
            tiles: tiles.iter().map(|(n, t)| (n.to_string(), *t)).collect(),
        };
        SavedLayout {
            hosts: BTreeMap::from([("localhost".to_string(), h)]),
            ..Default::default()
        }
    }

    fn persist(l: SavedLayout) -> Persist {
        Persist::new(PathBuf::from("/nonexistent/layout.toml"), l)
    }

    /// One host view, in `apply_host`'s order of steps.
    fn poll(p: &mut Persist, m: &mut Model, mut v: HostView) {
        let prev = m.host(v.id).cloned();
        let last = prev.map(|p| p.sessions).unwrap_or_default();
        if matches!(v.state, HostState::Offline { .. }) {
            m.seen.remove(&v.id);
        }
        if matches!(v.state, HostState::Offline { .. } | HostState::Probing) {
            v.sessions = last.clone();
        }
        let first = !m.seen.contains(&v.id);
        let up = v.state == HostState::Online;
        if up {
            m.seen.insert(v.id);
        }
        let gone: Vec<(SessionKey, String)> = last
            .iter()
            .filter(|o| !v.sessions.iter().any(|s| s.key == o.key))
            .map(|o| (o.key.clone(), o.name.clone()))
            .collect();
        p.gone(m, &v.name, &gone, up);
        p.restore(m, &v, first);
        let order = m.order.entry(v.id).or_default();
        order.retain(|id| v.sessions.iter().any(|s| s.key.id == *id));
        let mut by_name: Vec<&SessionInfo> = v.sessions.iter().collect();
        by_name.sort_by(|a, b| a.name.cmp(&b.name));
        let mut at = 0;
        for s in by_name {
            match order.iter().position(|id| *id == s.key.id) {
                Some(i) => at = i + 1,
                None => {
                    order.insert(at, s.key.id.clone());
                    at += 1;
                }
            }
        }
        m.hosts.retain(|x| x.id != v.id);
        m.hosts.push(v);
        m.hosts.sort_by_key(|x| x.id);
        for (k, _) in &gone {
            m.forget(k);
        }
    }

    fn online(p: &mut Persist, m: &mut Model, names: &[(usize, &str)]) {
        poll(p, m, view(0, HostState::Online, names));
    }

    /// Host 0's session names in grid order.
    fn order(m: &Model) -> Vec<String> {
        merged_order(m, m.host(0).unwrap(), &[])
    }

    fn place(x: f32) -> SavedTile {
        SavedTile {
            pos: Some(Vec2::new(x, 2.0)),
            scale: Some(1.5),
            hidden: true,
        }
    }

    #[test]
    fn order_size_place_and_hidden_come_back() {
        let l = saved(&["c", "a", "b"], &[("a", place(7.0))]);
        let (mut p, mut m) = (persist(l.clone()), Model::default());
        online(&mut p, &mut m, &[(0, "a"), (1, "b"), (2, "c")]);
        assert_eq!(order(&m), ["c", "a", "b"]);
        assert_eq!(m.free[&key(0, 0)], Vec2::new(7.0, 2.0));
        assert_eq!(m.scales[&key(0, 0)], 1.5);
        assert!(m.is_hidden(&key(0, 0)));
        m.scales.insert(key(0, 1), 1.0);
        assert_eq!(p.snapshot(&m, None), l, "a default scale saves no entry");

        // The user's later changes survive every following view.
        m.order
            .insert(0, vec!["$0".into(), "$1".into(), "$2".into()]);
        m.free.clear();
        m.hidden.clear();
        online(&mut p, &mut m, &[(0, "a"), (1, "b"), (2, "c")]);
        online(&mut p, &mut m, &[(0, "a"), (1, "b"), (2, "c"), (3, "d")]);
        assert_eq!(order(&m), ["a", "b", "c", "d"]);
        assert!(m.free.is_empty() && m.hidden.is_empty());
    }

    #[test]
    fn names_win_over_reused_ids() {
        let l = saved(&["api", "web"], &[("api", place(7.0))]);
        let (mut p, mut m) = (persist(l), Model::default());
        online(&mut p, &mut m, &[(1, "api"), (0, "web")]);
        assert_eq!(order(&m), ["api", "web"]);
        assert!(m.free.contains_key(&key(0, 1)));

        // tmux restarts between two probes: the old sessions are kept, then the ids swap.
        poll(&mut p, &mut m, view(0, HostState::Probing, &[]));
        online(&mut p, &mut m, &[(0, "api"), (1, "web")]);
        assert_eq!(order(&m), ["api", "web"]);
        assert_eq!(m.free[&key(0, 0)], Vec2::new(7.0, 2.0));
        assert!(!m.free.contains_key(&key(0, 1)));

        // Same, with an id that is gone and a name that comes back a little later.
        poll(&mut p, &mut m, view(0, HostState::Probing, &[]));
        online(&mut p, &mut m, &[(1, "web")]);
        assert_eq!(order(&m), ["web"]);
        online(&mut p, &mut m, &[(1, "web"), (5, "api")]);
        assert_eq!(order(&m), ["api", "web"]);
        assert_eq!(m.free[&key(0, 5)], Vec2::new(7.0, 2.0));

        // An id reused by an unknown name inherits nothing.
        poll(&mut p, &mut m, view(0, HostState::Probing, &[]));
        online(&mut p, &mut m, &[(1, "web"), (5, "zsh")]);
        assert_eq!(order(&m), ["web", "zsh"]);
        assert!(m.free.is_empty() && m.scales.is_empty());
    }

    #[test]
    fn late_session_gets_its_old_seat() {
        let l = saved(&["c", "b", "a"], &[("b", place(7.0))]);
        let (mut p, mut m) = (persist(l.clone()), Model::default());
        online(&mut p, &mut m, &[(0, "a"), (2, "c")]);
        assert_eq!(order(&m), ["c", "a"]);
        // The seat survives save and load cycles without the session.
        for _ in 0..3 {
            let s = p.snapshot(&m, None);
            assert_eq!(s, l);
            (p, m) = (persist(s), Model::default());
            online(&mut p, &mut m, &[(0, "a"), (2, "c")]);
        }
        online(&mut p, &mut m, &[(0, "a"), (1, "b"), (2, "c")]);
        assert_eq!(order(&m), ["c", "b", "a"]);
        assert!(m.free.contains_key(&key(0, 1)));
        assert!(!m.is_hidden(&key(0, 1)));
    }

    #[test]
    fn new_session_keeps_the_name_rule() {
        let l = saved(&["d", "b"], &[]);
        let (mut p, mut m) = (persist(l), Model::default());
        online(&mut p, &mut m, &[(0, "b"), (1, "d")]);
        online(&mut p, &mut m, &[(0, "b"), (1, "d"), (2, "c")]);
        assert_eq!(order(&m), ["d", "b", "c"]);

        // Saved sessions arriving after an unsaved one still keep their own order.
        let (mut p, mut m) = (persist(saved(&["z", "b"], &[])), Model::default());
        online(&mut p, &mut m, &[(0, "m")]);
        online(&mut p, &mut m, &[(0, "m"), (1, "b"), (2, "z")]);
        assert_eq!(order(&m), ["m", "z", "b"]);
    }

    #[test]
    fn quitting_before_a_host_answers_keeps_its_layout() {
        let l = saved(&["b", "a"], &[("a", place(7.0))]);
        let (mut p, mut m) = (persist(l.clone()), Model::default());
        assert_eq!(p.snapshot(&m, None), l, "no view at all");
        poll(&mut p, &mut m, view(0, HostState::Probing, &[]));
        poll(&mut p, &mut m, view(1, HostState::Online, &[]));
        assert_eq!(p.snapshot(&m, None), l);
        let off = HostState::Offline { error: "x".into() };
        poll(&mut p, &mut m, view(0, off, &[]));
        assert_eq!(p.snapshot(&m, None), l);
    }

    #[test]
    fn killed_session_is_forgotten_but_a_stopped_server_is_not() {
        let l = saved(&["b", "a"], &[("a", place(7.0)), ("b", place(8.0))]);
        let (mut p, mut m) = (persist(l), Model::default());
        online(&mut p, &mut m, &[(0, "a"), (1, "b")]);
        online(&mut p, &mut m, &[(0, "a")]);
        let only_a = saved(&["a"], &[("a", place(7.0))]);
        assert_eq!(p.snapshot(&m, None), only_a);

        online(&mut p, &mut m, &[(0, "a"), (2, "c")]);
        m.free.insert(key(0, 0), Vec2::new(9.0, 2.0));
        m.order.insert(0, vec!["$2".into(), "$0".into()]);
        let before = p.snapshot(&m, None);
        poll(&mut p, &mut m, view(0, HostState::Idle, &[]));
        assert!(m.free.is_empty());
        assert_eq!(p.snapshot(&m, None), before);
        online(&mut p, &mut m, &[(0, "c"), (1, "a")]);
        assert_eq!(order(&m), ["c", "a"]);
        assert_eq!(m.free[&key(0, 1)], Vec2::new(9.0, 2.0));
    }

    #[test]
    fn rename_while_running_moves_the_entry() {
        let l = saved(
            &["c", "a", "old", "b"],
            &[("a", place(7.0)), ("old", place(1.0))],
        );
        let (mut p, mut m) = (persist(l), Model::default());
        online(&mut p, &mut m, &[(0, "a"), (1, "b"), (2, "c")]);
        online(&mut p, &mut m, &[(0, "old"), (1, "b"), (2, "c")]);
        let want = saved(&["c", "old", "b"], &[("old", place(7.0))]);
        assert_eq!(p.snapshot(&m, None), want);
    }

    #[test]
    fn save_writes_only_changes_and_at_most_once_a_second() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/layout.toml");
        let (mut p, mut m) = (
            Persist::new(path.clone(), SavedLayout::default()),
            Model::default(),
        );
        p.save(&m, None, 0.0, true).unwrap();
        assert!(!path.exists(), "nothing changed since the load");

        m.cell_scale = 2.0;
        p.save(&m, None, 0.5, false).unwrap();
        assert!(!path.exists(), "too early");
        p.save(&m, None, 1.0, false).unwrap();
        let (l, w) = tc_config::load_layout(&path);
        assert_eq!((l, w), (Some(p.snapshot(&m, None)), None));

        std::fs::remove_file(&path).unwrap();
        p.save(&m, None, 5.0, false).unwrap();
        assert!(!path.exists(), "unchanged");
        m.cell_scale = 3.0;
        p.save(&m, None, 5.1, true).unwrap();
        assert!(path.exists(), "forced");

        // A failed write is reported and tried again at the next check.
        std::fs::remove_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub"), "in the way").unwrap();
        m.cell_scale = 4.0;
        assert!(p.save(&m, None, 7.0, false).is_err());
        std::fs::remove_file(dir.path().join("sub")).unwrap();
        p.save(&m, None, 7.5, false).unwrap();
        assert!(!path.exists());
        p.save(&m, None, 8.0, false).unwrap();
        assert!(path.exists());
    }
}

/// The layout through a whole `AppCore`: quit, start again on the same file.
#[cfg(test)]
mod core_tests {
    use super::super::test_util::*;
    use super::super::{AppCore, CoreOpts};
    use std::path::Path;
    use std::sync::Arc;
    use tc_types::{AgentStatus, Camera, HostId, HostState, HostView, TmuxEvent, Vec2};
    use tc_ui::interact::Intent;

    fn start(path: &Path) -> AppCore {
        let (saved, warning) = tc_config::load_layout(path);
        assert_eq!(warning, None);
        let o = CoreOpts {
            layout: Some((path.into(), saved.unwrap())),
            ..test_opts()
        };
        let mut c = AppCore::new(o, Arc::new(|| {}));
        c.set_viewport(Vec2::new(1600.0, 1000.0));
        c
    }

    fn act(c: &mut AppCore, i: Intent) {
        c.apply(i, &mut Vec::new());
    }

    fn bare(h: HostId, state: HostState) -> TmuxEvent {
        TmuxEvent::Host(HostView {
            id: h,
            name: "localhost".into(),
            state,
            sessions: vec![],
            usage: vec![],
        })
    }

    #[test]
    fn restart_restores_the_layout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.toml");
        let mut c = start(&path);
        c.inject(plain(0, 6));
        settle(&mut c);
        act(
            &mut c,
            Intent::Reorder {
                key: key(0, 4),
                index: 0,
            },
        );
        act(
            &mut c,
            Intent::BreakOut {
                key: key(0, 1),
                pos: Vec2::new(9000.0, 300.0),
            },
        );
        act(
            &mut c,
            Intent::ScaleTiles {
                keys: vec![key(0, 2)],
                factor: 1.5,
            },
        );
        act(&mut c, Intent::EndResize);
        act(&mut c, Intent::ScaleAll { factor: 1.25 });
        act(&mut c, Intent::EndResize);
        c.hide(&key(0, 3));
        act(&mut c, Intent::Pan(Vec2::new(40.0, -25.0)));
        settle(&mut c);
        let (_, out) = c.m.plan_layout();
        let (hidden, cam) = (c.m.hidden.clone(), c.camera);
        drop(c);

        let mut c = start(&path);
        c.inject(plain(0, 6));
        settle(&mut c);
        assert_eq!(c.m.plan_layout().1, out);
        assert_eq!(c.m.hidden, hidden);
        assert_eq!(c.camera, cam);
    }

    #[test]
    fn restored_camera_is_not_auto_fitted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.toml");
        let cam = Camera {
            center: Vec2::new(300.0, 200.0),
            zoom: 0.9,
        };
        let l = tc_config::SavedLayout {
            camera: Some(cam),
            ..Default::default()
        };
        tc_config::save_layout(&path, &l).unwrap();
        let mut c = start(&path);
        // No tmux yet: the camera waits for the first tile.
        c.inject(bare(0, HostState::Idle));
        c.inject(plain(0, 4));
        c.inject(plain(1, 4));
        c.set_viewport(Vec2::new(1200.0, 800.0));
        assert_eq!(c.camera, cam);
    }

    #[test]
    fn restored_view_of_nothing_refits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.toml");
        let far = Camera {
            center: Vec2::new(1e6, 1e6),
            zoom: 1.0,
        };
        let l = tc_config::SavedLayout {
            camera: Some(far),
            ..Default::default()
        };
        tc_config::save_layout(&path, &l).unwrap();
        let mut c = start(&path);
        c.inject(plain(0, 2));
        assert_ne!(c.camera, far);
        let r = c
            .camera
            .rect_to_screen(c.m.target(&key(0, 0)).unwrap(), c.viewport);
        assert!(r.x >= 0.0 && r.right() <= 1600.0, "{r:?}");
    }

    #[test]
    fn a_session_made_on_an_idle_host_is_never_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.toml");
        let mut c = start(&path);
        c.inject(plain(0, 1));
        c.hide(&key(0, 0));
        drop(c);
        let mut c = start(&path);
        c.inject(bare(0, HostState::Idle));
        c.inject(plain(0, 1));
        assert!(c.m.hidden.is_empty());
    }

    #[test]
    fn asking_shows_the_docks_but_not_on_first_view() {
        let asking = || host(0, vec![session(0, 0, "s0", AgentStatus::Asking)]);
        let mut c = core();
        c.dock.close();
        c.inject(asking());
        assert_eq!(c.dock.deadline(), None, "first view");
        c.inject(plain(0, 1));
        c.dock.close();
        c.inject(asking());
        assert!(c.dock.deadline().is_some());
    }

    #[test]
    fn snapshot_mode_never_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.toml");
        let mut c = start(&path);
        c.persist.as_mut().unwrap().writable = false;
        c.inject(plain(0, 2));
        c.hide(&key(0, 0));
        settle(&mut c);
        drop(c);
        assert!(!path.exists());
    }

    #[test]
    fn a_failed_save_is_reported_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/layout.toml");
        let mut c = start(&path);
        std::fs::write(dir.path().join("sub"), "a file, not a folder").unwrap();
        c.inject(plain(0, 1));
        c.save_layout(true);
        c.save_layout(true);
        let n = c
            .toasts_for_test()
            .iter()
            .filter(|t| t.title.contains("layout"));
        assert_eq!(n.count(), 1);
    }
}
