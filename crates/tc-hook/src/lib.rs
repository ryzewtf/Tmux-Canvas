//! Remote status hook script + settings.json merge. Owned by T4.

use serde_json::{Map, Value, json};
use similar::TextDiff;
use tc_types::HookState;

pub const SCRIPT: &str = include_str!("../assets/tmuxcanvas-status.sh");
/// The statusLine wrapper: records account usage in `@tc_usage`, then runs the user's command.
pub const STATUSLINE: &str = include_str!("../assets/tmuxcanvas-statusline.sh");
/// Marks panes whose Claude session has a "You should know" card up (`@agent_note`).
pub const NOTES: &str = include_str!("../assets/tmuxcanvas-notes.sh");
/// What the app sends every few seconds: runs the installed notes script; silent when it is
/// absent or fails (tmux would show the user a non-zero exit).
pub const RUN_NOTES: &str = "f=\"$HOME/.claude/hooks/tmuxcanvas-notes.sh\"; [ ! -r \"$f\" ] || sh \"$f\" >/dev/null 2>&1; exit 0";
/// Matches the script's line 2, `# tmuxcanvas-hook-version: N`. Bump it with every script change
/// so hosts with an older copy offer "Update status hook".
pub const VERSION: u32 = 10;
/// Identifies our hook entries inside `settings.json`.
pub const MARK: &str = "tmuxcanvas-status.sh";
/// Identifies a `statusLine` command we already wrapped.
pub const STATUSLINE_MARK: &str = "tmuxcanvas-statusline.sh";
/// Read-only, always exits 0. Prints `tmuxcanvas-dir: <name>` for `.claude`, then for every
/// `$HOME/.claude-*` dir holding a `settings.json`. `config_dirs` filters the names.
pub const LIST_DIRS: &str = "echo 'tmuxcanvas-dir: .claude'; for d in \"$HOME\"/.claude-*; do \
     [ -f \"$d/settings.json\" ] && echo \"tmuxcanvas-dir: ${d##*/}\"; done; exit 0";
/// Read-only, always exits 0. For each dir `LIST_DIRS` names, prints `tmuxcanvas-hook: X`: `none`
/// when its `settings.json` has none of our hooks, else the installed script's version (line 2),
/// or `0` when the script or its version line is missing. Skips the names `config_dirs` drops.
/// The marker keeps a remote shell's login banner out of the answer.
pub const CHECK_HOOK: &str = "f=\"$HOME/.claude/hooks/tmuxcanvas-status.sh\"; \
     v=$(sed -n '2s/^# tmuxcanvas-hook-version: \\([0-9][0-9]*\\)$/\\1/p' \"$f\" 2>/dev/null); \
     for d in \"$HOME/.claude\" \"$HOME\"/.claude-*; do s=\"$d/settings.json\"; \
     n=${d##*/}; n=${n#.claude}; case \"$n\" in \"\") ;; -*) n=${n#-}; \
     case \"$n\" in \"\" | *[!A-Za-z0-9_.-]*) continue ;; esac; [ -f \"$s\" ] || continue ;; \
     *) continue ;; esac; \
     if [ -r \"$s\" ] && grep -q tmuxcanvas-status.sh \"$s\" 2>/dev/null; then \
     echo \"tmuxcanvas-hook: ${v:-0}\"; else echo 'tmuxcanvas-hook: none'; fi; done; exit 0";

/// `CHECK_HOOK`'s lines folded into one state: every dir `none` (or no answer) is `Missing`; any
/// `none` or a version below `VERSION` is `Outdated`. An unreadable answer counts as `none`.
pub fn hook_state(check_stdout: &str) -> HookState {
    let versions: Vec<Option<u32>> = check_stdout
        .lines()
        .filter_map(|l| l.trim().strip_prefix("tmuxcanvas-hook: "))
        .map(|v| v.parse::<u32>().ok())
        .collect();
    if versions.iter().all(Option::is_none) {
        HookState::Missing
    } else if versions.iter().all(|v| v.is_some_and(|n| n >= VERSION)) {
        HookState::Current
    } else {
        HookState::Outdated
    }
}

/// `^\.claude(-[A-Za-z0-9_.-]+)?$`: the only dir names ever put into a remote script.
fn is_config_dir(name: &str) -> bool {
    match name.strip_prefix(".claude") {
        Some("") => true,
        Some(rest) => rest.strip_prefix('-').is_some_and(|r| {
            !r.is_empty()
                && r.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        }),
        None => false,
    }
}

/// `LIST_DIRS`'s answer: the safe names only, `.claude` first, the rest sorted, no duplicates.
pub fn config_dirs(stdout: &str) -> Vec<String> {
    let mut rest: Vec<String> = stdout
        .lines()
        .filter_map(|l| l.strip_prefix("tmuxcanvas-dir: "))
        .filter(|n| *n != ".claude" && is_config_dir(n))
        .map(str::to_string)
        .collect();
    rest.sort();
    rest.dedup();
    let mut dirs = vec![".claude".to_string()];
    dirs.extend(rest);
    dirs
}

/// `s` as one single-quoted sh word.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `"$HOME"/'<dir>'`; panics on a name `config_dirs` would have dropped (a caller bug).
fn home_dir(dir: &str) -> String {
    assert!(is_config_dir(dir), "not a Claude config dir: {dir:?}");
    format!("\"$HOME\"/{}", sh_quote(dir))
}

/// A missing file reads as empty; any other read error exits non-zero, so the install stops.
/// The file follows a marker line; `settings_text` drops anything a login banner printed first.
pub fn read_settings(dir: &str) -> String {
    format!(
        "f={}/settings.json; echo tmuxcanvas-settings; [ ! -e \"$f\" ] || cat \"$f\"",
        home_dir(dir)
    )
}
const SETTINGS_MARK: &str = "tmuxcanvas-settings\n";

/// `read_settings`'s output after its marker; `None` without one.
pub fn settings_text(stdout: &str) -> Option<&str> {
    if let Some(rest) = stdout.strip_prefix(SETTINGS_MARK) {
        return Some(rest);
    }
    stdout
        .find(&format!("\n{SETTINGS_MARK}"))
        .map(|i| &stdout[i + 1 + SETTINGS_MARK.len()..])
}
/// stdin = the script, written to `$HOME/.claude/hooks/<name>` with mode 755.
pub fn install_script(name: &str) -> String {
    assert!(
        !name.is_empty() && !name.contains('/'),
        "bad script name: {name:?}"
    );
    format!(
        "f=\"$HOME/.claude/hooks/\"{}; mkdir -p \"$HOME/.claude/hooks\" && cat > \"$f\" && chmod 755 \"$f\"",
        sh_quote(name)
    )
}
/// stdin = the settings text the user reviewed (`old_len` bytes, as `read_settings` read it;
/// empty for a missing file) followed by the merged json (`new_len` bytes). Refuses if the file
/// changed since that review or a short write, keeps the first backup ever made, and replaces a
/// symlink's target, never the symlink itself. The temp file starts as a copy of the old file
/// so its mode (e.g. 0600) survives the rewrite. POSIX sh (the remote may be dash).
pub fn write_settings(dir: &str, old_len: usize, new_len: usize) -> String {
    let d = home_dir(dir);
    format!(
        "d={d}; f=\"$d/settings.json\"; b=\"$f.tmuxcanvas-bak\"; o=\"$f.tmuxcanvas-old\"; \
         mkdir -p \"$d\" || exit 1; \
         [ ! -L \"$f\" ] || f=$(readlink -f \"$f\") || exit 1; t=\"$f.tmuxcanvas-tmp\"; \
         dd bs=1 count={old_len} of=\"$o\" 2>/dev/null && n=$(wc -c < \"$o\") && [ $n -eq {old_len} ] || \
         {{ rm -f \"$o\"; echo \"settings.json was not fully received; nothing changed\" >&2; exit 1; }}; \
         if [ -e \"$f\" ]; then cmp -s \"$f\" \"$o\"; else [ {old_len} -eq 0 ]; fi || \
         {{ rm -f \"$o\"; echo \"settings.json changed since you reviewed it; nothing changed. Try again.\" >&2; exit 1; }}; \
         rm -f \"$o\"; \
         [ ! -e \"$f\" ] || cp -p \"$f\" \"$t\" || {{ rm -f \"$t\"; echo \"cannot copy settings.json mode; nothing changed\" >&2; exit 1; }}; \
         cat > \"$t\" && n=$(wc -c < \"$t\") && [ $n -eq {new_len} ] || \
         {{ rm -f \"$t\"; echo \"settings.json was not fully received; nothing changed\" >&2; exit 1; }}; \
         [ ! -e \"$f\" ] || [ -e \"$b\" ] || cp -p \"$f\" \"$b\" 2>/dev/null; mv \"$t\" \"$f\""
    )
}

#[derive(Debug, PartialEq)]
pub enum MergeError {
    InvalidJson(String),
    NotAnObject,
}

/// Claude Code hook groups, keyed by event. Each command passes its status as `$1`.
pub fn our_hooks() -> Value {
    let rows = [
        ("SessionStart", None, "working"),
        // records the subagent in `@agent_subs`; status is untouched
        ("SubagentStart", None, "working"),
        ("UserPromptSubmit", None, "working"),
        // every tool; the script picks the status (running for Bash, asking for a question)
        ("PreToolUse", None, "running"),
        ("PostToolUse", None, "working"),
        ("PostToolUseFailure", None, "working"),
        // a question or permission prompt opens; the script tracks who owns it
        ("PermissionRequest", None, "asking"),
        ("Notification", Some("permission_prompt"), "asking"),
        // Claude idle at its prompt: the turn is over, even one ended by Esc (no Stop then).
        ("Notification", Some("idle_prompt"), "done"),
        ("Stop", None, "done"),
        // Esc or a denied prompt ends the main agent's turn (no Stop then)
        ("Interrupt", None, "done"),
        // only closes the prompts a subagent left open
        ("SubagentStop", None, "working"),
        ("SessionEnd", None, "clear"),
    ];
    let mut hooks = Map::new();
    for (event, matcher, status) in rows {
        let cmd = json!({"type": "command", "command": format!("$HOME/.claude/hooks/{MARK} {status}"), "timeout": 5});
        let group = match matcher {
            Some(m) => json!({"matcher": m, "hooks": [cmd]}),
            None => json!({"hooks": [cmd]}),
        };
        let groups = hooks.entry(event).or_insert_with(|| json!([]));
        groups.as_array_mut().expect("built as array").push(group);
    }
    Value::Object(hooks)
}

fn is_ours(group: &Value) -> bool {
    group["hooks"].as_array().is_some_and(|hs| {
        hs.iter()
            .any(|h| h["command"].as_str().is_some_and(|c| c.contains(MARK)))
    })
}

/// Merges our hooks into an existing `settings.json` text. Foreign keys, events and groups are
/// kept as they were; earlier copies of our groups are replaced. Never overwrites data it
/// doesn't understand: a non-object `hooks` or a non-array event is `NotAnObject`.
pub fn merge(existing: &str) -> Result<String, MergeError> {
    let mut root = if existing.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(existing).map_err(|e| MergeError::InvalidJson(e.to_string()))?
    };
    let obj = root.as_object_mut().ok_or(MergeError::NotAnObject)?;
    wrap_statusline(obj);
    let hooks = obj
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(MergeError::NotAnObject)?;
    for groups in hooks.values_mut() {
        groups
            .as_array_mut()
            .ok_or(MergeError::NotAnObject)?
            .retain(|g| !is_ours(g));
    }
    let Value::Object(ours) = our_hooks() else {
        unreachable!()
    };
    for (event, groups) in ours {
        let slot = hooks.entry(event).or_insert_with(|| json!([]));
        slot.as_array_mut()
            .ok_or(MergeError::NotAnObject)?
            .extend(groups.as_array().cloned().unwrap_or_default());
    }
    let mut out = serde_json::to_string_pretty(&root).expect("a Value always serializes");
    out.push('\n');
    Ok(out)
}

/// Routes the user's `statusLine` command through our wrapper, which records account usage and
/// prints what the command prints. Anything already wrapped, not a command, or not understood is
/// left as it was.
/// `cmd` behind our wrapper: the wrapper records usage and copies the JSON through, and `cmd`
/// still runs as written, in whatever shell Claude Code started, on the same input. The newlines
/// keep a trailing `# comment` or `&` in `cmd` from swallowing the closing brace.
pub fn wrap_command(cmd: &str) -> String {
    format!("$HOME/.claude/hooks/{STATUSLINE_MARK} --tee | {{\n{cmd}\n}}")
}

fn wrap_statusline(root: &mut Map<String, Value>) {
    let wrapper = format!("$HOME/.claude/hooks/{STATUSLINE_MARK}");
    let Some(line) = root.get_mut("statusLine") else {
        root.insert(
            "statusLine".into(),
            json!({"type": "command", "command": wrapper}),
        );
        return;
    };
    if line["type"] != "command" {
        return;
    }
    let Some(cmd) = line["command"].as_str() else {
        return;
    };
    if !cmd.contains(STATUSLINE_MARK) {
        line["command"] = json!(wrap_command(cmd));
    }
}

/// Unified diff (3 lines of context) of the file at `path` (e.g. `~/.claude/settings.json`),
/// shown to the user before installing.
pub fn diff(path: &str, old: &str, new: &str) -> String {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("{path} (now)"), &format!("{path} (after install)"))
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_types::HookState::*;

    #[test]
    fn reinstall_diff_is_empty() {
        let installed = merge(r#"{"model":"x"}"#).unwrap();
        assert_eq!(merge(&installed).unwrap(), installed);
        assert_eq!(diff("~/.claude/settings.json", &installed, &installed), "");
    }

    #[test]
    fn hook_state_from_check_output() {
        let out = |v: &str| format!("tmuxcanvas-hook: {v}\n");
        assert_eq!(hook_state(&out("none")), Missing);
        assert_eq!(hook_state(&out("0")), Outdated); // our hooks, script missing or unversioned
        assert_eq!(hook_state(&out(&VERSION.to_string())), Current);
        assert_eq!(hook_state(&out(&(VERSION + 1).to_string())), Current); // a newer app's
        // a remote shell that greets even non-interactive ssh sessions
        let banner = format!("Welcome to devbox!\n{}", out(&VERSION.to_string()));
        assert_eq!(hook_state(&banner), Current);
        assert_eq!(hook_state("garbage"), Missing);
        assert_eq!(hook_state(&format!("{VERSION}\n")), Missing); // no marker: not ours
        assert_eq!(hook_state(""), Missing);
    }

    #[test]
    fn settings_text_skips_a_banner() {
        assert_eq!(
            settings_text("tmuxcanvas-settings\n{\"a\":1}\n"),
            Some("{\"a\":1}\n")
        );
        assert_eq!(settings_text("Welcome!\ntmuxcanvas-settings\n"), Some(""));
        assert_eq!(settings_text("{\"a\":1}"), None);
    }

    /// FNV-1a, enough to notice an edit.
    fn fnv(s: &str) -> u64 {
        s.bytes().fold(0xcbf29ce484222325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        })
    }

    #[test]
    fn script_edits_bump_the_version() {
        // Hosts with an older script are offered "Update status hook" only if VERSION grows.
        // Changed the script? Bump VERSION (and the script's line 2), then update this pair.
        assert_eq!(
            (VERSION, fnv(SCRIPT), fnv(STATUSLINE), fnv(NOTES)),
            (
                10,
                16247522768292344457,
                5700309461604440747,
                14424335760202625887
            ),
            "a hook script changed: bump VERSION (and every script's line 2), then update this test"
        );
    }

    #[test]
    fn merge_into_empty() {
        let v: serde_json::Value = serde_json::from_str(&merge("").unwrap()).unwrap();
        let h = &v["hooks"];
        let groups: usize = h
            .as_object()
            .unwrap()
            .values()
            .map(|g| g.as_array().unwrap().len())
            .sum();
        assert_eq!(groups, 13);
        assert!(
            h["Stop"][0]["hooks"][0]["command"]
                .as_str()
                .unwrap()
                .ends_with("tmuxcanvas-status.sh done")
        );
    }

    #[test]
    fn merge_preserves_foreign_hooks() {
        let old = r#"{"model":"opus","hooks":{"PreToolUse":[{"matcher":"Edit","hooks":[{"type":"command","command":"lint.sh"}]}]}}"#;
        let v: serde_json::Value = serde_json::from_str(&merge(old).unwrap()).unwrap();
        assert_eq!(v["model"], "opus");
        assert_eq!(
            v["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            "lint.sh"
        );
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn pre_tool_use_has_no_matcher() {
        // Every tool's permission prompt needs its detail, so the hook runs for all tools.
        let v: serde_json::Value = serde_json::from_str(&merge("").unwrap()).unwrap();
        let pre = v["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 1);
        assert!(pre[0].get("matcher").is_none_or(|m| m == ""), "{pre:?}");
    }

    #[test]
    fn merge_is_idempotent() {
        let a = merge("{}").unwrap();
        assert_eq!(merge(&a).unwrap(), a);
    }

    #[test]
    fn invalid_json_is_refused() {
        assert!(matches!(
            merge("{ not json"),
            Err(MergeError::InvalidJson(_))
        ));
        assert_eq!(merge("[1]"), Err(MergeError::NotAnObject));
    }

    #[test]
    fn key_order_preserved() {
        let m = merge(r#"{"z":1,"a":2}"#).unwrap();
        assert!(m.find("\"z\"").unwrap() < m.find("\"a\"").unwrap());
    }

    #[test]
    fn write_settings_checks_length() {
        let s = write_settings(".claude-account2", 7, 42);
        assert!(s.contains("d=\"$HOME\"/'.claude-account2';"), "{s}");
        assert!(s.contains("-eq 42 ]"));
        assert!(s.contains("count=7 "));
        assert!(s.contains("readlink -f"));
        assert!(s.contains("tmuxcanvas-bak"));
    }

    #[test]
    fn diff_shows_additions() {
        let d = diff("~/.claude-a/settings.json", "{}\n", &merge("{}").unwrap());
        assert!(d.contains("+  \"hooks\""));
        assert!(d.contains("--- ~/.claude-a/settings.json (now)"), "{d}");
        assert!(
            d.contains("+++ ~/.claude-a/settings.json (after install)"),
            "{d}"
        );
    }

    #[test]
    fn idle_notices_end_the_turn() {
        let h = our_hooks().to_string();
        assert!(h.contains("idle_prompt") && !h.contains(" waiting"), "{h}");
        assert_eq!(
            our_hooks()["Notification"][1]["hooks"][0]["command"],
            json!("$HOME/.claude/hooks/tmuxcanvas-status.sh done")
        );
    }

    #[test]
    fn subagent_start_is_registered() {
        let hooks = our_hooks();
        let c = &hooks["SubagentStart"][0]["hooks"][0]["command"];
        assert!(
            c.as_str()
                .unwrap()
                .ends_with("tmuxcanvas-status.sh working"),
            "{c}"
        );
    }

    fn statusline(settings: &str) -> Value {
        let v: Value = serde_json::from_str(&merge(settings).unwrap()).unwrap();
        v["statusLine"].clone()
    }

    #[test]
    fn statusline_is_wrapped_and_keeps_keys() {
        let s = statusline(
            r#"{"statusLine":{"type":"command","command":"python3 /a/s.py","refreshInterval":3}}"#,
        );
        assert_eq!(
            s["command"],
            "$HOME/.claude/hooks/tmuxcanvas-statusline.sh --tee | {\npython3 /a/s.py\n}"
        );
        assert_eq!(s["refreshInterval"], 3);
        // the command is kept as written: no quoting layer to get wrong
        let s = statusline(r#"{"statusLine":{"type":"command","command":"echo 'hi' # note"}}"#);
        assert_eq!(s["command"], wrap_command("echo 'hi' # note"));
        assert!(
            s["command"]
                .as_str()
                .unwrap()
                .ends_with("\necho 'hi' # note\n}")
        );
    }

    #[test]
    fn wrapped_statusline_is_idempotent() {
        for x in [
            r#"{"statusLine":{"type":"command","command":"a 'b' \"$c\"","padding":0}}"#,
            "{}",
        ] {
            let once = merge(x).unwrap();
            assert_eq!(merge(&once).unwrap(), once);
        }
    }

    #[test]
    fn missing_statusline_gets_bare_wrapper() {
        assert_eq!(
            statusline("{}"),
            json!({"type": "command", "command": "$HOME/.claude/hooks/tmuxcanvas-statusline.sh"})
        );
    }

    #[test]
    fn non_command_statusline_untouched() {
        for line in [
            json!({"type": "static", "command": "x"}),
            json!("plain"),
            json!({"type": "command"}),
        ] {
            let s = json!({ "statusLine": line.clone() }).to_string();
            assert_eq!(statusline(&s), line);
        }
    }

    #[test]
    fn config_dirs_rejects_odd_names() {
        let out = "Welcome\ntmuxcanvas-dir: .claude\ntmuxcanvas-dir: .claude-account2\n\
                   tmuxcanvas-dir: .claude-$(rm -rf ~)\ntmuxcanvas-dir: ../x\n";
        assert_eq!(config_dirs(out), [".claude", ".claude-account2"]);
        // sorted after `.claude`, duplicates dropped; `.claude` is always there
        let out = "tmuxcanvas-dir: .claude-b\ntmuxcanvas-dir: .claude-a\ntmuxcanvas-dir: .claude-b\n\
                   tmuxcanvas-dir: .claude-\ntmuxcanvas-dir: .claude-x y\ntmuxcanvas-dir: .claudex\n";
        assert_eq!(config_dirs(out), [".claude", ".claude-a", ".claude-b"]);
    }

    #[test]
    #[should_panic(expected = "not a Claude config dir")]
    fn odd_dir_never_reaches_a_script() {
        read_settings(".claude-'; rm -rf ~; '");
    }

    #[test]
    fn hook_state_folds_dirs() {
        let out = |vs: &[&str]| {
            vs.iter()
                .map(|v| format!("tmuxcanvas-hook: {v}\n"))
                .collect::<String>()
        };
        let (cur, old) = (VERSION.to_string(), (VERSION - 1).to_string());
        let (cur, old) = (cur.as_str(), old.as_str());
        assert_eq!(hook_state(&out(&["none", "none"])), Missing);
        assert_eq!(hook_state(&out(&[cur, "none"])), Outdated);
        assert_eq!(hook_state(&out(&[cur, old])), Outdated);
        assert_eq!(hook_state(&out(&[cur, cur])), Current);
        assert_eq!(
            hook_state(&format!("Welcome!\n{}", out(&[cur, cur]))),
            Current
        );
    }
}
