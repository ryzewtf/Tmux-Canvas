//! Integration tests against private tmux servers (`tmux -L tc-test-<pid>-<n>`), never the user's.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tc_tmux::{HostKind, HostSpec, SshOpts, TmuxService, shell_quote, start};
use tc_types::{
    AgentStatus, HookState, HostState, HostView, SessionInfo, SessionKey, TmuxCmd, TmuxEvent,
};
use tempfile::TempDir;

static N: AtomicUsize = AtomicUsize::new(0);

/// The control client's own session (hostloop.rs), never shown as a tile.
const HIDDEN: &str = "__tmuxcanvas";

/// A private tmux server; `Drop` kills it and removes its socket file.
struct Srv {
    name: String,
    socket: PathBuf,
}

impl Srv {
    fn new(session: &str, cols: u16, rows: u16) -> Srv {
        let name = format!(
            "tc-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        );
        let mut s = Srv {
            name,
            socket: PathBuf::new(),
        };
        s.start(session, cols, rows);
        // Read once while the server surely runs: tests may kill it before Drop.
        s.socket = s.out(&["display", "-p", "#{socket_path}"]).into();
        assert!(s.socket.ends_with(&s.name), "socket {:?}", s.socket);
        s
    }

    fn start(&self, session: &str, cols: u16, rows: u16) {
        let (c, r) = (cols.to_string(), rows.to_string());
        let args = [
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
        ];
        // Right after `kill-server` the old server may still be exiting; a client that reaches
        // it fails ("server exited unexpectedly"), so retry briefly.
        for _ in 0..20 {
            if self.tmux(&args).status.success() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let o = self.tmux(&args);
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
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.tmux(&["kill-server"]);
        if self.socket.file_name() == Some(self.name.as_ref()) {
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}

/// A running service; `Drop` shuts it down (declare it after its `Srv`).
struct Svc {
    s: TmuxService,
    _dir: TempDir,
}

impl Drop for Svc {
    fn drop(&mut self) {
        let _ = self.s.cmds.send(TmuxCmd::Shutdown);
    }
}

fn opts(dir: &Path) -> SshOpts {
    SshOpts {
        control_dir: dir.join("cm"),
        connect_timeout: 5,
        local_env: vec![],
    }
}

fn svc_with(spec: HostSpec, new_size: (u16, u16), tweak: impl FnOnce(&mut SshOpts)) -> Svc {
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts(dir.path());
    tweak(&mut o);
    // The connect-time hook check reads ~/.claude: never the real one.
    if !o.local_env.iter().any(|(k, _)| k == "HOME") {
        o.local_env
            .push(("HOME".into(), dir.path().display().to_string()));
    }
    Svc {
        s: start(vec![spec], o, new_size, Arc::new(|| {})),
        _dir: dir,
    }
}

fn svc(srv: &Srv) -> Svc {
    svc_with(srv.spec(), (200, 50), |_| {})
}

fn send(svc: &Svc, cmd: TmuxCmd) {
    svc.s.cmds.send(cmd).unwrap();
}

fn wait_for(svc: &Svc, secs: u64, pred: impl Fn(&TmuxEvent) -> bool) -> TmuxEvent {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut seen = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match svc.s.events.recv_timeout(left) {
            Ok(ev) if pred(&ev) => return ev,
            Ok(ev) => seen.push(ev),
            Err(_) => break,
        }
    }
    panic!("no matching event within {secs} s; saw {seen:#?}");
}

fn host(ev: &TmuxEvent) -> Option<&HostView> {
    match ev {
        TmuxEvent::Host(v) => Some(v),
        _ => None,
    }
}

fn online(ev: &TmuxEvent) -> Option<&HostView> {
    host(ev).filter(|v| v.state == HostState::Online)
}

fn wait_online(svc: &Svc, secs: u64, pred: impl Fn(&HostView) -> bool) -> HostView {
    let ev = wait_for(svc, secs, |e| online(e).is_some_and(&pred));
    online(&ev).unwrap().clone()
}

fn named<'a>(v: &'a HostView, name: &str) -> &'a SessionInfo {
    v.sessions.iter().find(|s| s.name == name).unwrap()
}

fn key(srv: &Srv, session: &str) -> SessionKey {
    SessionKey {
        host: 0,
        id: srv.out(&["display", "-p", "-t", session, "#{session_id}"]),
    }
}

#[test]
fn discovers_sessions_sorted_with_sizes() {
    let srv = Srv::new("b", 80, 24);
    srv.start("a", 100, 30);
    let svc = svc(&srv);
    let v = wait_online(&svc, 4, |v| v.sessions.len() == 2);
    let names: Vec<&str> = v.sessions.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    // Client size: `new -y 30` makes a 30-row window, plus tmux's one status line.
    let a = named(&v, "a");
    assert_eq!((a.cols, a.rows), (100, 31));
    assert_eq!(v.name, "localhost");
}

#[test]
fn status_comes_from_pane_options() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join("claude");
    std::fs::copy("/usr/bin/sleep", &claude).unwrap();
    let srv = Srv::new("ag", 80, 24);
    srv.start("sh", 80, 24);
    srv.out(&[
        "respawn-pane",
        "-k",
        "-t",
        "ag",
        &format!("{} 60", claude.display()),
    ]);
    let ag = srv.out(&["display", "-p", "-t", "ag", "#{pane_id}"]);
    let sh = srv.out(&["display", "-p", "-t", "sh", "#{pane_id}"]);
    for p in [&ag, &sh] {
        srv.out(&["set", "-p", "-t", p, "@agent_status", "asking"]);
        srv.out(&["set", "-p", "-t", p, "@agent_task", "Allow Bash?"]);
    }
    let svc = svc(&srv);
    let v = wait_online(&svc, 4, |v| {
        v.sessions.len() == 2 && named(v, "ag").status == AgentStatus::Asking
    });
    assert_eq!(named(&v, "ag").task, "Allow Bash?");
    // A non-agent pane left "asking" means the agent died mid-turn (Task 1.2).
    assert_eq!(named(&v, "sh").status, AgentStatus::Exited);
}

#[test]
fn alternate_screen_comes_from_the_pane() {
    let srv = Srv::new("alt", 80, 24);
    srv.start("sh", 80, 24);
    srv.out(&[
        "respawn-pane",
        "-k",
        "-t",
        "alt",
        r"printf '\033[?1049h'; sleep 60",
    ]);
    let svc = svc(&srv);
    let v = wait_online(&svc, 4, |v| {
        v.sessions.len() == 2 && named(v, "alt").alternate
    });
    assert!(!named(&v, "sh").alternate);
}

/// A non-UTF-8 locale (the norm for `ssh host -- cmd`) makes the tmux client sanitize
/// control chars, so the tab-separated list-panes lines arrive with `_` and are dropped.
#[test]
fn sessions_seen_under_c_locale() {
    let srv = Srv::new("loc", 80, 24);
    let svc = svc_with(srv.spec(), (200, 50), |o| {
        o.local_env = vec![("LC_ALL".into(), "C".into()), ("LANG".into(), "C".into())]
    });
    let v = wait_online(&svc, 4, |v| v.sessions.len() == 1);
    assert_eq!(v.sessions[0].name, "loc");
}

#[test]
fn new_session_gets_creation_size() {
    let srv = Srv::new("a", 80, 24);
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    send(
        &svc,
        TmuxCmd::NewSession {
            host: 0,
            command: None,
        },
    );
    let TmuxEvent::Created(k) = wait_for(&svc, 4, |e| matches!(e, TmuxEvent::Created(_))) else {
        unreachable!()
    };
    assert!(k.id.starts_with('$'), "{k:?}");
    let v = wait_online(&svc, 4, |v| v.sessions.iter().any(|s| s.key == k));
    let s = v.sessions.iter().find(|s| s.key == k).unwrap();
    assert_eq!((s.cols, s.rows), (200, 51)); // 50-row window + status line
}

#[test]
fn rename_and_kill_with_hostile_name() {
    let srv = Srv::new("a", 80, 24);
    srv.start("z", 80, 24);
    let k = key(&srv, "z");
    let svc = svc(&srv);
    wait_online(&svc, 4, |v| v.sessions.len() == 2);
    // A line break would end the control-mode command and start another one.
    send(&svc, TmuxCmd::Rename(k.clone(), "a\nkill-server".into()));
    let ev = wait_for(&svc, 4, |e| matches!(e, TmuxEvent::Failed { .. }));
    let TmuxEvent::Failed { message, .. } = ev else {
        unreachable!()
    };
    assert_eq!(message, "Names can't contain line breaks.");
    let names = srv.out(&["ls", "-F", "#{session_name}"]);
    let names: Vec<_> = names.lines().filter(|n| *n != HIDDEN).collect();
    assert_eq!(names, ["a", "z"]);
    let hostile = r#"it's "x" $HOME #{session_id} ☃"#;
    send(&svc, TmuxCmd::Rename(k.clone(), hostile.into()));
    wait_online(&svc, 4, |v| {
        v.sessions.iter().any(|s| s.key == k && s.name == hostile)
    });
    send(&svc, TmuxCmd::Kill(k.clone()));
    wait_for(&svc, 4, |e| {
        host(e).is_some_and(|v| {
            matches!(v.state, HostState::Online | HostState::Idle)
                && !v.sessions.iter().any(|s| s.key == k)
        })
    });
}

#[test]
fn never_resizes_sessions() {
    let srv = Srv::new("a", 80, 24);
    let size = || {
        srv.out(&[
            "display",
            "-p",
            "-t",
            "$0",
            "#{window_width}x#{window_height}",
        ])
    };
    assert_eq!(size(), "80x24");
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(size(), "80x24");
    drop(svc);
}

/// A tile attached exactly as the app does (`HostSpec::attach`) in a `cols`x`rows` pty.
fn spawn_tile(
    srv: &Srv,
    id: &str,
    fit: bool,
    dir: &std::path::Path,
    cols: u16,
    rows: u16,
) -> std::process::Child {
    let sp = srv.spec().attach(id, fit, 0, &opts(dir));
    let argv = std::iter::once(&sp.program)
        .chain(&sp.args)
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    // stdin stays open: EOF would make `script` type ^D into the pane.
    Command::new("script")
        .args([
            "-qfc",
            &format!("stty cols {cols} rows {rows}; exec {argv}"),
            "/dev/null",
        ])
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .envs(sp.env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

/// `fit_to_tile`: next to the control client, a tile sizes its window like any client.
#[test]
fn fit_tile_sizes_window() {
    let srv = Srv::new("a", 80, 24);
    let k = key(&srv, "a");
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    let dir = tempfile::tempdir().unwrap();
    let mut tile = spawn_tile(&srv, &k.id, true, dir.path(), 120, 40);
    let deadline = Instant::now() + Duration::from_secs(4);
    let size = || {
        srv.out(&[
            "display",
            "-p",
            "-t",
            "a",
            "#{window_width}x#{window_height}",
        ])
    };
    // 40 rows = 39-row window + status line.
    while size() != "120x39" {
        assert!(
            Instant::now() < deadline,
            "window never fit the tile: {}",
            size()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = tile.kill();
    let _ = tile.wait();
}

/// Tiles attached exactly as the app does, in 100x30 ptys, one on each session, with only the
/// control client (on its own hidden session) beside them.
#[test]
fn tile_alone_never_resizes_window() {
    let srv = Srv::new("a", 80, 24);
    srv.start("b", 80, 24);
    srv.out(&["new-window", "-d", "-t", "a"]);
    let second = srv.out(&["display", "-p", "-t", "a:1", "#{window_id}"]);
    let k = key(&srv, "a");
    let sizes = || {
        let all = srv.out(&[
            "list-windows",
            "-a",
            "-F",
            "#{session_name} #{window_width}x#{window_height}",
        ]);
        let user = all
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter(|(s, _)| *s != HIDDEN);
        user.map(|(_, size)| size).collect::<Vec<_>>().join("\n")
    };
    assert_eq!(sizes(), "80x24\n80x24\n80x24");
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    let until = |what: &str, pred: &dyn Fn(&str) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let c = srv.out(&[
                "list-clients",
                "-F",
                "#{client_control_mode} #{client_width}x#{client_height}",
            ]);
            if pred(&c) {
                break;
            }
            assert!(Instant::now() < deadline, "{what}: {c:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    until("no control client", &|c| {
        c.lines().any(|l| l.starts_with('1'))
    });
    let dir = tempfile::tempdir().unwrap();
    let mut tiles: Vec<_> = [k.id.clone(), key(&srv, "b").id]
        .iter()
        .map(|id| spawn_tile(&srv, id, false, dir.path(), 100, 30))
        .collect();
    until("tiles never attached at 100x30", &|c| {
        c.lines().filter(|l| *l == "0 100x30").count() == 2
    });
    send(&svc, TmuxCmd::SelectWindow(k, second.clone()));
    let deadline = Instant::now() + Duration::from_secs(4);
    while srv.out(&["display", "-p", "-t", "a", "#{window_id}"]) != second {
        assert!(Instant::now() < deadline, "select-window never landed");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(2));
    let got = sizes();
    for t in &mut tiles {
        let _ = t.kill();
        let _ = t.wait();
    }
    assert_eq!(got, "80x24\n80x24\n80x24");
}

#[test]
fn rename_to_dash_name() {
    let srv = Srv::new("a", 80, 24);
    let k = key(&srv, "a");
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    send(&svc, TmuxCmd::Rename(k.clone(), "-foo".into()));
    wait_online(&svc, 4, |v| {
        v.sessions.iter().any(|s| s.key == k && s.name == "-foo")
    });
}

/// Review Focus #4: a control connection that stops answering is replaced within the poll
/// limit (`connect_timeout + 5` s), with no user action. (Stopping the client process proves
/// nothing: tmux hands the client's stdio to the server, so the server itself is stopped.)
#[test]
fn a_hung_control_connection_is_replaced() {
    let srv = Srv::new("a", 80, 24);
    let svc = svc_with(srv.spec(), (200, 50), |o| o.connect_timeout = 1);
    wait_online(&svc, 4, |_| true);
    let ctl_pid = |s: &Srv| {
        s_out(
            s,
            &["list-clients", "-F", "#{client_pid} #{client_control_mode}"],
        )
        .lines()
        .find_map(|l| l.strip_suffix(" 1").map(str::to_string))
    };
    let old = ctl_pid(&srv).expect("a control client");
    let server = srv.out(&["display", "-p", "#{pid}"]);
    let signal = |sig: &str, pid: &str| {
        let ok = Command::new("kill").args([sig, pid]).status().unwrap();
        assert!(ok.success());
    };
    signal("-STOP", &server);
    // Past the 6 s poll limit, then the server answers again (the re-probe waits up to 30 s).
    let cont = std::thread::spawn({
        let server = server.clone();
        move || {
            std::thread::sleep(Duration::from_secs(8));
            Command::new("kill")
                .args(["-CONT", &server])
                .status()
                .unwrap();
        }
    });
    wait_for(&svc, 12, |e| {
        host(e).is_some_and(|v| v.state == HostState::Probing)
    });
    cont.join().unwrap();
    wait_online(&svc, 10, |_| true);
    assert!(
        ctl_pid(&srv).is_some_and(|p| p != old),
        "still the old control client"
    );
}

/// Review Focus #3: an Idle host's probe starts no server and makes no hidden session.
#[test]
fn probe_never_starts_a_server() {
    let srv = Srv::new("a", 80, 24);
    srv.out(&["kill-server"]);
    let svc = svc(&srv);
    wait_for(&svc, 4, |e| {
        host(e).is_some_and(|v| v.state == HostState::Idle)
    });
    assert!(!srv.tmux(&["ls"]).status.success(), "a server was started");
}

#[test]
fn reconnects_after_server_restart() {
    let srv = Srv::new("a", 80, 24);
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    srv.out(&["kill-server"]);
    wait_for(&svc, 4, |e| {
        host(e).is_some_and(|v| matches!(v.state, HostState::Idle | HostState::Offline { .. }))
    });
    srv.start("b", 80, 24);
    wait_online(&svc, 10, |v| {
        v.sessions.len() == 1 && v.sessions[0].name == "b"
    });
}

/// Review Focus #1: hooks that print must not shift control-mode replies.
#[test]
fn hook_output_keeps_sessions() {
    let srv = Srv::new("a", 80, 24);
    srv.out(&["new-window", "-d", "-t", "a"]);
    let w0 = srv.out(&["display", "-p", "-t", "a:0", "#{window_id}"]);
    srv.out(&[
        "set-hook",
        "-g",
        "after-select-window",
        "display-message -p hi",
    ]);
    let k = key(&srv, "a");
    let svc = svc(&srv);
    wait_online(&svc, 4, |v| v.sessions.len() == 1);
    // Twice from the server's CLI, once through the service's own control client.
    for i in [1, 0, 1] {
        if i == 0 {
            send(&svc, TmuxCmd::SelectWindow(k.clone(), w0.clone()));
        } else {
            srv.out(&["select-window", "-t", "a:1"]);
        }
        wait_for(&svc, 4, |e| {
            let Some(v) = host(e) else { return false };
            assert!(v.sessions.iter().any(|s| s.name == "a"), "{v:?}");
            v.state == HostState::Online && v.sessions[0].windows[i].active
        });
    }
}

#[test]
fn killing_any_session_keeps_the_control_client() {
    let srv = Srv::new("a", 80, 24);
    srv.start("b", 80, 24);
    // `a` is the first session: the one the control client used to attach to.
    let a = key(&srv, "a");
    let svc = svc(&srv);
    wait_online(&svc, 4, |v| v.sessions.len() == 2);
    send(&svc, TmuxCmd::Kill(a));
    let ev = wait_for(&svc, 4, |e| host(e).is_some());
    let v = host(&ev).unwrap();
    assert_eq!(v.state, HostState::Online, "{v:?}");
    let names: Vec<&str> = v.sessions.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["b"]);
}

#[test]
fn new_session_uses_home_and_command() {
    let srv = Srv::new("a", 80, 24);
    let home = tempfile::tempdir().unwrap();
    let h = home.path().canonicalize().unwrap().display().to_string();
    let env = h.clone();
    let svc = svc_with(srv.spec(), (200, 50), |o| {
        o.local_env = vec![("HOME".into(), env)]
    });
    wait_online(&svc, 4, |_| true);
    send(
        &svc,
        TmuxCmd::NewSession {
            host: 0,
            command: Some("sleep 60".into()),
        },
    );
    let TmuxEvent::Created(k) = wait_for(&svc, 4, |e| matches!(e, TmuxEvent::Created(_))) else {
        unreachable!()
    };
    let fmt = "#{pane_current_command} #{pane_current_path}";
    let want = format!("sleep {h}");
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let got = srv.out(&["display", "-p", "-t", &k.id, fmt]);
        if got == want {
            break;
        }
        assert!(Instant::now() < deadline, "{got:?} != {want:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn select_window_and_copy_mode_scroll() {
    let srv = Srv::new("a", 80, 24);
    let first = srv.out(&["display", "-p", "-t", "a", "#{window_id}"]);
    srv.out(&["new-window", "-d", "-t", "a"]);
    srv.out(&["select-window", "-t", "a:1"]);
    let k = key(&srv, "a");
    let svc = svc(&srv);
    let v = wait_online(&svc, 4, |v| v.sessions[0].windows.len() == 2);
    assert!(!v.sessions[0].windows[0].active);
    send(&svc, TmuxCmd::SelectWindow(k.clone(), first.clone()));
    let v = wait_online(&svc, 4, |v| v.sessions[0].windows[0].active);
    assert_eq!(v.sessions[0].windows[0].id, first);
    let pane = v.sessions[0].active_pane.clone();
    send(
        &svc,
        TmuxCmd::Scroll {
            key: k,
            pane: pane.clone(),
            lines: 3,
        },
    );
    let deadline = Instant::now() + Duration::from_secs(4);
    while srv.out(&["display", "-p", "-t", &pane, "#{pane_in_mode}"]) != "1" {
        assert!(Instant::now() < deadline, "pane never entered copy mode");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn mark_count(s: &str) -> usize {
    s.matches(tc_hook::MARK).count()
}

#[test]
fn hook_install_roundtrip_local() {
    let srv = Srv::new("a", 80, 24);
    let home = tempfile::tempdir().unwrap();
    let h = home.path().display().to_string();
    let second = home.path().join(".claude-account2");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("settings.json"), "{}").unwrap();
    let svc = svc_with(srv.spec(), (200, 50), |o| {
        o.local_env = vec![("HOME".into(), h)]
    });
    send(&svc, TmuxCmd::PrepareHook(0));
    let TmuxEvent::HookPlan { diff, settings, .. } =
        wait_for(&svc, 4, |e| matches!(e, TmuxEvent::HookPlan { .. }))
    else {
        unreachable!()
    };
    assert!(diff.contains("tmuxcanvas-status.sh"));
    send(&svc, TmuxCmd::InstallHook { host: 0, settings });
    wait_for(&svc, 4, |e| *e == TmuxEvent::HookInstalled(0));
    let json = std::fs::read_to_string(home.path().join(".claude/settings.json")).unwrap();
    // Valid JSON with exactly our 13 groups: merging again parses it and changes nothing.
    assert_eq!(tc_hook::merge(&json).unwrap(), json);
    assert_eq!(mark_count(&json), 13);
    assert!(
        json.contains("tmuxcanvas-statusline.sh"),
        "statusLine wrapped"
    );
    let json2 = std::fs::read_to_string(second.join("settings.json")).unwrap();
    assert_eq!(mark_count(&json2), 13);
    assert!(json2.contains("tmuxcanvas-statusline.sh"));
    let line = home.path().join(".claude/hooks/tmuxcanvas-statusline.sh");
    assert_eq!(std::fs::read_to_string(line).unwrap(), tc_hook::STATUSLINE);
    use std::os::unix::fs::PermissionsExt;
    let script = home.path().join(".claude/hooks/tmuxcanvas-status.sh");
    assert!(std::fs::metadata(&script).unwrap().permissions().mode() & 0o111 != 0);
    assert_eq!(std::fs::read_to_string(script).unwrap(), tc_hook::SCRIPT);
    let notes = home.path().join(".claude/hooks/tmuxcanvas-notes.sh");
    assert_eq!(std::fs::read_to_string(notes).unwrap(), tc_hook::NOTES);
}

#[test]
fn hook_state_reported_on_connect() {
    let srv = Srv::new("a", 80, 24);
    let home = tempfile::tempdir().unwrap();
    let h = home.path().display().to_string();
    let svc = svc_with(srv.spec(), (200, 50), |o| {
        o.local_env = vec![("HOME".into(), h)]
    });
    // No ~/.claude at all: Missing, and no error toast.
    let ev = wait_for(&svc, 4, |e| {
        assert!(!matches!(e, TmuxEvent::Failed { .. }), "{e:?}");
        matches!(e, TmuxEvent::Hook { .. })
    });
    assert_eq!(
        ev,
        TmuxEvent::Hook {
            host: 0,
            state: HookState::Missing
        }
    );
    // ... nor later
    let quiet = Instant::now() + Duration::from_secs(1);
    while let Some(left) = quiet.checked_duration_since(Instant::now()) {
        if let Ok(e) = svc.s.events.recv_timeout(left) {
            assert!(!matches!(e, TmuxEvent::Failed { .. }), "{e:?}");
        }
    }
    send(&svc, TmuxCmd::PrepareHook(0));
    let TmuxEvent::HookPlan { settings, .. } =
        wait_for(&svc, 4, |e| matches!(e, TmuxEvent::HookPlan { .. }))
    else {
        unreachable!()
    };
    send(&svc, TmuxCmd::InstallHook { host: 0, settings });
    wait_for(&svc, 4, |e| {
        assert!(!matches!(e, TmuxEvent::Failed { .. }), "{e:?}");
        *e == TmuxEvent::Hook {
            host: 0,
            state: HookState::Current,
        }
    });
}

#[test]
fn slow_hook_check_never_delays_the_poll() {
    // settings.json is a FIFO nobody writes: the check's grep blocks until its timeout (10 s).
    let srv = Srv::new("a", 80, 24);
    let home = tempfile::tempdir().unwrap();
    let fifo = home.path().join(".claude/settings.json");
    std::fs::create_dir_all(fifo.parent().unwrap()).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let h = home.path().display().to_string();
    let svc = svc_with(srv.spec(), (200, 50), |o| {
        o.local_env = vec![("HOME".into(), h)]
    });
    wait_online(&svc, 3, |v| !v.sessions.is_empty());
    send(&svc, TmuxCmd::Rename(key(&srv, "a"), "b".into()));
    wait_online(&svc, 3, |v| v.sessions.iter().any(|s| s.name == "b"));
    // Release the check's grep, blocked opening the FIFO: a read-write open never blocks on
    // Linux and counts as a writer; closing it gives the reader EOF. Repeated below, as on a
    // busy machine the grep may not have opened it yet.
    let release = || {
        drop(
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&fifo)
                .unwrap(),
        )
    };
    release();
    let gone = Instant::now() + Duration::from_secs(3);
    while Command::new("pgrep")
        .args(["-f", &fifo.display().to_string()])
        .status()
        .unwrap()
        .success()
    {
        assert!(
            Instant::now() < gone,
            "the hook check is still blocked on {fifo:?}"
        );
        release();
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn hook_refuses_invalid_json() {
    let srv = Srv::new("a", 80, 24);
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join(".claude/settings.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{ bad").unwrap();
    let h = home.path().display().to_string();
    let svc = svc_with(srv.spec(), (200, 50), |o| {
        o.local_env = vec![("HOME".into(), h)]
    });
    send(&svc, TmuxCmd::PrepareHook(0));
    let ev = wait_for(&svc, 4, |e| matches!(e, TmuxEvent::Failed { .. }));
    let TmuxEvent::Failed { message, .. } = ev else {
        unreachable!()
    };
    assert!(message.contains("isn't valid JSON"), "{message}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ bad");
}

#[test]
fn private_empty_server_is_idle() {
    let srv = Srv::new("a", 80, 24);
    srv.out(&["set", "-s", "exit-empty", "off"]);
    srv.out(&["kill-session", "-t", "a"]);
    let svc = svc(&srv);
    let ev = wait_for(&svc, 4, |e| {
        host(e).is_some_and(|v| v.state != HostState::Probing)
    });
    assert_eq!(host(&ev).unwrap().state, HostState::Idle);
    // Commands that need the control client are refused, not lost.
    send(
        &svc,
        TmuxCmd::Kill(SessionKey {
            host: 0,
            id: "$0".into(),
        }),
    );
    let ev = wait_for(&svc, 4, |e| matches!(e, TmuxEvent::Failed { .. }));
    assert_eq!(
        ev,
        TmuxEvent::Failed {
            host: 0,
            message: "localhost isn't connected".into()
        }
    );
}

#[test]
fn offline_host_reports_and_retries() {
    let spec = HostSpec {
        id: 0,
        name: "nowhere".into(),
        kind: HostKind::Ssh {
            alias: "tc-nonexistent.invalid".into(),
        },
    };
    let svc = svc_with(spec, (200, 50), |o| o.connect_timeout = 2);
    let offline =
        |e: &TmuxEvent| host(e).is_some_and(|v| matches!(v.state, HostState::Offline { .. }));
    let ev = wait_for(&svc, 10, offline);
    let HostState::Offline { error } = &host(&ev).unwrap().state else {
        unreachable!()
    };
    assert!(!error.contains("ControlPath"), "{error}");
    send(&svc, TmuxCmd::Retry(0));
    wait_for(&svc, 4, |e| {
        host(e).is_some_and(|v| v.state == HostState::Probing)
    });
    wait_for(&svc, 10, offline);
}

/// Only our hidden control session left: the host has no sessions of the user's.
#[test]
fn hidden_session_alone_is_idle() {
    let srv = Srv::new("__tmuxcanvas", 80, 24);
    let svc = svc(&srv);
    let ev = wait_for(&svc, 4, |e| {
        host(e).is_some_and(|v| v.state != HostState::Probing)
    });
    assert_eq!(host(&ev).unwrap().state, HostState::Idle);
}

/// The control session lives only while we're attached: quitting leaves nothing on the server.
#[test]
fn control_session_goes_away_with_the_app() {
    let srv = Srv::new("a", 80, 24);
    let has = |s: &Srv| {
        s.tmux(&["has-session", "-t", "=__tmuxcanvas"])
            .status
            .success()
    };
    {
        let svc = svc(&srv);
        wait_online(&svc, 4, |_| true);
        assert!(has(&srv), "created while connected");
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while has(&srv) {
        assert!(
            Instant::now() < deadline,
            "__tmuxcanvas left behind after quit; clients: {:?} opt: {:?}",
            s_out(
                &srv,
                &[
                    "list-clients",
                    "-F",
                    "#{client_name} #{session_name} #{client_flags}"
                ]
            ),
            s_out(&srv, &["show", "-t", "=__tmuxcanvas", "destroy-unattached"])
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(srv.out(&["ls", "-F", "#{session_name}"]), "a");
}

fn s_out(s: &Srv, a: &[&str]) -> String {
    String::from_utf8_lossy(&s.tmux(a).stdout).into_owned()
}

/// Session "a" running `cat`, its pane asking the prompt that started at 100.
fn asking_cat(srv: &Srv) -> (SessionKey, String) {
    srv.out(&["respawn-pane", "-k", "-t", "a", "cat"]);
    let pane = srv.out(&["display", "-p", "-t", "a", "#{pane_id}"]);
    srv.out(&["set", "-p", "-t", &pane, "@agent_status", "asking"]);
    srv.out(&["set", "-p", "-t", &pane, "@agent_since", "100"]);
    (key(srv, "a"), pane)
}

fn answer(key: &SessionKey, pane: &str, since: u64, keys: &[&str]) -> TmuxCmd {
    TmuxCmd::Answer {
        key: key.clone(),
        pane: pane.into(),
        since,
        keys: keys.iter().map(|k| k.to_string()).collect(),
    }
}

/// Waits until the pane shows exactly `want` (trimmed); `cat` echoes what was typed.
fn wait_screen(srv: &Srv, pane: &str, want: &str) {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let got = srv.out(&["capture-pane", "-p", "-t", pane]);
        if got == want {
            return;
        }
        assert!(Instant::now() < deadline, "screen {got:?} != {want:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn answer_types_into_the_asking_pane() {
    let srv = Srv::new("a", 80, 24);
    let (k, pane) = asking_cat(&srv);
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    send(&svc, answer(&k, &pane, 100, &["2"]));
    wait_screen(&srv, &pane, "2");
}

/// Review Focus #1. Commands run in order on the control connection, so once a later answer
/// to session "b" shows, the stale one to "a" has been dropped rather than delayed.
#[test]
fn answer_is_dropped_when_since_moved() {
    let srv = Srv::new("a", 80, 24);
    srv.start("b", 80, 24);
    let (k, pane) = asking_cat(&srv);
    srv.out(&["respawn-pane", "-k", "-t", "b", "cat"]);
    let (kb, marker) = (
        key(&srv, "b"),
        srv.out(&["display", "-p", "-t", "b", "#{pane_id}"]),
    );
    srv.out(&["set", "-p", "-t", &marker, "@agent_status", "asking"]);
    srv.out(&["set", "-p", "-t", &marker, "@agent_since", "7"]);
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    // A new prompt came up.
    srv.out(&["set", "-p", "-t", &pane, "@agent_since", "101"]);
    send(&svc, answer(&k, &pane, 100, &["2"]));
    send(&svc, answer(&kb, &marker, 7, &["1"]));
    wait_screen(&srv, &marker, "1");
    // Answered in the terminal: same since, no longer asking.
    srv.out(&["set", "-p", "-t", &pane, "@agent_since", "100"]);
    srv.out(&["set", "-p", "-t", &pane, "@agent_status", "working"]);
    send(&svc, answer(&k, &pane, 100, &["3"]));
    send(&svc, answer(&kb, &marker, 7, &["1"]));
    wait_screen(&srv, &marker, "11");
    assert_eq!(srv.out(&["capture-pane", "-p", "-t", &pane]), "");
}

/// Claude Code drops keys sent in one burst, so they go one at a time, `ANSWER_GAP` apart.
#[test]
fn answer_types_keys_in_order_with_gaps() {
    let srv = Srv::new("a", 80, 24);
    let (k, pane) = asking_cat(&srv);
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    let t = Instant::now();
    send(&svc, answer(&k, &pane, 100, &["1", "2", "3"]));
    wait_screen(&srv, &pane, "123");
    assert!(
        t.elapsed() >= Duration::from_millis(800),
        "{:?}",
        t.elapsed()
    );
}

/// Each guarded command answers in its own reply block; they must not shift the replies to
/// later commands (a poll paired with a key's empty reply would blank every session).
#[test]
fn answer_keeps_later_replies_paired() {
    let srv = Srv::new("a", 80, 24);
    let (k, pane) = asking_cat(&srv);
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    send(&svc, answer(&k, &pane, 100, &["1", "2"]));
    send(&svc, answer(&k, &pane, 99, &["3", "4"]));
    send(&svc, TmuxCmd::SelectWindow(k.clone(), "@999".into()));
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let e = svc.s.events.recv_timeout(left).expect("no Failed for @999");
        if let Some(v) = online(&e) {
            assert!(!v.sessions.is_empty(), "sessions blanked: {e:?}");
        }
        if matches!(e, TmuxEvent::Failed { .. }) {
            break;
        }
    }
    wait_screen(&srv, &pane, "12");
}

/// A pane that goes away mid-answer fails one key; tmux drops the rest of the group, so
/// their replies never come and must not be waited for (a later poll would pair with a
/// rename's empty reply and blank every session).
#[test]
fn answer_to_a_gone_pane_keeps_polls_paired() {
    let srv = Srv::new("a", 80, 24);
    srv.start("b", 80, 24);
    let (k, pane) = asking_cat(&srv);
    let kb = key(&srv, "b");
    let svc = svc(&srv);
    wait_online(&svc, 4, |v| v.sessions.len() == 2);
    send(&svc, answer(&k, &pane, 100, &["1", "Down", "Enter"]));
    // Killed in the gap after the first key: the next send-keys fails.
    wait_screen(&srv, &pane, "1");
    srv.out(&["kill-pane", "-t", &pane]);
    wait_for(&svc, 4, |e| matches!(e, TmuxEvent::Failed { .. }));
    send(&svc, TmuxCmd::Rename(kb.clone(), "c".into()));
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let e = svc.s.events.recv_timeout(left).expect("no poll listing c");
        if let Some(v) = online(&e) {
            assert!(!v.sessions.is_empty(), "sessions blanked: {e:?}");
            if v.sessions.iter().any(|s| s.key == kb && s.name == "c") {
                break;
            }
        }
    }
}

#[test]
fn answer_rejects_keys_off_the_whitelist() {
    let srv = Srv::new("a", 80, 24);
    let (k, pane) = asking_cat(&srv);
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    send(&svc, answer(&k, &pane, 100, &["rm -rf /"]));
    send(&svc, answer(&k, &pane, 100, &["2", "rm -rf /"]));
    send(&svc, answer(&k, &pane, 100, &["3"]));
    wait_screen(&srv, &pane, "3");
    while let Ok(e) = svc.s.events.try_recv() {
        assert!(!matches!(e, TmuxEvent::Failed { .. }), "{e:?}");
    }
}

#[test]
fn clear_status_unsets_every_agent_option() {
    let srv = Srv::new("a", 80, 24);
    let pane = srv.out(&["display", "-p", "-t", "a", "#{pane_id}"]);
    let opts = [
        "@agent_status",
        "@agent_task",
        "@agent_since",
        "@agent_last",
        "@agent_prompt",
        "@agent_tool",
        "@agent_desc",
        "@agent_q",
        "@agent_ask",
        "@agent_sid",
        "@agent_note",
    ];
    for o in opts {
        srv.out(&["set", "-p", "-t", &pane, o, "x"]);
    }
    let shown = || srv.out(&["show", "-p", "-t", &pane]);
    assert_eq!(shown().matches("@agent_").count(), 11, "{}", shown());
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    send(
        &svc,
        TmuxCmd::ClearStatus {
            key: key(&srv, "a"),
            pane: pane.clone(),
        },
    );
    let deadline = Instant::now() + Duration::from_secs(4);
    while shown().contains("@agent_") {
        assert!(Instant::now() < deadline, "left set: {}", shown());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A temp HOME for the private server's `run-shell`, with the notes script and one store file.
fn notes_home(srv: &Srv, with_script: bool) -> TempDir {
    let home = tempfile::tempdir().unwrap();
    let hooks = home.path().join(".claude/hooks");
    let store = home.path().join(".claude/plugins/store");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::create_dir_all(&store).unwrap();
    if with_script {
        std::fs::write(hooks.join("tmuxcanvas-notes.sh"), tc_hook::NOTES).unwrap();
    }
    let entry = r#"{
  "sessions": [
    {
      "id": "s-1",
      "tag": "Heads up",
      "view": {
        "line": "Hello"
      }
    }
  ]
}"#;
    std::fs::write(
        store.join("cc-plugin-you-should-know_builtin-x.json"),
        entry,
    )
    .unwrap();
    srv.out(&[
        "set-environment",
        "-g",
        "HOME",
        &home.path().display().to_string(),
    ]);
    home
}

#[test]
fn notes_script_marks_the_session() {
    let srv = Srv::new("a", 80, 24);
    let _home = notes_home(&srv, true);
    let pane = srv.out(&["display", "-p", "-t", "a", "#{pane_id}"]);
    srv.out(&["set", "-p", "-t", &pane, "@agent_sid", "s-1"]);
    let svc = svc(&srv);
    wait_online(&svc, 4, |_| true);
    let deadline = Instant::now() + Duration::from_secs(8);
    let note = || {
        let o = srv.tmux(&["show", "-qpv", "-t", &pane, "@agent_note"]);
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    while note() != "Heads up\u{241f}Hello" {
        assert!(Instant::now() < deadline, "no note set");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn missing_notes_script_is_silent() {
    let srv = Srv::new("a", 80, 24);
    srv.start("z", 80, 24);
    let _home = notes_home(&srv, false);
    let k = key(&srv, "z");
    let svc = svc(&srv);
    wait_online(&svc, 4, |v| v.sessions.len() == 2);
    std::thread::sleep(Duration::from_secs(4));
    send(&svc, TmuxCmd::Rename(k.clone(), "renamed".into()));
    // Any Failed seen while waiting fails the test too.
    wait_for(&svc, 4, |e| {
        assert!(!matches!(e, TmuxEvent::Failed { .. }), "{e:?}");
        online(e).is_some_and(|v| v.sessions.iter().any(|s| s.key == k && s.name == "renamed"))
    });
}
