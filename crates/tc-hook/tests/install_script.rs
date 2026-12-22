//! Runs the install scripts with `sh` under a temporary `HOME` (never the real one).

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use tc_hook::{
    CHECK_HOOK, LIST_DIRS, SCRIPT, config_dirs, hook_state, install_script, merge, read_settings,
    settings_text, write_settings,
};
use tc_types::HookState;

/// A `HOME` with `.claude/settings.json`, `.claude-account2/settings.json` and `.claude-empty/`.
fn home() -> tempfile::TempDir {
    let h = tempfile::tempdir().unwrap();
    for (dir, settings) in [
        (".claude", Some(r#"{"model":"a"}"#)),
        (".claude-account2", Some(r#"{"model":"b"}"#)),
        (".claude-empty", None),
    ] {
        fs::create_dir(h.path().join(dir)).unwrap();
        if let Some(s) = settings {
            fs::write(h.path().join(dir).join("settings.json"), s).unwrap();
        }
    }
    h
}

/// `sh -c script` with `stdin`; panics unless it exits 0. Returns stdout.
fn run(home: &Path, script: &str, stdin: &str) -> String {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(script)
        .env("HOME", home)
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
    let o = child.wait_with_output().unwrap();
    assert!(
        o.status.success(),
        "{script}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap()
}

/// Reads, merges and writes one dir's settings the way the host loop does.
fn install_settings(home: &Path, dir: &str) {
    let out = run(home, &read_settings(dir), "");
    let old = settings_text(&out).unwrap().to_string();
    let new = merge(&old).unwrap();
    run(
        home,
        &write_settings(dir, old.len(), new.len()),
        &(old + &new),
    );
}

#[test]
fn list_dirs_finds_accounts() {
    let h = home();
    let out = run(h.path(), LIST_DIRS, "");
    assert_eq!(config_dirs(&out), [".claude", ".claude-account2"]);
    // `.claude` is listed even when the dir doesn't exist yet
    let bare = tempfile::tempdir().unwrap();
    assert_eq!(config_dirs(&run(bare.path(), LIST_DIRS, "")), [".claude"]);
}

#[test]
fn write_settings_per_dir() {
    let h = home();
    let main = h.path().join(".claude/settings.json");
    let acct = h.path().join(".claude-account2/settings.json");
    install_settings(h.path(), ".claude-account2");
    assert_eq!(fs::read_to_string(&main).unwrap(), r#"{"model":"a"}"#);
    let merged = fs::read_to_string(&acct).unwrap();
    assert!(merged.contains(tc_hook::MARK), "{merged}");
    assert_eq!(
        fs::read_to_string(
            h.path()
                .join(".claude-account2/settings.json.tmuxcanvas-bak")
        )
        .unwrap(),
        r#"{"model":"b"}"#
    );
    assert!(
        !h.path()
            .join(".claude/settings.json.tmuxcanvas-bak")
            .exists()
    );
}

#[test]
fn check_reports_each_dir() {
    let h = home();
    assert_eq!(
        hook_state(&run(h.path(), CHECK_HOOK, "")),
        HookState::Missing
    );
    run(h.path(), &install_script(tc_hook::MARK), SCRIPT);
    install_settings(h.path(), ".claude");
    let out = run(h.path(), CHECK_HOOK, "");
    assert_eq!(out.lines().count(), 2, "{out}"); // `.claude-empty` has no settings.json
    assert_eq!(hook_state(&out), HookState::Outdated);
    install_settings(h.path(), ".claude-account2");
    assert_eq!(
        hook_state(&run(h.path(), CHECK_HOOK, "")),
        HookState::Current
    );
    // a dir `config_dirs` would drop is never installed into, so it must not count either
    let odd = h.path().join(".claude-x y");
    fs::create_dir(&odd).unwrap();
    fs::write(odd.join("settings.json"), "{}").unwrap();
    assert_eq!(
        hook_state(&run(h.path(), CHECK_HOOK, "")),
        HookState::Current
    );
}
