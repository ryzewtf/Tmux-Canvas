//! `AppCore` against private tmux servers (`tmux -L tc-core-<pid>-<n>`), never the user's.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tc_app::core::{AppCore, CoreOpts, CursorKind, Effect, KeyInput, PointerInput, run_snapshot};
use tc_config::Config;
use tc_term::scroll::ScrollInput;
use tc_tmux::{HostKind, HostSpec, SshOpts};
use tc_types::{Button, DrawCmd, Mods, Rect, Vec2};
use tempfile::TempDir;
use winit::keyboard::{Key, NamedKey};

static N: AtomicUsize = AtomicUsize::new(0);
const VP: Vec2 = Vec2::new(1600.0, 1000.0);
/// A new tile's columns: a window-wide terminal, `VP` 1600 px / (18 px lines x 0.5 aspect).
const OPEN_COLS: u16 = 177;

/// A private tmux server; `Drop` kills it and removes its socket file.
struct Srv {
    name: String,
    socket: PathBuf,
}

impl Srv {
    fn new(session: &str, cols: u16, rows: u16) -> Srv {
        let name = format!(
            "tc-core-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        );
        let mut s = Srv {
            name,
            socket: PathBuf::new(),
        };
        s.start(session, cols, rows);
        s.socket = s.out(&["display", "-p", "#{socket_path}"]).into();
        assert!(s.socket.ends_with(&s.name), "socket {:?}", s.socket);
        s
    }

    fn start(&self, session: &str, cols: u16, rows: u16) {
        let (c, r) = (cols.to_string(), rows.to_string());
        let o = self.tmux(&[
            "-f",
            "/dev/null",
            "new",
            "-d",
            "-s",
            session,
            "-x",
            &c,
            "-y",
            &r,
        ]);
        assert!(o.status.success(), "{o:?}");
    }

    fn tmux(&self, args: &[&str]) -> Output {
        Command::new("tmux")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args(["-L", &self.name])
            .args(args)
            .output()
            .unwrap()
    }

    fn out(&self, args: &[&str]) -> String {
        let o = self.tmux(args);
        assert!(o.status.success(), "{args:?}: {o:?}");
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    fn spec(&self) -> HostSpec {
        HostSpec {
            id: 0,
            name: "localhost".into(),
            kind: HostKind::Local {
                socket: Some(self.name.clone()),
            },
        }
    }

    fn id(&self, session: &str) -> String {
        self.out(&["display", "-p", "-t", session, "#{session_id}"])
    }

    /// PIDs of the session's tile clients (control clients excluded).
    fn tile_clients(&self, session: &str) -> Vec<String> {
        let id = self.id(session);
        self.out(&[
            "list-clients",
            "-t",
            &id,
            "-F",
            "#{client_control_mode} #{client_pid}",
        ])
        .lines()
        .filter_map(|l| l.strip_prefix("0 ").map(String::from))
        .collect()
    }

    fn size(&self, target: &str) -> String {
        self.out(&[
            "display",
            "-p",
            "-t",
            target,
            "#{window_width}x#{window_height}",
        ])
    }
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.tmux(&["kill-server"]);
        if self.socket.file_name() == Some(self.name.as_ref()) {
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}

fn opts(srv: &Srv, dir: &TempDir) -> CoreOpts {
    CoreOpts {
        config: Config::default(),
        hosts: vec![srv.spec()],
        ssh: SshOpts {
            control_dir: dir.path().join("cm"),
            connect_timeout: 5,
            local_env: vec![("HOME".into(), dir.path().display().to_string())],
        },
        spawn_tiles: true,
        warnings: vec![],
        layout: None,
    }
}

/// The connect-time hook check reads `~/.claude`: test hosts must see a temp HOME, never the
/// developer's real one.
#[test]
fn test_hosts_never_see_the_real_home() {
    let srv = Srv::new("a", 80, 24);
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().display().to_string();
    assert!(
        opts(&srv, &dir)
            .ssh
            .local_env
            .contains(&("HOME".into(), home))
    );
}

/// Declare after its `Srv`, so the core drops (and shuts down) first.
struct App {
    c: AppCore,
    _dir: TempDir,
}

fn app(srv: &Srv) -> App {
    app_with(srv, |_| {})
}

fn app_with(srv: &Srv, cfg: impl FnOnce(&mut Config)) -> App {
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts(srv, &dir);
    cfg(&mut o.config);
    let mut c = AppCore::new(o, Arc::new(|| {}));
    c.set_viewport(VP);
    App { c, _dir: dir }
}

/// Pumps and ticks until `pred` holds; collects every effect.
fn wait(a: &mut App, secs: u64, what: &str, mut pred: impl FnMut(&mut App) -> bool) -> Vec<Effect> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut fx = Vec::new();
    loop {
        fx.extend(a.c.pump());
        a.c.tick(0.02);
        if pred(a) {
            return fx;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pump_for(a: &mut App, d: Duration) -> Vec<Effect> {
    let end = Instant::now() + d;
    wait(a, d.as_secs() + 5, "time", |_| Instant::now() >= end)
}

/// Waits for `n` tiles with attached tile clients on `sessions`.
fn ready(a: &mut App, srv: &Srv, sessions: &[&str]) {
    wait(a, 5, "tiles", |a| {
        a.c.tiles_for_test().len() == sessions.len()
    });
    wait(a, 5, "attached tile clients", |_| {
        sessions.iter().all(|s| srv.tile_clients(s).len() == 1)
    });
}

fn only_tile(a: &App) -> Rect {
    *a.c.tiles_for_test().values().next().unwrap()
}

fn screen(a: &App, w: Vec2) -> Vec2 {
    a.c.camera_for_test().to_screen(w, VP)
}

fn click(a: &mut App, p: Vec2) {
    let m = Mods::default();
    a.c.on_pointer(PointerInput::Move { pos: p, mods: m });
    a.c.on_pointer(PointerInput::Down {
        pos: p,
        button: Button::Left,
        mods: m,
    });
    a.c.on_pointer(PointerInput::Up {
        pos: p,
        button: Button::Left,
        mods: m,
    });
}

#[test]
fn discovers_and_spawns_tiles() {
    let srv = Srv::new("a", 80, 24);
    srv.start("b", 80, 24);
    let mut a = app(&srv);
    ready(&mut a, &srv, &["a", "b"]);
    let s = a.c.scene();
    assert!(s.camera.zoom > 0.5, "zoomed so text_px > 8: {:?}", s.camera);
    let terms = s
        .world
        .iter()
        .filter(|d| matches!(d, DrawCmd::Terminal { .. }))
        .count();
    assert_eq!(terms, 2);
}

#[test]
fn typing_reaches_focused_tile() {
    let srv = Srv::new("a", 80, 24);
    let mut a = app(&srv);
    ready(&mut a, &srv, &["a"]);
    let r = only_tile(&a);
    let title = screen(&a, Vec2::new(r.x + r.w * 0.6, r.y + 14.0));
    click(&mut a, title);
    let key = |key: Key, text: Option<&str>| KeyInput {
        key,
        base: None,
        numpad: false,
        text: text.map(String::from),
        mods: Mods::default(),
        pressed: true,
    };
    a.c.on_key(key(Key::Character("echo hi-42".into()), Some("echo hi-42")));
    a.c.on_key(key(Key::Named(NamedKey::Enter), None));
    wait(&mut a, 5, "hi-42 in the pane", |_| {
        srv.out(&["capture-pane", "-p", "-t", "a"])
            .contains("hi-42")
    });
}

#[test]
fn first_snapshot_makes_no_toast_then_asking_does() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join("claude");
    std::fs::copy("/usr/bin/sleep", &claude).unwrap();
    let srv = Srv::new("ag", 80, 24);
    srv.out(&[
        "respawn-pane",
        "-k",
        "-t",
        "ag",
        &format!("{} 60", claude.display()),
    ]);
    let pane = srv.out(&["display", "-p", "-t", "ag", "#{pane_id}"]);
    srv.out(&["set", "-p", "-t", &pane, "@agent_status", "asking"]);
    // respawn-pane goes through the shell, so the pane briefly reports `tmux`/`zsh`.
    // A first snapshot taken then sees a non-agent pane, and the later `claude` +
    // asking is a real transition that toasts. Start the app only once it's an agent.
    let t0 = std::time::Instant::now();
    while srv.out(&["display", "-p", "-t", &pane, "#{pane_current_command}"]) != "claude" {
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "pane never ran claude"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut a = app(&srv);
    wait(&mut a, 5, "tile", |a| a.c.tiles_for_test().len() == 1);
    pump_for(&mut a, Duration::from_millis(2500));
    assert!(
        a.c.toasts_for_test().is_empty(),
        "first snapshot made a toast"
    );
    srv.out(&["set", "-p", "-t", &pane, "@agent_status", "working"]);
    pump_for(&mut a, Duration::from_millis(2500));
    assert!(a.c.toasts_for_test().is_empty());
    srv.out(&["set", "-p", "-t", &pane, "@agent_status", "asking"]);
    wait(&mut a, 5, "asking toast", |a| {
        a.c.toasts_for_test()
            .iter()
            .any(|t| t.title == "ag needs you")
    });
}

#[test]
fn scroll_enters_copy_mode_without_tmux_mouse() {
    let srv = Srv::new("a", 80, 24);
    let mut a = app(&srv);
    ready(&mut a, &srv, &["a"]);
    let r = only_tile(&a);
    let p = screen(&a, r.center());
    // The wheel scrolls only the focused tile (owner rule); elsewhere it pans. Click to focus.
    let m = Mods::default();
    a.c.on_pointer(PointerInput::Down {
        pos: p,
        button: Button::Left,
        mods: m,
    });
    a.c.on_pointer(PointerInput::Up {
        pos: p,
        button: Button::Left,
        mods: m,
    });
    a.c.on_scroll(p, ScrollInput::Lines { dx: 0.0, dy: 3.0 }, m);
    wait(&mut a, 5, "copy mode", |_| {
        srv.out(&["display", "-p", "-t", "a", "#{pane_in_mode}"]) == "1"
    });
}

#[test]
fn osc52_becomes_copy_effect() {
    let srv = Srv::new("a", 80, 24);
    srv.out(&["set", "-s", "set-clipboard", "on"]);
    let mut a = app(&srv);
    ready(&mut a, &srv, &["a"]);
    // aGVsbG8= is "hello".
    srv.out(&[
        "send-keys",
        "-t",
        "a",
        r"printf '\033]52;c;aGVsbG8=\a'",
        "Enter",
    ]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !a.c.pump().contains(&Effect::Copy("hello".into())) {
        assert!(Instant::now() < deadline, "no Copy(hello) within 5 s");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `fit_to_tile = false`: tiles never size a session.
#[test]
fn never_resizes_sessions_end_to_end() {
    let srv = Srv::new("a", 80, 24);
    let mut a = app_with(&srv, |c| c.fit_to_tile = false);
    ready(&mut a, &srv, &["a"]);
    for (vp, pinch) in [
        (Vec2::new(800.0, 500.0), 0.5),
        (Vec2::new(2400.0, 1400.0), -0.6),
        (VP, 1.5),
    ] {
        a.c.set_viewport(vp);
        a.c.on_pinch(vp * 0.5, pinch);
        pump_for(&mut a, Duration::from_millis(1700));
    }
    assert_eq!(srv.size("a"), "80x24");
}

/// Default `fit_to_tile`: a 100x10 session takes the tile's shape (window-wide columns, rows
/// that fill it), and zooming or resizing the viewport never changes it again.
#[test]
fn fit_to_tile_reshapes_session_once() {
    let srv = Srv::new("a", 100, 10);
    let mut a = app(&srv);
    ready(&mut a, &srv, &["a"]);
    // Client rows include the status line; no renderer here, so the default cell aspect.
    let want = format!("{OPEN_COLS}x{}", tc_layout::fit_rows(OPEN_COLS, 0.5) - 1);
    wait(&mut a, 5, "window fit to the tile", |_| {
        srv.size("a") == want
    });
    for (vp, pinch) in [(Vec2::new(800.0, 500.0), 0.5), (VP, -0.6)] {
        a.c.set_viewport(vp);
        a.c.on_pinch(vp * 0.5, pinch);
        pump_for(&mut a, Duration::from_millis(1500));
    }
    assert_eq!(srv.size("a"), want);
}

/// `fit_to_tile`: when something else sets the window's size (another client that was
/// active last under `window-size latest`, or `resize-window`), the tile follows the window
/// instead of showing a cropped corner of it, and never fights it back.
#[test]
fn fit_to_tile_follows_a_window_sized_elsewhere() {
    let srv = Srv::new("a", 100, 10);
    let mut a = app(&srv);
    ready(&mut a, &srv, &["a"]);
    let fitted = format!("{OPEN_COLS}x{}", tc_layout::fit_rows(OPEN_COLS, 0.5) - 1);
    wait(&mut a, 5, "window fit to the tile", |_| {
        srv.size("a") == fitted
    });
    srv.out(&["resize-window", "-t", "a", "-x", "250", "-y", "80"]);
    let client = || {
        srv.out(&[
            "list-clients",
            "-F",
            "#{client_control_mode} #{client_width}x#{client_height}",
        ])
        .lines()
        .find_map(|l| l.strip_prefix("0 ").map(String::from))
        .unwrap_or_default()
    };
    // Window 250x80 plus the status line.
    wait(&mut a, 5, "tile client following the window", |_| {
        client() == "250x81"
    });
    pump_for(&mut a, Duration::from_millis(1200));
    assert_eq!(srv.size("a"), "250x80");
    assert_eq!(client(), "250x81");
}

/// `fit_to_tile = false`: switching tabs never resizes either window.
#[test]
fn window_switch_keeps_window_sizes() {
    let srv = Srv::new("w", 100, 30);
    srv.out(&["new-window", "-d", "-t", "w"]);
    let w1 = srv.out(&["display", "-p", "-t", "w:1", "#{window_id}"]);
    srv.out(&["resize-window", "-t", &w1, "-x", "60", "-y", "20"]);
    // Back to the default sizing, or `manual` would hide a resize.
    srv.out(&["set", "-wu", "-t", &w1, "window-size"]);
    let sizes = || {
        srv.out(&[
            "list-windows",
            "-t",
            "w",
            "-F",
            "#{window_id}=#{window_width}x#{window_height}",
        ])
    };
    let w0 = srv.out(&["display", "-p", "-t", "w:0", "#{window_id}"]);
    let want = format!("{w0}=100x30\n{w1}=60x20");
    assert_eq!(sizes(), want);
    let mut a = app_with(&srv, |c| c.fit_to_tile = false);
    ready(&mut a, &srv, &["w"]);
    pump_for(&mut a, Duration::from_millis(1200));
    // Find the second tab: the second run of pointer cursors along the title bar.
    let r = only_tile(&a);
    let (mut runs, mut last) = (Vec::new(), CursorKind::Default);
    let mut x = r.x + 30.0;
    while x < r.x + r.w * 0.7 {
        let p = screen(&a, Vec2::new(x, r.y + 14.0));
        let fxs = a.c.on_pointer(PointerInput::Move {
            pos: p,
            mods: Mods::default(),
        });
        for fx in fxs {
            if let Effect::Cursor(k) = fx {
                if k == CursorKind::Pointer && last != CursorKind::Pointer {
                    runs.push(x);
                }
                last = k;
            }
        }
        x += 1.0;
    }
    assert!(runs.len() >= 2, "tabs at {runs:?}");
    let tab = screen(&a, Vec2::new(runs[1] + 3.0, r.y + 14.0));
    click(&mut a, tab);
    wait(&mut a, 5, "window 1 active", |_| {
        srv.out(&["display", "-p", "-t", "w", "#{window_id}"]) == w1
    });
    pump_for(&mut a, Duration::from_millis(2500));
    assert_eq!(sizes(), want);
}

#[test]
fn exited_tile_respawns() {
    let srv = Srv::new("a", 80, 24);
    let mut a = app(&srv);
    ready(&mut a, &srv, &["a"]);
    let before = srv.tile_clients("a");
    srv.out(&["detach-client", "-s", &srv.id("a")]);
    wait(&mut a, 3, "a new tile client", |_| {
        let now = srv.tile_clients("a");
        now.len() == 1 && now != before
    });
}

#[test]
fn snapshot_writes_png() {
    let Some(_gpu) = tc_render::test_gpu_or_skip() else {
        return;
    };
    let srv = Srv::new("a", 80, 24);
    srv.start("b", 100, 30);
    srv.out(&["send-keys", "-t", "a", "echo snapshot-a", "Enter"]);
    let dir = tempfile::tempdir().unwrap();
    let out = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../target/snapshots/core-snapshot.png"
    ));
    let _ = std::fs::create_dir_all(out.parent().unwrap());
    let _ = std::fs::remove_file(&out);
    run_snapshot(opts(&srv, &dir), &out, (1600, 1000), Duration::from_secs(3)).unwrap();
    let img = image::open(&out).unwrap();
    assert_eq!((img.width(), img.height()), (1600, 1000));
    eprintln!("snapshot: {}", out.display());
}

/// `fit_to_tile`: a narrower, taller client (an ssh terminal) is followed while it is
/// attached, and once it leaves the tile goes back to its own columns instead of keeping
/// the narrow ones (which made its text huge).
#[test]
fn fit_to_tile_regains_its_width_after_a_narrow_client_leaves() {
    let srv = Srv::new("a", 67, 19);
    let mut a = app(&srv);
    ready(&mut a, &srv, &["a"]);
    let tile_client = || {
        srv.out(&[
            "list-clients",
            "-F",
            "#{client_control_mode} #{client_width}x#{client_height}",
        ])
        .lines()
        .filter_map(|l| l.strip_prefix("0 ").map(String::from))
        .collect::<Vec<_>>()
    };
    let own = format!("{OPEN_COLS}x{}", tc_layout::fit_rows(OPEN_COLS, 0.5));
    wait(&mut a, 5, "tile at its own grid", |_| {
        tile_client() == [own.clone()]
    });
    let mut outside = Command::new("script")
        .args([
            "-qfc",
            &format!(
                "stty cols 67 rows 90; exec tmux -L {} attach -t a",
                srv.name
            ),
            "/dev/null",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait(&mut a, 5, "tile following the narrow client", |_| {
        tile_client() == ["67x90", "67x90"]
    });
    outside.kill().unwrap();
    outside.wait().unwrap();
    wait(&mut a, 5, "tile back at its own grid", |_| {
        tile_client() == [own.clone()]
    });
}
