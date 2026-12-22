//! PTY tiles against a private local tmux server (`tmux -L tc-test-<pid>-<n>`), never the user's.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tc_term::text::screen_lines;
use tc_term::{Tile, TileEvent};
use tc_types::Spawn;

static N: AtomicUsize = AtomicUsize::new(0);

/// A private tmux server with one 80x24 session `$0` running a clean bash; killed on drop.
struct Server(String);

impl Server {
    fn start() -> Server {
        let name = format!(
            "tc-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        );
        let server = Server(name);
        let ok = server
            .tmux(&[
                "-f",
                "/dev/null",
                "new",
                "-d",
                "-x",
                "80",
                "-y",
                "24",
                "-s",
                "t",
                "bash --norc --noprofile",
            ])
            .status
            .success();
        assert!(ok, "tmux new failed");
        assert!(
            server
                .tmux(&["set", "-s", "set-clipboard", "on"])
                .status
                .success()
        );
        server
    }

    fn tmux(&self, args: &[&str]) -> std::process::Output {
        Command::new("tmux")
            .arg("-L")
            .arg(&self.0)
            .args(args)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .expect("run tmux")
    }

    fn attach_args(&self) -> Vec<String> {
        ["-L", &self.0, "attach", "-t", "$0", "-f", "ignore-size"]
            .map(String::from)
            .to_vec()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // tmux 3.7 leaves the socket file behind after kill-server; remove ours.
        let sock = self.tmux(&["display", "-p", "#{socket_path}"]);
        let _ = self.tmux(&["kill-server"]);
        let sock = String::from_utf8_lossy(&sock.stdout).trim().to_string();
        if sock.ends_with(&self.0) {
            let _ = std::fs::remove_file(sock);
        }
    }
}

fn term_env() -> Vec<(String, String)> {
    vec![("TERM".into(), "xterm-256color".into())]
}

type Events = Arc<Mutex<Vec<TileEvent>>>;

fn spawn(sp: &Spawn, cols: u16, rows: u16) -> (Tile, Events) {
    let events: Events = Arc::default();
    let ev = events.clone();
    let tile = Tile::spawn(
        sp,
        cols,
        rows,
        Arc::new(move |e| ev.lock().unwrap().push(e)),
    )
    .expect("spawn tile");
    (tile, events)
}

/// Polls `f` every 20 ms for up to 5 s.
fn within_5s(mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn screen_has(tile: &Tile, needle: &str) -> bool {
    screen_lines(&*tile.term.lock())
        .iter()
        .any(|l| l.contains(needle))
}

/// Waits for the tmux client to draw the bash prompt, so typed input isn't lost.
fn wait_prompt(tile: &Tile) {
    assert!(
        within_5s(|| screen_has(tile, "$")),
        "no prompt: {:?}",
        screen_lines(&*tile.term.lock())
    );
}

#[test]
fn tile_attaches_and_echoes() {
    let srv = Server::start();
    let sp = Spawn {
        program: "tmux".into(),
        args: srv.attach_args(),
        env: term_env(),
    };
    // The tile PTY is the window plus one status row: with no other client attached, tmux
    // sizes the window from this client even with `ignore-size`.
    let (tile, _) = spawn(&sp, 80, 25);
    wait_prompt(&tile);
    tile.write(b"echo hi-$((40+2))\r".to_vec());
    assert!(
        within_5s(|| screen_has(&tile, "hi-42")),
        "{:?}",
        screen_lines(&*tile.term.lock())
    );
    let out = srv.tmux(&[
        "display",
        "-p",
        "-t",
        "$0",
        "#{window_width}x#{window_height}",
    ]);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "80x24");
    tile.shutdown();
}

#[test]
fn tile_attaches_with_tmux_env_set() {
    let srv = Server::start();
    let mut args: Vec<String> = ["-u", "TMUX", "-u", "TMUX_PANE", "tmux"]
        .map(String::from)
        .to_vec();
    args.extend(srv.attach_args());
    let mut env = term_env();
    env.push(("TMUX".into(), "/tmp/fake,1,0".into()));
    let sp = Spawn {
        program: "env".into(),
        args,
        env,
    };
    let (tile, _) = spawn(&sp, 80, 24);
    wait_prompt(&tile);
    tile.write(b"echo hi-$((40+2))\r".to_vec());
    assert!(
        within_5s(|| screen_has(&tile, "hi-42")),
        "{:?}",
        screen_lines(&*tile.term.lock())
    );
    tile.shutdown();
}

#[test]
fn osc52_reaches_clipboard_event() {
    let srv = Server::start();
    let sp = Spawn {
        program: "tmux".into(),
        args: srv.attach_args(),
        env: term_env(),
    };
    let (tile, events) = spawn(&sp, 80, 24);
    wait_prompt(&tile);
    tile.write(b"printf '\\033]52;c;aGVsbG8=\\a'\r".to_vec());
    let want = TileEvent::Clipboard("hello".into());
    assert!(
        within_5s(|| events.lock().unwrap().contains(&want)),
        "{:?}",
        events.lock().unwrap()
    );
    tile.shutdown();
}

/// Runs bash directly, not through tmux: tmux answers a pane's DA query itself, so only a
/// direct child proves our `PtyWrite` replies reach the PTY.
#[test]
fn device_attribute_replies_reach_pty() {
    let args = [
        "--norc",
        "--noprofile",
        "-c",
        // Echo off before the query, or the tty may echo the reply onto the `got-` line.
        "stty -echo; printf '\\033[c'; read -t 2 -d c r; echo got-${#r}",
    ];
    let sp = Spawn {
        program: "bash".into(),
        args: args.map(String::from).to_vec(),
        env: term_env(),
    };
    let (tile, _) = spawn(&sp, 80, 24);
    let got = || {
        screen_lines(&*tile.term.lock())
            .iter()
            .filter_map(|l| l.trim().strip_prefix("got-")?.parse::<usize>().ok())
            .next()
    };
    assert!(
        within_5s(|| got().is_some()),
        "{:?}",
        screen_lines(&*tile.term.lock())
    );
    assert!(got().unwrap() > 0, "empty DA reply");
    tile.shutdown();
}

/// Quitting stops every tile first, then joins them: `stop` is safe to repeat and leaves
/// `shutdown` quick.
#[test]
fn stop_then_shutdown_returns() {
    let sp = Spawn {
        program: "sleep".into(),
        args: vec!["30".into()],
        env: term_env(),
    };
    let tiles: Vec<Tile> = (0..2).map(|_| spawn(&sp, 80, 24).0).collect();
    let t = Instant::now();
    for tile in &tiles {
        tile.stop();
        tile.stop();
    }
    for tile in tiles {
        tile.shutdown();
    }
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
}
