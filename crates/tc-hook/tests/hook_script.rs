//! Runs the hook script against a private tmux server (never the user's default one).

use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/tmuxcanvas-status.sh");
static N: AtomicUsize = AtomicUsize::new(0);

struct Srv {
    name: String,
    socket: String,
    pane: String,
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
            pane: tm(&["display", "-p", "#{pane_id}"]),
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

    fn opt(&self, name: &str) -> String {
        self.tmux(&["show", "-qpv", "-t", &self.pane, name])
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

fn script(status: &str) -> Command {
    let mut c = Command::new("sh");
    c.arg(SCRIPT).arg(status);
    c
}

fn run(srv: &Srv, status: &str, stdin: &str) -> i32 {
    run_env(srv, status, stdin, &[])
}

fn run_env(srv: &Srv, status: &str, stdin: &str, env: &[(&str, &str)]) -> i32 {
    let mut c = script(status);
    c.env("TMUX", format!("{},1,0", srv.socket))
        .env("TMUX_PANE", &srv.pane)
        .env_remove("CLAUDE_CODE_MESSAGING_SOCKET")
        .envs(env.iter().copied());
    let o = exec(c, stdin);
    assert!(
        o.stdout.is_empty(),
        "hook printed to stdout: {:?}",
        o.stdout
    );
    o.status.code().unwrap()
}

#[test]
fn prompt_sets_working_and_task() {
    let srv = Srv::new();
    assert_eq!(
        run(
            &srv,
            "working",
            r#"{"session_id":"x","prompt":"fix the \"tests\"\nplease"}"#
        ),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "working");
    assert_eq!(srv.opt("@agent_task"), r#"fix the "tests" please"#);
    assert!(!srv.opt("@agent_since").is_empty());
    // a long multi-line command is squeezed onto one line and cut to 480 bytes (the app shows
    // 120 chars; bytes, because `cut -c` counts bytes on older GNU coreutils anyway)
    let long = "a\\tb   c\n".to_string() + &"x".repeat(600);
    let payload = format!("{{\"tool_input\": {{\"command\": \"{long}\"}}}}");
    assert_eq!(run(&srv, "running", &payload), 0);
    let task = srv.opt("@agent_task");
    assert!(task.starts_with("a b c x"), "{task:?}");
    assert_eq!(task.len(), 480);
    // no field found: the previous task stays
    assert_eq!(run(&srv, "done", r#"{"stop_hook_active":false}"#), 0);
    assert_eq!(srv.opt("@agent_task"), task);
    assert_eq!(srv.opt("@agent_status"), "done");
}

fn notification(kind: &str, message: &str) -> String {
    format!(
        r#"{{"session_id":"x","hook_event_name":"Notification","message":"{message}","notification_type":"{kind}"}}"#
    )
}

#[test]
fn asked_question_survives_the_permission_notification() {
    // Claude Code fires PreToolUse(AskUserQuestion) with the question, then a generic
    // permission_prompt Notification; the card and toast must keep showing the question.
    let srv = Srv::new();
    let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which database should we use?","header":"DB","options":[{"label":"Postgres","description":"x"}],"multiSelect":false}]}}"#;
    assert_eq!(run(&srv, "asking", ask), 0);
    assert_eq!(srv.opt("@agent_task"), "Which database should we use?");
    let n = notification("permission_prompt", "Claude needs your permission");
    assert_eq!(run(&srv, "asking", &n), 0);
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(srv.opt("@agent_task"), "Which database should we use?");
}

#[test]
fn bash_permission_names_the_command() {
    let srv = Srv::new();
    let bash = r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"cargo test"}}"#;
    assert_eq!(run(&srv, "running", bash), 0);
    let n = notification(
        "permission_prompt",
        "Claude needs your permission to use Bash",
    );
    assert_eq!(run(&srv, "asking", &n), 0);
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(srv.opt("@agent_task"), "Bash: cargo test");
}

#[test]
fn pre_tool_use_edit_records_the_file() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", r#"{"prompt":"refactor"}"#), 0);
    let edit = r#"{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"/p/src/main.rs"}}"#;
    assert_eq!(run(&srv, "running", edit), 0);
    assert_eq!(srv.opt("@agent_task"), "Edit: /p/src/main.rs");
    assert_eq!(srv.opt("@agent_status"), "working"); // only Bash means "running"
    // a tool without a known detail field shows just its name
    let task = r#"{"hook_event_name":"PreToolUse","tool_name":"Task","tool_input":{"prompt":"x"}}"#;
    assert_eq!(run(&srv, "running", task), 0);
    assert_eq!(srv.opt("@agent_task"), "Task");
}

#[test]
fn permission_prompt_keeps_the_tool_detail() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", r#"{"prompt":"write it"}"#), 0);
    let write = r#"{"hook_event_name":"PreToolUse","tool_name":"Write","tool_input":{"file_path":"/p/a b.txt","content":"x"}}"#;
    assert_eq!(run(&srv, "running", write), 0);
    let n = notification(
        "permission_prompt",
        "Claude needs your permission to use Write",
    );
    assert_eq!(run(&srv, "asking", &n), 0);
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(srv.opt("@agent_task"), "Write: /p/a b.txt");
}

#[test]
fn user_prompt_submit_sets_task() {
    let srv = Srv::new();
    let p = r#"{"hook_event_name":"UserPromptSubmit","prompt":"say \"hi\"\nthen\r\nopen C:\\tmp\\new"}"#;
    assert_eq!(run(&srv, "working", p), 0);
    let task = srv.opt("@agent_task");
    assert_eq!(task, r#"say "hi" then open C:\tmp\new"#);
    assert!(!task.contains('\n'), "{task:?}");
}

#[test]
fn other_permission_uses_the_message() {
    // A permission prompt no PreToolUse hook described leaves an unrelated task behind.
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", r#"{"prompt":"refactor"}"#), 0);
    let n = notification(
        "permission_prompt",
        "Claude needs your permission to use Edit",
    );
    assert_eq!(run(&srv, "asking", &n), 0);
    assert_eq!(
        srv.opt("@agent_task"),
        "Claude needs your permission to use Edit"
    );
}

/// Esc mid-turn sends no Stop: Claude's idle notice a minute later ends the turn as Done, with
/// the prompt as its task. Settings from version 5 or older still send it as "waiting".
#[test]
fn an_idle_notice_ends_an_interrupted_turn() {
    for status in ["done", "waiting"] {
        let srv = Srv::new();
        let prompt = r#"{"hook_event_name":"UserPromptSubmit","prompt":"write the README"}"#;
        assert_eq!(run(&srv, "working", prompt), 0);
        let bash = r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"sleep 99"}}"#;
        assert_eq!(run(&srv, "running", bash), 0);
        let n = notification("idle_prompt", "Claude is waiting for your input");
        assert_eq!(run(&srv, status, &n), 0);
        assert_eq!(srv.opt("@agent_status"), "done", "{status}");
        assert_eq!(srv.opt("@agent_task"), "write the README", "{status}");
    }
}

/// After a finished turn the idle notice changes nothing; a pending question stays Asking.
#[test]
fn an_idle_notice_after_done_or_asking_changes_nothing() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", r#"{"prompt":"write the README"}"#), 0);
    assert_eq!(run(&srv, "done", r#"{"hook_event_name":"Stop"}"#), 0);
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_since", "1"]);
    let n = notification("idle_prompt", "Claude is waiting for your input");
    assert_eq!(run(&srv, "done", &n), 0);
    assert_eq!(srv.opt("@agent_status"), "done");
    assert_eq!(srv.opt("@agent_task"), "write the README");
    assert_eq!(srv.opt("@agent_since"), "1");
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_status", "asking"]);
    assert_eq!(run(&srv, "done", &n), 0);
    assert_eq!(srv.opt("@agent_status"), "asking");
}

#[test]
fn background_task_notification_shows_its_summary() {
    // A finished background command reaches Claude as a synthetic prompt full of XML.
    let srv = Srv::new();
    let p = r#"{"hook_event_name":"UserPromptSubmit","prompt":"<task-notification>\n<task-id>baxzkf9fg</task-id>\n<tool-use-id>toolu_01PEHFHg4VtjKSrPzu1vLoXj</tool-use-id>\n<output-file>/tmp/claude-1000/x/tasks/baxzkf9fg.output</output-file>\n<status>completed</status>\n<summary>Background command \"Sleep 30 seconds\" completed (exit code 0)</summary>\n</task-notification>\nRead the output file to retrieve the result."}"#;
    assert_eq!(run(&srv, "working", p), 0);
    assert_eq!(
        srv.opt("@agent_task"),
        r#"Background command "Sleep 30 seconds" completed (exit code 0)"#
    );
    let bare = r#"{"prompt":"<task-notification>\n<task-id>x</task-id>\n</task-notification>"}"#;
    assert_eq!(run(&srv, "working", bare), 0);
    assert_eq!(srv.opt("@agent_task"), "Background task finished");
}

#[test]
fn since_changes_only_on_status_change() {
    let srv = Srv::new();
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_status", "working"]);
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_since", "1"]);
    assert_eq!(run(&srv, "working", "{}"), 0);
    assert_eq!(srv.opt("@agent_since"), "1");
    assert_eq!(run(&srv, "asking", "{}"), 0);
    assert_ne!(srv.opt("@agent_since"), "1");
    assert_eq!(srv.opt("@agent_status"), "asking");
}

#[test]
fn an_idle_notice_after_clear_stays_quiet() {
    let srv = Srv::new();
    let clear = r#"{"hook_event_name":"SessionStart","source":"clear"}"#;
    assert_eq!(run(&srv, "working", clear), 0);
    let idle = notification("idle_prompt", "Claude is waiting for your input");
    assert_eq!(run(&srv, "done", &idle), 0);
    assert_eq!(srv.opt("@agent_status"), "", "nothing pending after /clear");
    assert_eq!(srv.opt("@agent_task"), "");
}

#[test]
fn a_new_resumed_or_cleared_session_is_idle_not_working() {
    for source in ["startup", "resume", "clear"] {
        let srv = Srv::new();
        assert_eq!(run(&srv, "working", r#"{"prompt":"old turn"}"#), 0);
        let start = format!(r#"{{"hook_event_name":"SessionStart","source":"{source}"}}"#);
        assert_eq!(run(&srv, "working", &start), 0);
        // Claude sits at an empty prompt: nothing to report until the first turn.
        assert_eq!(srv.opt("@agent_status"), "", "{source}");
        assert_eq!(srv.opt("@agent_task"), "", "{source}");
    }
    // Auto-compact restarts the session mid-turn: still working.
    let srv = Srv::new();
    let compact = r#"{"hook_event_name":"SessionStart","source":"compact"}"#;
    assert_eq!(run(&srv, "working", compact), 0);
    assert_eq!(srv.opt("@agent_status"), "working");
}

#[test]
fn clear_unsets_everything() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", r#"{"prompt":"hi"}"#), 0);
    assert_eq!(srv.opt("@agent_status"), "working");
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_last", "old reply"]);
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_q", "0␟Q?␟A"]);
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_desc", "d"]);
    assert_eq!(run(&srv, "clear", "{}"), 0);
    for o in [
        "@agent_status",
        "@agent_task",
        "@agent_since",
        "@agent_last",
        "@agent_q",
        "@agent_desc",
    ] {
        assert_eq!(srv.opt(o), "", "{o}");
    }
}

/// One assistant line of a Claude Code 2.1.345 transcript; `content` is the raw JSON array.
fn assistant_line(id: &str, content: &str) -> String {
    format!(
        r#"{{"parentUuid":"p-{id}","isSidechain":false,"message":{{"model":"claude-sonnet-5-5","id":"{id}","type":"message","role":"assistant","content":{content},"stop_reason":"end_turn"}},"type":"assistant","uuid":"u-{id}"}}"#
    )
}

/// Writes a transcript of `lines` and returns the dir (kept alive) and a Stop payload for it.
fn transcript(lines: &[String]) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let payload = format!(
        r#"{{"session_id":"x","transcript_path":"{}","hook_event_name":"Stop","stop_hook_active":false}}"#,
        path.display()
    );
    (dir, payload)
}

fn text_block(text_json: &str) -> String {
    format!(r#"[{{"type":"text","text":"{text_json}"}}]"#)
}

#[test]
fn stop_records_the_last_reply() {
    let srv = Srv::new();
    let user = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"is it done?"}]}}"#;
    let (_d, payload) = transcript(&[
        assistant_line("msg_0", &text_block("Starting the sleep now.")),
        user.to_string(),
        assistant_line(
            "msg_1",
            &text_block("The 30-second Python sleep finished with exit code 0."),
        ),
    ]);
    assert_eq!(run(&srv, "done", &payload), 0);
    assert_eq!(srv.opt("@agent_status"), "done");
    assert_eq!(
        srv.opt("@agent_last"),
        "The 30-second Python sleep finished with exit code 0."
    );
}

#[test]
fn reply_skips_tool_only_turns_and_is_cut() {
    let srv = Srv::new();
    let long = "word ".repeat(1000); // 5000 chars
    let tool = r#"[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"ls"}}]"#;
    let (_d, payload) = transcript(&[
        assistant_line("msg_1", &text_block(&long)),
        assistant_line("msg_2", tool),
    ]);
    assert_eq!(run(&srv, "done", &payload), 0);
    let last = srv.opt("@agent_last");
    assert_eq!(last, long[..2400].trim_end()); // cut at 2400 bytes, no trailing space
}

#[test]
fn reply_is_one_line_without_tabs() {
    let srv = Srv::new();
    let (_d, payload) = transcript(&[assistant_line(
        "msg_1",
        &text_block(r#"line one\nline\ttwo \"quoted\" é"#),
    )]);
    assert_eq!(run(&srv, "done", &payload), 0);
    let last = srv.opt("@agent_last");
    assert_eq!(last, r#"line one line two "quoted" é"#);
    assert!(!last.contains('\t') && !last.contains('\n'), "{last:?}");
}

#[test]
fn prompt_clears_the_last_reply() {
    let srv = Srv::new();
    let (_d, payload) = transcript(&[assistant_line("msg_1", &text_block("All done."))]);
    assert_eq!(run(&srv, "done", &payload), 0);
    assert_eq!(srv.opt("@agent_last"), "All done.");
    assert_eq!(
        run(
            &srv,
            "working",
            r#"{"hook_event_name":"UserPromptSubmit","prompt":"next"}"#
        ),
        0
    );
    assert_eq!(srv.opt("@agent_last"), "");
    assert_eq!(srv.opt("@agent_task"), "next");
}

fn user_prompt(text: &str) -> String {
    format!(r#"{{"type":"user","message":{{"role":"user","content":"{text}"}},"uuid":"u"}}"#)
}

fn tool_result() -> String {
    r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_1","type":"tool_result","content":"ok"}]}}"#.into()
}

fn tool_use() -> String {
    assistant_line(
        "msg_t",
        r#"[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"make"}}]"#,
    )
}

/// `payload` with its `hook_event_name` replaced by `event` (and extra fields appended).
fn event(payload: &str, event: &str, extra: &str) -> String {
    payload.replace(
        r#""hook_event_name":"Stop""#,
        &format!(r#""hook_event_name":"{event}"{extra}"#),
    )
}

#[test]
fn detail_is_this_turns_latest_text() {
    let srv = Srv::new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    let write = |lines: &[String]| std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let stop = format!(
        r#"{{"transcript_path":"{}","hook_event_name":"Stop"}}"#,
        path.display()
    );
    // A new turn that so far only called a tool: the previous turn's reply is not this turn's.
    let mut lines = vec![
        assistant_line("msg_0", &text_block("Old reply.")),
        user_prompt("build it"),
        tool_use(),
    ];
    write(&lines);
    assert_eq!(run(&srv, "running", &event(&stop, "PreToolUse", "")), 0);
    assert_eq!(srv.opt("@agent_last"), "");
    // Claude says something, then a tool result arrives: still the same turn.
    lines.push(tool_result());
    lines.push(assistant_line("msg_1", &text_block("Building now.")));
    lines.push(tool_use());
    lines.push(tool_result());
    write(&lines);
    assert_eq!(run(&srv, "working", &event(&stop, "PostToolUse", "")), 0);
    assert_eq!(srv.opt("@agent_last"), "Building now.");
}

#[test]
fn oversized_questions_are_dropped() {
    let srv = Srv::new();
    let opts: Vec<String> = (0..60)
        .map(|n| format!(r#"{{"label":"A fairly long option label number {n:03}"}}"#))
        .collect();
    let ask = format!(
        r#"{{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{{"questions":[{{"question":"Which one?","options":[{}]}}]}}}}"#,
        opts.join(",")
    );
    assert_eq!(run(&srv, "asking", &ask), 0);
    assert_eq!(srv.opt("@agent_q"), "");
    assert_eq!(srv.opt("@agent_task"), "Which one?");
}

#[test]
fn question_detail_lists_its_options() {
    let srv = Srv::new();
    let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which toppings?","header":"Toppings","multiSelect":true,"options":[{"label":"Mushroom","description":"Earthy"},{"label":"Pine \"apple\"","description":"Sweet"},{"label":"Olives","description":"Salty"}]}]}}"#;
    assert_eq!(run(&srv, "asking", ask), 0);
    assert_eq!(srv.opt("@agent_task"), "Which toppings?");
    let opts = r#"Mushroom · Pine "apple" · Olives"#;
    assert_eq!(srv.opt("@agent_last"), opts);
    // the permission Notification that follows keeps both
    let n = notification("permission_prompt", "Claude needs your permission");
    assert_eq!(run(&srv, "asking", &n), 0);
    assert_eq!(srv.opt("@agent_last"), opts);
}

#[test]
fn idle_notification_refreshes_the_reply() {
    // Stop may run before Claude Code writes the turn's final text; the idle Notification
    // (about a minute later) reads it again.
    let srv = Srv::new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    let mut lines = vec![
        user_prompt("test it"),
        assistant_line("msg_1", &text_block("Let me run the tests.")),
    ];
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let tp = path.display();
    assert_eq!(
        run(
            &srv,
            "done",
            &format!(r#"{{"transcript_path":"{tp}","hook_event_name":"Stop"}}"#)
        ),
        0
    );
    assert_eq!(srv.opt("@agent_last"), "Let me run the tests.");
    lines.push(assistant_line("msg_2", &text_block("All 12 tests pass.")));
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let idle = format!(
        r#"{{"transcript_path":"{tp}","hook_event_name":"Notification","notification_type":"idle_prompt","message":"Claude is waiting for your input"}}"#
    );
    assert_eq!(run(&srv, "done", &idle), 0);
    assert_eq!(srv.opt("@agent_last"), "All 12 tests pass.");
    assert_eq!(srv.opt("@agent_status"), "done");
}

#[test]
fn reply_unescapes_backslashes_and_controls() {
    let srv = Srv::new();
    let (_d, payload) = transcript(&[assistant_line(
        "msg_1",
        &text_block(r#"Saved to C:\\new\\temp;\u0007 done \\\"x\\\" a/b"#),
    )]);
    assert_eq!(run(&srv, "done", &payload), 0);
    assert_eq!(
        srv.opt("@agent_last"),
        r#"Saved to C:\new\temp; done \"x\" a/b"#
    );
}

#[test]
fn a_cut_never_ends_in_a_command_separator() {
    // tmux splits an argument ending in ';' into two commands: the stored text must not.
    let srv = Srv::new();
    let text = format!("{};tail", "a".repeat(2399));
    let (_d, payload) = transcript(&[assistant_line("msg_1", &text_block(&text))]);
    assert_eq!(run(&srv, "done", &payload), 0);
    assert_eq!(srv.opt("@agent_last"), "a".repeat(2399));
}

#[test]
fn stop_shows_the_turns_prompt_as_task() {
    // After an answered question the task must not stay on the question.
    let srv = Srv::new();
    let prompt = r#"{"hook_event_name":"UserPromptSubmit","prompt":"ask me a question"}"#;
    assert_eq!(run(&srv, "working", prompt), 0);
    let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which season?","options":[{"label":"Spring"}]}]}}"#;
    assert_eq!(run(&srv, "asking", ask), 0);
    assert_eq!(srv.opt("@agent_task"), "Which season?");
    let (_d, stop) = transcript(&[
        user_prompt("ask me a question"),
        assistant_line("msg_1", &text_block("You picked Spring.")),
    ]);
    assert_eq!(run(&srv, "done", &stop), 0);
    assert_eq!(srv.opt("@agent_task"), "ask me a question");
    assert_eq!(srv.opt("@agent_last"), "You picked Spring.");
    assert_eq!(run(&srv, "clear", "{}"), 0);
    assert_eq!(srv.opt("@agent_prompt"), "");
}

#[test]
fn stop_rereads_the_transcript_shortly_after() {
    // Claude Code may run Stop before it writes the turn's final text (seen live 2026-12-11).
    let srv = Srv::new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    let mut lines = vec![user_prompt("ask me a question"), tool_use(), tool_result()];
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let stop = format!(
        r#"{{"transcript_path":"{}","hook_event_name":"Stop"}}"#,
        path.display()
    );
    assert_eq!(run(&srv, "done", &stop), 0);
    assert_eq!(srv.opt("@agent_last"), "");
    lines.push(assistant_line("msg_1", &text_block("You picked Spring.")));
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while srv.opt("@agent_last").is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(srv.opt("@agent_last"), "You picked Spring.");
}

#[test]
fn late_reread_never_overwrites_a_new_turn() {
    let srv = Srv::new();
    let (_d, stop) = transcript(&[user_prompt("hi"), tool_use(), tool_result()]);
    assert_eq!(run(&srv, "done", &stop), 0);
    let next = r#"{"hook_event_name":"UserPromptSubmit","prompt":"next"}"#;
    assert_eq!(run(&srv, "working", next), 0);
    // the transcript now has a reply, but it belongs to the finished turn
    let tp = stop.split('"').nth(7).unwrap().to_string(); // the transcript_path value
    let mut f = std::fs::OpenOptions::new().append(true).open(&tp).unwrap();
    use std::io::Write as _;
    writeln!(f, "{}", assistant_line("msg_1", &text_block("Old."))).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert_eq!(srv.opt("@agent_last"), "");
    assert_eq!(srv.opt("@agent_status"), "working");
}

#[test]
fn reply_drops_markdown_emphasis() {
    let srv = Srv::new();
    let (_d, payload) = transcript(&[assistant_line(
        "msg_1",
        &text_block("You picked **Spring**, run `make` now."),
    )]);
    assert_eq!(run(&srv, "done", &payload), 0);
    assert_eq!(srv.opt("@agent_last"), "You picked Spring, run make now.");
}

#[test]
fn missing_transcript_is_harmless() {
    let srv = Srv::new();
    let dir = tempfile::tempdir().unwrap();
    let payload = format!(
        r#"{{"transcript_path":"{}","hook_event_name":"Stop"}}"#,
        dir.path().join("gone.jsonl").display()
    );
    assert_eq!(run(&srv, "done", &payload), 0);
    assert_eq!(srv.opt("@agent_status"), "done");
    assert_eq!(srv.opt("@agent_last"), "");
}

#[test]
fn script_declares_its_version() {
    assert_eq!(
        tc_hook::SCRIPT.lines().nth(1),
        Some(format!("# tmuxcanvas-hook-version: {}", tc_hook::VERSION).as_str())
    );
}

#[test]
fn no_tmux_pane_is_a_noop() {
    let srv = Srv::new();
    let mut c = script("working");
    c.env("TMUX", format!("{},1,0", srv.socket))
        .env_remove("TMUX_PANE");
    let o = exec(c, r#"{"prompt":"hi"}"#);
    assert_eq!(o.status.code(), Some(0));
    assert!(o.stdout.is_empty());
    assert_eq!(srv.opt("@agent_status"), "");
}

#[test]
fn exits_zero_without_tmux_on_path() {
    let bin = tempfile::tempdir().unwrap();
    for tool in ["sh", "sed", "head", "date", "tr", "cut", "cat"] {
        let p = String::from_utf8(
            Command::new("sh")
                .args(["-c", &format!("command -v {tool}")])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        std::os::unix::fs::symlink(p.trim(), bin.path().join(tool)).unwrap();
    }
    let mut c = Command::new(bin.path().join("sh"));
    c.arg(SCRIPT)
        .arg("working")
        .env("PATH", bin.path())
        .env_remove("TMUX")
        .env("TMUX_PANE", "%0");
    let o = exec(c, r#"{"prompt":"hi"}"#);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.stdout.is_empty());
}

/// Runs a settings script under `sh` with `HOME` in a temp dir.
fn settings_sh(home: &std::path::Path, script: &str, stdin: &str) -> Output {
    let mut c = Command::new("sh");
    c.args(["-c", script]).env("HOME", home);
    exec(c, stdin)
}

fn claude_dir() -> (tempfile::TempDir, std::path::PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".claude");
    std::fs::create_dir(&dir).unwrap();
    (home, dir)
}

#[test]
fn check_hook_script_reads_a_home() {
    let check = |home: &std::path::Path| {
        let o = settings_sh(home, tc_hook::CHECK_HOOK, "");
        assert_eq!(o.status.code(), Some(0), "{o:?}");
        String::from_utf8(o.stdout)
            .unwrap()
            .strip_prefix("tmuxcanvas-hook: ")
            .expect("marker")
            .to_string()
    };
    let home = tempfile::tempdir().unwrap();
    assert_eq!(check(home.path()), "none\n"); // no ~/.claude at all
    let dir = home.path().join(".claude");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"model":"x"}"#).unwrap();
    assert_eq!(check(home.path()), "none\n"); // settings without our hooks
    std::fs::write(dir.join("settings.json"), tc_hook::merge("").unwrap()).unwrap();
    assert_eq!(check(home.path()), "0\n"); // our hooks, no script
    std::fs::create_dir(dir.join("hooks")).unwrap();
    let script = dir.join("hooks/tmuxcanvas-status.sh");
    std::fs::write(&script, "#!/bin/sh\n# an old copy without a version line\n").unwrap();
    assert_eq!(check(home.path()), "0\n");
    std::fs::write(&script, tc_hook::SCRIPT).unwrap();
    assert_eq!(check(home.path()), format!("{}\n", tc_hook::VERSION));
}

#[test]
fn read_settings_missing_is_empty() {
    let home = tempfile::tempdir().unwrap();
    let o = settings_sh(home.path(), &tc_hook::read_settings(".claude"), "");
    assert_eq!(o.status.code(), Some(0));
    let out = String::from_utf8(o.stdout).unwrap();
    assert_eq!(tc_hook::settings_text(&out), Some(""));
}

#[test]
fn read_settings_unreadable_fails() {
    use std::os::unix::fs::PermissionsExt;
    let (home, dir) = claude_dir();
    let f = dir.join("settings.json");
    std::fs::write(&f, "{}").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).unwrap();
    let o = settings_sh(home.path(), &tc_hook::read_settings(".claude"), "");
    assert_ne!(o.status.code(), Some(0));
    std::fs::remove_file(&f).unwrap();
    std::fs::create_dir(&f).unwrap();
    let o = settings_sh(home.path(), &tc_hook::read_settings(".claude"), "");
    assert_ne!(
        o.status.code(),
        Some(0),
        "a directory must not read as empty"
    );
}

#[test]
fn write_settings_keeps_symlink_and_backs_up() {
    let (home, dir) = claude_dir();
    let real = home.path().join("dotfiles-settings.json");
    std::fs::write(&real, "old").unwrap();
    let f = dir.join("settings.json");
    std::os::unix::fs::symlink(&real, &f).unwrap();
    let new = "{\"new\": true}\n";
    let o = install(home.path(), "old", new);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(
        std::fs::symlink_metadata(&f)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(&real).unwrap(), new);
    let bak = dir.join("settings.json.tmuxcanvas-bak");
    assert_eq!(std::fs::read_to_string(bak).unwrap(), "old");
}

#[test]
fn write_settings_plain_file_and_fresh() {
    let home = tempfile::tempdir().unwrap();
    let f = home.path().join(".claude/settings.json");
    let o = install(home.path(), "", "{}\n");
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "{}\n");
    let o = install(home.path(), "{}\n", "[]");
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "[]");
    assert_eq!(
        std::fs::read_to_string(home.path().join(".claude/settings.json.tmuxcanvas-bak")).unwrap(),
        "{}\n"
    );
}

#[test]
fn write_settings_keeps_file_mode() {
    use std::os::unix::fs::PermissionsExt;
    let (home, dir) = claude_dir();
    let f = dir.join("settings.json");
    std::fs::write(&f, "{\"old\": 1}\n").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
    let new = "{\"new\": true}\n";
    let o = install(home.path(), "{\"old\": 1}\n", new);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), new);
    let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn write_settings_refuses_short_write() {
    let (home, dir) = claude_dir();
    let f = dir.join("settings.json");
    std::fs::write(&f, "keep").unwrap();
    let script = tc_hook::write_settings(".claude", 4, 100);
    let o = settings_sh(home.path(), &script, "keep{\"trunc");
    assert_ne!(o.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "keep");
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert_eq!(left.len(), 1, "temp file left behind: {left:?}");
}

/// Runs `write_settings` with stdin = the reviewed text `old` ++ the merged text `new`.
fn install(home: &std::path::Path, old: &str, new: &str) -> Output {
    let script = tc_hook::write_settings(".claude", old.len(), new.len());
    settings_sh(home, &script, &format!("{old}{new}"))
}

#[test]
fn install_refuses_when_settings_changed() {
    let (home, dir) = claude_dir();
    let f = dir.join("settings.json");
    std::fs::write(&f, "B: edited after the review").unwrap();
    let o = install(home.path(), "A: what was reviewed", "{\"merged\": 1}\n");
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("settings.json changed"), "{err}");
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        "B: edited after the review"
    );
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert_eq!(left.len(), 1, "temp file left behind: {left:?}");
}

#[test]
fn install_when_settings_missing() {
    let home = tempfile::tempdir().unwrap();
    let read = settings_sh(home.path(), &tc_hook::read_settings(".claude"), "");
    let out = String::from_utf8(read.stdout).unwrap();
    let old = tc_hook::settings_text(&out).unwrap();
    let merged = tc_hook::merge(old).unwrap();
    let o = install(home.path(), old, &merged);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let f = home.path().join(".claude/settings.json");
    assert_eq!(std::fs::read_to_string(f).unwrap(), merged);
    let left: Vec<_> = std::fs::read_dir(home.path().join(".claude"))
        .unwrap()
        .collect();
    assert_eq!(left.len(), 1, "temp file left behind: {left:?}");
}

#[test]
fn install_refuses_when_settings_deleted_since_review() {
    let home = tempfile::tempdir().unwrap();
    let o = install(home.path(), "{\"was\": 1}", "{}\n");
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(!home.path().join(".claude/settings.json").exists());
}

#[test]
fn backup_keeps_the_original() {
    let (home, dir) = claude_dir();
    let f = dir.join("settings.json");
    std::fs::write(&f, "original").unwrap();
    assert_eq!(
        install(home.path(), "original", "second").status.code(),
        Some(0)
    );
    assert_eq!(
        install(home.path(), "second", "third").status.code(),
        Some(0)
    );
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "third");
    let bak = dir.join("settings.json.tmuxcanvas-bak");
    assert_eq!(std::fs::read_to_string(bak).unwrap(), "original");
}

/// An open question stays Asking until answered: neither a background subagent's tool hooks
/// (same pane, carry agent_id) nor a parallel tool call that ends after it opened may hide it.
#[test]
fn only_the_answer_ends_a_pending_question() {
    let srv = Srv::new();
    let ask_pre = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which gate?","options":[{"label":"Measure"}]}]}}"#;
    let ask_post = r#"{"hook_event_name":"PostToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which gate?","options":[{"label":"Measure"}]}]}}"#;
    let agent_post =
        r#"{"hook_event_name":"PostToolUse","tool_name":"Agent","tool_input":{"description":"x"}}"#;
    let sub_pre = r#"{"hook_event_name":"PreToolUse","agent_id":"a1","agent_type":"worker","tool_name":"Bash","tool_input":{"command":"ls"}}"#;
    let sub_post = r#"{"hook_event_name":"PostToolUse","agent_id":"a1","agent_type":"worker","tool_name":"Bash","tool_input":{"command":"ls"}}"#;
    assert_eq!(run(&srv, "running", ask_pre), 0);
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(run(&srv, "working", agent_post), 0); // the Agent call sent beside the question
    assert_eq!(run(&srv, "running", sub_pre), 0);
    assert_eq!(run(&srv, "working", sub_post), 0);
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(srv.opt("@agent_task"), "Which gate?");
    assert_eq!(run(&srv, "working", ask_post), 0);
    assert_eq!(srv.opt("@agent_status"), "working");
    assert_eq!(srv.opt("@agent_ask"), "");
    // No question open: a subagent's command shows, and after its permission prompt is
    // approved its next hook moves the pane on (not stuck on Asking).
    assert_eq!(run(&srv, "running", sub_pre), 0);
    assert_eq!(srv.opt("@agent_status"), "running");
    assert_eq!(
        run(
            &srv,
            "asking",
            &notification(
                "permission_prompt",
                "Claude needs your permission to use Bash"
            )
        ),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(run(&srv, "working", sub_post), 0);
    assert_eq!(srv.opt("@agent_status"), "working");
}

/// A new prompt ends a question that never got its PostToolUse (Esc).
#[test]
fn a_new_prompt_clears_a_pending_question() {
    let srv = Srv::new();
    let ask_pre = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Q?","options":[{"label":"A"}]}]}}"#;
    assert_eq!(run(&srv, "running", ask_pre), 0);
    assert_eq!(
        run(
            &srv,
            "working",
            r#"{"hook_event_name":"UserPromptSubmit","prompt":"go"}"#
        ),
        0
    );
    assert_eq!(srv.opt("@agent_ask"), "");
    let bash =
        r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"ls"}}"#;
    assert_eq!(run(&srv, "running", bash), 0);
    assert_eq!(srv.opt("@agent_status"), "running");
}

fn ev(event: &str, agent: Option<&str>, tool: &str, command: &str) -> String {
    let a = agent.map_or(String::new(), |a| {
        format!(r#""agent_id":"{a}","agent_type":"worker","#)
    });
    format!(
        r#"{{"hook_event_name":"{event}",{a}"tool_name":"{tool}","tool_input":{{"command":"{command}"}}}}"#
    )
}

/// Esc on a question fires Interrupt (no PostToolUse): the turn is over.
#[test]
fn esc_on_a_question_ends_the_turn() {
    let srv = Srv::new();
    let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Q?","options":[{"label":"A"}]}]}}"#;
    assert_eq!(
        run(
            &srv,
            "working",
            r#"{"hook_event_name":"UserPromptSubmit","prompt":"ask me"}"#
        ),
        0
    );
    assert_eq!(run(&srv, "running", ask), 0);
    assert_eq!(
        run(
            &srv,
            "asking",
            &ask.replace("PreToolUse", "PermissionRequest")
        ),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "asking");
    let int = r#"{"hook_event_name":"Interrupt","source":"user","reason":"permission_denied"}"#;
    assert_eq!(run(&srv, "done", int), 0);
    assert_eq!(srv.opt("@agent_status"), "done");
    assert_eq!(srv.opt("@agent_task"), "ask me");
    assert_eq!(srv.opt("@agent_ask"), "");
}

/// The main agent's permission prompt and a subagent's can be open together (as recorded live:
/// approving main's lets its turn Stop while the subagent's still waits).
#[test]
fn prompts_of_main_and_subagent_stay_asking_until_each_closes() {
    let srv = Srv::new();
    let sub = Some("a7");
    assert_eq!(
        run(
            &srv,
            "running",
            &ev("PreToolUse", None, "Bash", "touch main.txt")
        ),
        0
    );
    assert_eq!(
        run(
            &srv,
            "asking",
            &ev("PermissionRequest", None, "Bash", "touch main.txt")
        ),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(srv.opt("@agent_task"), "Allow Bash: touch main.txt");
    // the subagent works on, then asks too; the generic notice keeps the named prompt
    assert_eq!(
        run(&srv, "running", &ev("PreToolUse", sub, "Bash", "sleep 8")),
        0
    );
    assert_eq!(
        run(
            &srv,
            "asking",
            &notification("permission_prompt", "Claude needs your permission")
        ),
        0
    );
    assert_eq!(
        run(&srv, "working", &ev("PostToolUse", sub, "Bash", "sleep 8")),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(srv.opt("@agent_task"), "Allow Bash: touch main.txt");
    assert_eq!(
        run(
            &srv,
            "running",
            &ev("PreToolUse", sub, "Bash", "touch sub1.txt")
        ),
        0
    );
    assert_eq!(
        run(
            &srv,
            "asking",
            &ev("PermissionRequest", sub, "Bash", "touch sub1.txt")
        ),
        0
    );
    assert_eq!(srv.opt("@agent_ask"), "main/Bash a7/Bash");
    // main's approved and its turn ends: the subagent's prompt still waits
    assert_eq!(
        run(
            &srv,
            "working",
            &ev("PostToolUse", None, "Bash", "touch main.txt")
        ),
        0
    );
    assert_eq!(run(&srv, "done", r#"{"hook_event_name":"Stop"}"#), 0);
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(srv.opt("@agent_ask"), "a7/Bash");
    // approved: the pane moves on
    assert_eq!(
        run(
            &srv,
            "working",
            &ev("PostToolUse", sub, "Bash", "touch sub1.txt")
        ),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "working");
    assert_eq!(srv.opt("@agent_ask"), "");
}

/// A denied subagent prompt sends no event; its next tool (or its end) closes it.
#[test]
fn a_subagents_denied_prompt_closes_on_its_next_step() {
    let srv = Srv::new();
    let sub = Some("a7");
    assert_eq!(
        run(
            &srv,
            "asking",
            &ev("PermissionRequest", sub, "Bash", "touch sub2.txt")
        ),
        0
    );
    assert_eq!(
        run(
            &srv,
            "running",
            &ev("PreToolUse", Some("other"), "Bash", "ls")
        ),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(
        run(&srv, "running", &ev("PreToolUse", sub, "Bash", "echo c")),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "running");
    assert_eq!(srv.opt("@agent_task"), "Bash: echo c");
    // denied as its last step: SubagentStop closes it; with nothing open it changes nothing
    assert_eq!(
        run(
            &srv,
            "asking",
            &ev("PermissionRequest", sub, "Bash", "touch x")
        ),
        0
    );
    let stop = r#"{"hook_event_name":"SubagentStop","agent_id":"a7","agent_type":"worker"}"#;
    assert_eq!(run(&srv, "working", stop), 0);
    assert_eq!(srv.opt("@agent_status"), "working");
    assert_eq!(srv.opt("@agent_ask"), "");
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_status", "done"]);
    assert_eq!(run(&srv, "working", stop), 0);
    assert_eq!(srv.opt("@agent_status"), "done");
}

#[test]
fn questions_are_recorded_in_order() {
    let srv = Srv::new();
    let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which auth?","header":"Auth","options":[{"label":"OAuth","description":"a"},{"label":"API key","description":"b"}],"multiSelect":false},{"question":"Which checks?","header":"CI","options":[{"label":"clippy","description":"c"},{"label":"fmt","description":"d"}],"multiSelect":true}]}}"#;
    assert_eq!(run(&srv, "asking", ask), 0);
    assert_eq!(
        srv.opt("@agent_q"),
        "0␟Which auth?␟OAuth␟API key␞1␟Which checks?␟clippy␟fmt"
    );
    assert_eq!(srv.opt("@agent_task"), "Which auth?");
    // the permission Notification that follows keeps it
    assert_eq!(
        run(
            &srv,
            "asking",
            &notification("permission_prompt", "Claude needs your permission")
        ),
        0
    );
    assert!(srv.opt("@agent_q").starts_with("0␟Which auth?"));
    // answering (PostToolUse) clears it
    assert_eq!(
        run(
            &srv,
            "working",
            r#"{"hook_event_name":"PostToolUse","tool_name":"AskUserQuestion"}"#
        ),
        0
    );
    assert_eq!(srv.opt("@agent_q"), "");
}

#[test]
fn questions_keep_awkward_labels() {
    let srv = Srv::new();
    let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick \"one\";","header":"H","options":[{"label":"a · b","description":"x"},{"label":"Crème; brûlée","description":"y"}],"multiSelect":false}]}}"#;
    assert_eq!(run(&srv, "asking", ask), 0);
    assert_eq!(srv.opt("@agent_q"), "0␟Pick \"one\";␟a · b␟Crème; brûlée");
}

#[test]
fn bash_description_is_recorded_and_cleared() {
    let srv = Srv::new();
    let bash = r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"cargo build --workspace","description":"Build the workspace"}}"#;
    assert_eq!(run(&srv, "running", bash), 0);
    assert_eq!(srv.opt("@agent_desc"), "Build the workspace");
    let edit = r#"{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"/a/b.rs"}}"#;
    assert_eq!(run(&srv, "running", edit), 0);
    assert_eq!(srv.opt("@agent_desc"), "");
}

#[test]
fn interrupt_clears_question_and_desc() {
    let srv = Srv::new();
    let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which auth?","header":"Auth","options":[{"label":"OAuth","description":"a"}],"multiSelect":false}]}}"#;
    assert_eq!(run(&srv, "asking", ask), 0);
    assert!(!srv.opt("@agent_q").is_empty());
    assert_eq!(run(&srv, "done", r#"{"hook_event_name":"Interrupt"}"#), 0);
    assert_eq!(srv.opt("@agent_q"), "");
    assert_eq!(srv.opt("@agent_desc"), "");
}

fn sub_ev(event: &str, id: &str, ty: &str) -> String {
    format!(r#"{{"hook_event_name":"{event}","agent_id":"{id}","agent_type":"{ty}"}}"#)
}

/// True if `entry` is `<id>/<ty>/<secs>`, plus `/<secs>` when `ended` (`ty` None: any type).
fn sub_entry(entry: &str, id: &str, ty: Option<&str>, ended: bool) -> bool {
    let f: Vec<&str> = entry.split('/').collect();
    let num = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    f.len() == if ended { 4 } else { 3 }
        && f[0] == id
        && ty.is_none_or(|t| f[1] == t)
        && !f[1].is_empty()
        && f[2..].iter().all(|s| num(s))
}

const PROMPT: &str = r#"{"hook_event_name":"UserPromptSubmit","prompt":"do the thing"}"#;
const STOP: &str = r#"{"hook_event_name":"Stop"}"#;

#[test]
fn subagent_start_adds_entry_and_keeps_status() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", PROMPT), 0);
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_since", "7"]);
    assert_eq!(
        run(&srv, "working", &sub_ev("SubagentStart", "a1", "Explore")),
        0
    );
    let subs = srv.opt("@agent_subs");
    assert!(sub_entry(&subs, "a1", Some("Explore"), false), "{subs:?}");
    assert_eq!(srv.opt("@agent_status"), "working");
    assert_eq!(srv.opt("@agent_since"), "7");
}

#[test]
fn handback_prompt_reads_as_a_report() {
    let srv = Srv::new();
    let hb = r#"{"hook_event_name":"UserPromptSubmit","prompt":"<agent-message from=\"a1\">\n[Subagent hand-back] The text below is the final report"}"#;
    assert_eq!(run(&srv, "working", hb), 0);
    assert_eq!(srv.opt("@agent_task"), "Subagent reported back");
}

#[test]
fn nested_agent_id_in_tool_input_is_not_a_subagent() {
    // Real payloads put agent_id before tool_input; an MCP tool may take its own "agent_id".
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", PROMPT), 0);
    let ask = r#"{"hook_event_name":"PermissionRequest","tool_name":"mcp__x__y","tool_input":{"agent_id":"zz","agent_type":"q"}}"#;
    assert_eq!(run(&srv, "asking", ask), 0);
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(run(&srv, "done", STOP), 0);
    assert_eq!(srv.opt("@agent_status"), "done");
    assert_eq!(srv.opt("@agent_idle"), "1");
}

#[test]
fn restart_within_linger_runs_again() {
    let srv = Srv::new();
    for e in ["SubagentStart", "SubagentStop", "SubagentStart"] {
        assert_eq!(run(&srv, "working", &sub_ev(e, "a1", "Explore")), 0);
    }
    let subs = srv.opt("@agent_subs");
    assert!(sub_entry(&subs, "a1", Some("Explore"), false), "{subs}");
}

#[test]
fn subagent_stop_marks_end() {
    let srv = Srv::new();
    assert_eq!(
        run(&srv, "working", &sub_ev("SubagentStart", "a1", "Explore")),
        0
    );
    assert_eq!(
        run(&srv, "working", &sub_ev("SubagentStop", "a1", "Explore")),
        0
    );
    let subs = srv.opt("@agent_subs");
    assert!(sub_entry(&subs, "a1", Some("Explore"), true), "{subs:?}");
}

/// Claude Code runs hidden helpers after a turn: a SubagentStop with an empty agent_type and no
/// SubagentStart (seen live). They are not the user's subagents.
#[test]
fn hidden_helper_stop_adds_nothing() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", &sub_ev("SubagentStop", "h1", "")), 0);
    assert_eq!(srv.opt("@agent_subs"), "");
}

#[test]
fn stop_without_start_lingers() {
    let srv = Srv::new();
    assert_eq!(
        run(&srv, "working", &sub_ev("SubagentStop", "a9", "worker")),
        0
    );
    let subs = srv.opt("@agent_subs");
    assert!(sub_entry(&subs, "a9", None, true), "{subs:?}");
}

#[test]
fn prompt_prunes_ended_entries() {
    let srv = Srv::new();
    srv.tmux(&[
        "set",
        "-p",
        "-t",
        &srv.pane,
        "@agent_subs",
        "old/X/1/2 run/Y/1",
    ]);
    assert_eq!(run(&srv, "working", PROMPT), 0);
    assert_eq!(srv.opt("@agent_subs"), "run/Y/1");
}

#[test]
fn start_prunes_and_caps_at_20() {
    let srv = Srv::new();
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_subs", "old/X/1/2"]);
    for i in 0..25 {
        let id = format!("a{i}");
        assert_eq!(run(&srv, "working", &sub_ev("SubagentStart", &id, "w")), 0);
    }
    let subs = srv.opt("@agent_subs");
    let e: Vec<&str> = subs.split(' ').collect();
    assert_eq!(e.len(), 20, "{subs:?}");
    assert!(sub_entry(e[0], "a5", Some("w"), false), "{subs:?}");
    assert!(sub_entry(e[19], "a24", Some("w"), false), "{subs:?}");
    // a repeated start adds nothing
    assert_eq!(
        run(&srv, "working", &sub_ev("SubagentStart", "a24", "w")),
        0
    );
    assert_eq!(srv.opt("@agent_subs"), subs);
}

#[test]
fn session_end_clears_subs_and_idle() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", PROMPT), 0);
    assert_eq!(run(&srv, "done", STOP), 0);
    assert_eq!(run(&srv, "working", &sub_ev("SubagentStart", "a1", "w")), 0);
    assert_eq!(srv.opt("@agent_idle"), "1");
    assert!(!srv.opt("@agent_subs").is_empty());
    assert_eq!(run(&srv, "clear", r#"{"hook_event_name":"SessionEnd"}"#), 0);
    assert_eq!(srv.opt("@agent_subs"), "");
    assert_eq!(srv.opt("@agent_idle"), "");
}

#[test]
fn odd_agent_type_is_sanitised() {
    let srv = Srv::new();
    let odd = r#"{"hook_event_name":"SubagentStart","agent_id":"a1","agent_type":"plug in/x\"y"}"#;
    assert_eq!(run(&srv, "working", odd), 0);
    let subs = srv.opt("@agent_subs");
    assert!(sub_entry(&subs, "a1", Some("pluginxy"), false), "{subs:?}");
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", &sub_ev("SubagentStart", "a2", "")), 0);
    let subs = srv.opt("@agent_subs");
    assert!(sub_entry(&subs, "a2", Some("agent"), false), "{subs:?}");
}

#[test]
fn background_subagent_tool_keeps_done() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", PROMPT), 0);
    assert_eq!(run(&srv, "done", STOP), 0);
    assert_eq!(srv.opt("@agent_status"), "done");
    assert_eq!(srv.opt("@agent_idle"), "1");
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_since", "7"]);
    assert_eq!(
        run(&srv, "running", &ev("PreToolUse", Some("b1"), "Bash", "ls")),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "done");
    assert_eq!(srv.opt("@agent_task"), "do the thing");
    assert_eq!(srv.opt("@agent_since"), "7");
}

/// Review focus: a background subagent asks after the main turn ended; once answered, Done.
#[test]
fn background_permission_returns_to_done() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", PROMPT), 0);
    assert_eq!(run(&srv, "done", STOP), 0);
    assert_eq!(
        run(
            &srv,
            "asking",
            &ev("PermissionRequest", Some("b1"), "Bash", "rm x")
        ),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "asking");
    assert_eq!(
        run(
            &srv,
            "working",
            &ev("PostToolUse", Some("b1"), "Bash", "rm x")
        ),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "done");
    assert_eq!(srv.opt("@agent_task"), "do the thing");
    assert_eq!(srv.opt("@agent_ask"), "");
}

/// A prompt sent while a background subagent's prompt is open still starts a live turn.
#[test]
fn prompt_during_open_subagent_ask_clears_idle() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", PROMPT), 0);
    assert_eq!(run(&srv, "done", STOP), 0);
    assert_eq!(
        run(
            &srv,
            "asking",
            &ev("PermissionRequest", Some("b1"), "Bash", "rm x")
        ),
        0
    );
    assert_eq!(run(&srv, "working", PROMPT), 0);
    assert_eq!(srv.opt("@agent_idle"), "");
    assert_eq!(
        run(
            &srv,
            "working",
            &ev("PostToolUse", Some("b1"), "Bash", "rm x")
        ),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "working");
}

#[test]
fn foreground_subagent_tool_still_updates_task() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", PROMPT), 0);
    assert_eq!(
        run(&srv, "running", &ev("PreToolUse", Some("b1"), "Bash", "ls")),
        0
    );
    assert_eq!(srv.opt("@agent_status"), "running");
    assert!(srv.opt("@agent_task").starts_with("Bash: "));
}

const SOCK: (&str, &str) = ("CLAUDE_CODE_MESSAGING_SOCKET", "/run/x/1.sock");

#[test]
fn sock_is_recorded_on_events() {
    let srv = Srv::new();
    assert_eq!(run_env(&srv, "working", PROMPT, &[SOCK]), 0);
    assert_eq!(srv.opt("@agent_sock"), "/run/x/1.sock");
    assert_eq!(
        run(&srv, "running", &ev("PreToolUse", None, "Bash", "ls")),
        0
    );
    assert_eq!(srv.opt("@agent_sock"), "/run/x/1.sock");
}

#[test]
fn sock_with_tab_is_kept_on_one_field() {
    let srv = Srv::new();
    let tabbed = ("CLAUDE_CODE_MESSAGING_SOCKET", "/run/x/\t1.sock");
    assert_eq!(run_env(&srv, "working", PROMPT, &[tabbed]), 0);
    assert_eq!(srv.opt("@agent_sock"), "/run/x/1.sock");
}

#[test]
fn session_start_sets_sock_session_end_clears() {
    let srv = Srv::new();
    let start = r#"{"hook_event_name":"SessionStart","source":"startup"}"#;
    assert_eq!(run_env(&srv, "working", start, &[SOCK]), 0);
    assert_eq!(srv.opt("@agent_sock"), "/run/x/1.sock");
    assert_eq!(srv.opt("@agent_status"), "");
    assert_eq!(run(&srv, "clear", r#"{"hook_event_name":"SessionEnd"}"#), 0);
    assert_eq!(srv.opt("@agent_sock"), "");
}

// Shaped like a real one (spike S5): extra attributes after `from`.
const PEER: &str = r#"{"hook_event_name":"UserPromptSubmit","prompt_id":"p-7","prompt":"<cross-session-message from=\"uds:/run/x/2.sock\" from-name=\"b\" from-model=\"m\">hi</cross-session-message>"}"#;

/// `@agent_recv` is `<from> <secs> <id>`; returns (from, id) once the secs are checked.
fn recv(srv: &Srv) -> (String, String) {
    let r = srv.opt("@agent_recv");
    let f: Vec<&str> = r.splitn(3, ' ').collect();
    assert_eq!(f.len(), 3, "{r:?}");
    assert!(
        !f[1].is_empty() && f[1].bytes().all(|b| b.is_ascii_digit()),
        "{r:?}"
    );
    (f[0].to_string(), f[2].to_string())
}

#[test]
fn peer_prompt_sets_recv() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", PEER), 0);
    assert_eq!(recv(&srv), ("uds:/run/x/2.sock".into(), "p-7".into()));
}

#[test]
fn plain_prompt_keeps_recv() {
    let srv = Srv::new();
    assert_eq!(run(&srv, "working", PEER), 0);
    let before = srv.opt("@agent_recv");
    assert_eq!(run(&srv, "working", PROMPT), 0);
    assert_eq!(srv.opt("@agent_recv"), before);
}

#[test]
fn recv_without_prompt_id() {
    let srv = Srv::new();
    assert_eq!(
        run(&srv, "working", &PEER.replace(r#""prompt_id":"p-7","#, "")),
        0
    );
    assert_eq!(recv(&srv), ("uds:/run/x/2.sock".into(), String::new()));
}

#[test]
fn sid_is_recorded_on_events() {
    let srv = Srv::new();
    run(
        &srv,
        "working",
        r#"{"session_id":"s-1","hook_event_name":"UserPromptSubmit","prompt":"say \"session_id\":\"evil\""}"#,
    );
    assert_eq!(srv.opt("@agent_sid"), "s-1");
}

#[test]
fn new_session_replaces_sid_and_drops_note() {
    let srv = Srv::new();
    srv.tmux(&["set", "-p", "-t", &srv.pane, "@agent_note", "Heads up␟old"]);
    run(
        &srv,
        "working",
        r#"{"session_id":"s-2","hook_event_name":"SessionStart","source":"clear"}"#,
    );
    assert_eq!(
        (srv.opt("@agent_sid"), srv.opt("@agent_note")),
        ("s-2".into(), String::new())
    );
    run(
        &srv,
        "clear",
        r#"{"session_id":"s-2","hook_event_name":"SessionEnd"}"#,
    );
    assert_eq!(srv.opt("@agent_sid"), "");
}
