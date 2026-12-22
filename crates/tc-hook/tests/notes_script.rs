//! Runs the notes scanner against a private tmux server and a temp HOME (never the real ones).

use std::path::Path;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/tmuxcanvas-notes.sh");
static N: AtomicUsize = AtomicUsize::new(0);

struct Srv {
    name: String,
    socket: String,
    panes: Vec<String>,
    home: tempfile::TempDir,
}

impl Srv {
    /// Two panes, `s-1` and `s-2` (the id each one's `@agent_sid` holds).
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
        tm(&["split-window", "-d", "-t", "t"]);
        let panes: Vec<String> = tm(&["list-panes", "-a", "-F", "#{pane_id}"])
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(panes.len(), 2);
        for (p, sid) in panes.iter().zip(["s-1", "s-2"]) {
            tm(&["set", "-p", "-t", p, "@agent_sid", sid]);
        }
        Srv {
            socket: tm(&["display", "-p", "#{socket_path}"]),
            panes,
            name,
            home: tempfile::tempdir().unwrap(),
        }
    }

    fn note(&self, i: usize) -> String {
        let o = Command::new("tmux")
            .arg("-L")
            .arg(&self.name)
            .args(["show", "-qpv", "-t", &self.panes[i], "@agent_note"])
            .output()
            .unwrap();
        String::from_utf8(o.stdout).unwrap().trim_end().to_string()
    }

    /// Runs the scanner; it must print nothing and exit 0.
    fn run(&self) -> Output {
        let o = Command::new("sh")
            .arg(SCRIPT)
            .env("TMUX", format!("{},1,0", self.socket))
            .env("HOME", self.home.path())
            .current_dir(self.home.path())
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0));
        assert!(o.stdout.is_empty(), "stdout: {:?}", o.stdout);
        o
    }

    fn store_path(&self, dir: &str) -> std::path::PathBuf {
        let d = self.home.path().join(dir).join("plugins/store");
        std::fs::create_dir_all(&d).unwrap();
        d.join("cc-plugin-you-should-know_builtin-abc.json")
    }

    fn write(&self, dir: &str, text: &str) {
        std::fs::write(self.store_path(dir), text).unwrap();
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

/// A store entry; `line: Some` means a card is up. Every view carries a trap for naive parsers.
fn entry(id: &str, tag: Option<&str>, line: Option<&str>) -> Value {
    let mut e = json!({ "id": id, "seen": 3 });
    if let Some(t) = tag {
        e["tag"] = json!(t);
    }
    if let Some(l) = line {
        e["view"] = json!({
            "explanation": "x\n\"view\": {\n  \"line\": \"fake\"",
            "line": l,
        });
    }
    e
}

fn pretty(entries: Vec<Value>) -> String {
    serde_json::to_string_pretty(&json!({ "version": 1, "sessions": entries })).unwrap()
}

#[test]
fn notes_mark_the_matching_pane() {
    let srv = Srv::new();
    srv.write(
        ".claude",
        &pretty(vec![
            entry("s-1", Some("Heads up"), Some("Hello")),
            entry("s-2", Some("Heads up"), None),
        ]),
    );
    srv.run();
    assert_eq!(srv.note(0), "Heads up␟Hello");
    assert_eq!(srv.note(1), "");
}

#[test]
fn notes_read_every_account() {
    let srv = Srv::new();
    srv.write(
        ".claude-account2",
        &pretty(vec![entry("s-2", Some("You should know"), Some("Third"))]),
    );
    srv.run();
    assert_eq!(srv.note(1), "You should know␟Third");
}

#[test]
fn notes_clear_when_the_card_goes() {
    let srv = Srv::new();
    srv.write(
        ".claude",
        &pretty(vec![entry("s-1", Some("Heads up"), Some("Hello"))]),
    );
    srv.run();
    assert_eq!(srv.note(0), "Heads up␟Hello");
    srv.write(
        ".claude",
        &pretty(vec![entry("s-1", Some("Heads up"), None)]),
    );
    srv.run();
    assert_eq!(srv.note(0), "");
    srv.write(
        ".claude",
        &pretty(vec![entry("s-1", Some("Heads up"), Some("Hello"))]),
    );
    srv.run();
    std::fs::remove_file(srv.store_path(".claude")).unwrap();
    srv.run();
    assert_eq!(srv.note(0), "");
}

#[test]
fn notes_text_is_never_run() {
    let srv = Srv::new();
    let line = r#"A "q" C:\new — café #{pid} $(touch PWNED);"#;
    srv.write(
        ".claude",
        &pretty(vec![entry("s-1", Some("Heads up"), Some(line))]),
    );
    srv.run();
    assert_eq!(
        srv.note(0),
        format!("Heads up␟{}", line.strip_suffix(';').unwrap())
    );
    assert!(!Path::new(srv.home.path()).join("PWNED").exists());
}

#[test]
fn notes_ignore_unknown_formats() {
    let srv = Srv::new();
    let good = pretty(vec![entry("s-1", Some("Heads up"), Some("Hello"))]);
    let cut = good.find("\"line\"").unwrap() + 10;
    let cases = [
        serde_json::to_string(&serde_json::from_str::<Value>(&good).unwrap()).unwrap(),
        "{}".to_string(),
        good[..cut].to_string(),
        pretty(vec![entry("s-1", None, Some("Hello"))]),
    ];
    for text in cases {
        // A note from before the change must go too.
        srv.write(".claude", &good);
        srv.run();
        assert_eq!(srv.note(0), "Heads up␟Hello");
        srv.write(".claude", &text);
        srv.run();
        assert_eq!(srv.note(0), "", "{text}");
    }
}

#[test]
fn notes_never_land_on_another_session() {
    let srv = Srv::new();
    // Keys in another order: the card is s-2's, whatever comes first.
    let reordered = r#"{
  "sessions": [
    {
      "id": "s-1",
      "tag": "Heads up"
    },
    {
      "tag": "Heads up",
      "view": {
        "line": "Second"
      },
      "id": "s-2"
    }
  ]
}"#;
    srv.write(".claude", reordered);
    srv.run();
    assert_eq!(
        (srv.note(0), srv.note(1)),
        ("".into(), "Heads up␟Second".into())
    );
    // A file cut inside a card must not leak into the next account's file.
    let first = pretty(vec![entry("s-9", Some("Heads up"), Some("Cut"))]);
    let cut = first.find("\"line\"").unwrap() + 14;
    srv.write(".claude", &format!("{}\n", &first[..cut]));
    srv.write(
        ".claude-account2",
        &pretty(vec![entry("s-1", Some("Heads up"), None)]),
    );
    srv.run();
    assert_eq!((srv.note(0), srv.note(1)), ("".into(), "".into()));
}

#[test]
fn a_broken_notes_script_stays_silent() {
    // tmux shows a failed run-shell's exit code to the user.
    let home = tempfile::tempdir().unwrap();
    let hooks = home.path().join(".claude/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("tmuxcanvas-notes.sh"), "if then (").unwrap();
    let o = Command::new("sh")
        .args(["-c", tc_hook::RUN_NOTES])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0));
    assert!(o.stdout.is_empty() && o.stderr.is_empty(), "{o:?}");
}
