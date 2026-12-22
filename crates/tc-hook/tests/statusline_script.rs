//! Runs the statusLine wrapper against a private tmux server (never the user's default one).

use std::io::Write;
use std::process::{Command, Output, Stdio};

use std::sync::atomic::{AtomicUsize, Ordering};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/tmuxcanvas-statusline.sh"
);
static N: AtomicUsize = AtomicUsize::new(0);

struct Srv {
    name: String,
    socket: String,
}

impl Srv {
    fn new() -> Srv {
        let name = format!(
            "tc-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        );
        let tm = |args: &[&str]| {
            let o = Command::new("tmux")
                .arg("-L")
                .arg(&name)
                .args(args)
                .output()
                .unwrap();
            assert!(
                o.status.success(),
                "tmux {args:?}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
            String::from_utf8(o.stdout).unwrap().trim().to_string()
        };
        tm(&["-f", "/dev/null", "new", "-d", "-s", "t"]);
        Srv {
            socket: tm(&["display", "-p", "#{socket_path}"]),
            name,
        }
    }

    fn tmux(&self, args: &[&str]) -> String {
        let o = Command::new("tmux")
            .arg("-L")
            .arg(&self.name)
            .args(args)
            .output()
            .unwrap();
        String::from_utf8(o.stdout)
            .unwrap()
            .trim_end_matches('\n')
            .to_string()
    }
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .arg("-L")
            .arg(&self.name)
            .arg("kill-server")
            .output();
        let _ = std::fs::remove_file(&self.socket); // kill-server leaves the socket file behind
    }
}

fn exec(mut cmd: Command, stdin: &str) -> Output {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// Runs the wrapper with `args`; `cfg` is CLAUDE_CONFIG_DIR (None: unset); `tmux` sets TMUX.
fn run(srv: &Srv, tmux: bool, cfg: Option<&str>, args: &[&str], stdin: &str) -> Output {
    let mut c = Command::new("sh");
    c.arg(SCRIPT).args(args).env_remove("CLAUDE_CONFIG_DIR");
    if let Some(cfg) = cfg {
        c.env("CLAUDE_CONFIG_DIR", cfg);
    }
    if tmux {
        c.env("TMUX", format!("{},1,0", srv.socket));
    } else {
        c.env_remove("TMUX");
    }
    exec(c, stdin)
}

fn usage(srv: &Srv) -> String {
    srv.tmux(&["show", "-gqv", "@tc_usage"])
}

fn matches(re: &str, s: &str) -> bool {
    let o = exec(
        {
            let mut c = Command::new("grep");
            c.arg("-Eq").arg(re);
            c
        },
        s,
    );
    o.status.success()
}

const BOTH: &str = r#"{"rate_limits":{"five_hour":{"used_percentage":42.5,"resets_at":1800000000},"seven_day":{"resets_at":1800500000,"used_percentage":67}}}"#;
const FIVE: &str = r#"{"model":{"id":"x"},"rate_limits":{"five_hour":{"used_percentage":42.5,"resets_at":1800000000}},"workspace":{"current_dir":"/a"}}"#;

#[test]
fn wrapper_records_usage_and_passes_through() {
    let srv = Srv::new();
    let o = run(&srv, true, None, &["--tee"], BOTH);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&o.stdout), format!("{BOTH}\n"));
    let u = usage(&srv);
    assert!(
        matches(r"^claude:42\.5:1800000000:67:1800500000:[0-9]+$", &u),
        "{u}"
    );
}

#[test]
fn wrapper_without_rate_limits_writes_nothing() {
    let srv = Srv::new();
    let j = r#"{"model":{"id":"x"}}"#;
    let o = run(&srv, true, None, &["--tee"], j);
    assert_eq!(String::from_utf8_lossy(&o.stdout), format!("{j}\n"));
    assert_eq!(usage(&srv), "");
}

#[test]
fn wrapper_replaces_own_entry_keeps_others() {
    let srv = Srv::new();
    srv.tmux(&["set", "-g", "@tc_usage", "account2:1:2:3:4:5"]);
    run(&srv, true, Some("/h/.claude"), &["--tee"], BOTH);
    run(&srv, true, Some("/h/.claude-account2"), &["--tee"], FIVE);
    run(&srv, true, Some("/h/.claude"), &["--tee"], BOTH);
    let u = usage(&srv);
    let e: Vec<&str> = u.split(' ').collect();
    assert_eq!(e.len(), 2, "{u}");
    assert_eq!(
        e.iter().filter(|x| x.starts_with("claude:")).count(),
        1,
        "{u}"
    );
    let a2: Vec<&&str> = e.iter().filter(|x| x.starts_with("account2:")).collect();
    assert_eq!(a2.len(), 1, "{u}");
    assert!(
        matches(r"^account2:42\.5:1800000000:::[0-9]+$", a2[0]),
        "{u}"
    );
}

#[test]
fn missing_week_leaves_fields_empty() {
    let srv = Srv::new();
    run(&srv, true, None, &["--tee"], FIVE);
    let u = usage(&srv);
    assert!(matches(r"^claude:42\.5:1800000000:::[0-9]+$", &u), "{u}");
}

#[test]
fn wrapper_outside_tmux_only_passes_through() {
    let srv = Srv::new();
    let o = run(&srv, false, None, &["--tee"], BOTH);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&o.stdout), format!("{BOTH}\n"));
    assert_eq!(usage(&srv), "");
}

#[test]
fn wrapper_without_command_prints_nothing() {
    let srv = Srv::new();
    let o = run(&srv, true, None, &[], BOTH);
    assert!(o.stdout.is_empty());
    assert_eq!(o.status.code(), Some(0));
    assert!(!usage(&srv).is_empty()); // still records
}

/// Runs `tc_hook::wrap_command(orig)` the way Claude Code would, with `shell -c`, the wrapper
/// path pointed at the asset; `prefix` runs first in the same shell.
fn run_merged(shell: &str, prefix: &str, orig: &str, stdin: &str) -> Output {
    let merged = tc_hook::wrap_command(orig).replace(
        "$HOME/.claude/hooks/tmuxcanvas-statusline.sh",
        &format!("sh {SCRIPT}"), // the asset may not be executable
    );
    exec(
        {
            let mut c = Command::new(shell);
            c.arg("-c")
                .arg(format!("{prefix}{merged}"))
                .env("HOME", "/x")
                .env_remove("TMUX");
            c
        },
        stdin,
    )
}

#[test]
fn wrapper_passes_through_exit_status() {
    let o = run_merged("sh", "", "cat >/dev/null; exit 3", BOTH);
    assert_eq!(o.status.code(), Some(3));
}

#[test]
fn wrapped_command_with_quotes_runs_unchanged() {
    let o = run_merged(
        "sh",
        "",
        r#"printf '%s|' "$HOME" 'a b'; cat >/dev/null # note"#,
        "{}",
    );
    assert_eq!(String::from_utf8_lossy(&o.stdout), "/x|a b|");
}

#[test]
fn wrapped_command_runs_in_the_callers_shell() {
    // A shell-local (unexported) variable is only visible if the user's command still runs
    // in the shell Claude Code started, not in a fresh `sh`.
    let o = run_merged("bash", "V=local; ", r#"echo "$V"; wc -c"#, "{}");
    assert_eq!(String::from_utf8_lossy(&o.stdout), "local\n3\n");
}

#[test]
fn account_names() {
    let srv = Srv::new();
    for (dir, name) in [
        ("", "claude"),
        ("/h/.claude", "claude"),
        ("/h/.claude-account2", "account2"),
        ("/h/work", "work"),
        ("/h/.claude-", "claude"),
    ] {
        srv.tmux(&["set", "-gu", "@tc_usage"]);
        run(&srv, true, Some(dir), &[], BOTH);
        let u = usage(&srv);
        assert!(u.starts_with(&format!("{name}:42.5:")), "{dir:?} -> {u}");
    }
}
