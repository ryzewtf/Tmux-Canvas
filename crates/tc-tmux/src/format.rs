//! `list-panes -a` format and parser (spec §5.2, §5.3).

use tc_types::{
    AccountUsage, AgentStatus, HostId, Note, Question, SessionInfo, SessionKey, Subagent,
    UsageWindow, WindowInfo,
};

pub const PANE_FORMAT: &str = "#{session_id}\t#{session_name}\t#{window_id}\t#{window_index}\t#{window_name}\t#{window_active}\t#{pane_id}\t#{pane_active}\t#{window_width}\t#{window_height}\t#{pane_current_command}\t#{@agent_status}\t#{@agent_task}\t#{@agent_since}\t#{@agent_last}\t#{status}\t#{pane_current_path}\t#{session_group}\t#{alternate_on}\t#{@agent_tool}\t#{@agent_desc}\t#{@agent_q}\t#{@agent_subs}\t#{@agent_sock}\t#{@agent_recv}\t#{@tc_usage}\t#{@agent_note}\t#{?#{==:#{window-size},manual},manual,#{window_active_clients}}";

/// The first non-empty line `parse_panes` skips.
pub fn first_malformed(out: &str) -> Option<&str> {
    out.lines()
        .find(|l| !l.is_empty() && Pane::parse(l).is_none())
}

pub fn parse_panes(host: HostId, out: &str) -> Vec<SessionInfo> {
    let mut sessions: Vec<SessionInfo> = Vec::new();
    for line in out.lines().filter(|l| !l.is_empty()) {
        // Skipped quietly: the host loop warns once per streak (`first_malformed`).
        let Some(p) = Pane::parse(line) else {
            continue;
        };
        let i = match sessions.iter().position(|s| s.key.id == p.sid) {
            Some(i) => i,
            None => {
                sessions.push(SessionInfo {
                    key: SessionKey {
                        host,
                        id: p.sid.into(),
                    },
                    name: p.sname.into(),
                    cols: p.cols,
                    rows: p.rows,
                    windows: Vec::new(),
                    active_pane: p.pid.into(),
                    command: p.cmd.into(),
                    status: AgentStatus::None,
                    task: String::new(),
                    since: None,
                    last: String::new(),
                    urgent_pane: String::new(),
                    urgent_window: String::new(),
                    path: String::new(),
                    group: p.group.into(),
                    agents: 0,
                    alternate: false,
                    tool: String::new(),
                    desc: String::new(),
                    questions: Vec::new(),
                    subs: Vec::new(),
                    peer_socks: Vec::new(),
                    sized_elsewhere: false,
                    recv: Vec::new(),
                    note: None,
                });
                sessions.len() - 1
            }
        };
        let s = &mut sessions[i];
        if !s.windows.iter().any(|w| w.id == p.wid) {
            s.windows.push(WindowInfo {
                id: p.wid.into(),
                index: p.widx,
                name: p.wname.into(),
                active: p.wactive,
                cols: p.cols,
                rows: p.rows,
            });
        }
        if p.wactive && p.pactive {
            (
                s.cols,
                s.rows,
                s.active_pane,
                s.command,
                s.path,
                s.alternate,
                s.sized_elsewhere,
            ) = (
                p.cols,
                p.rows,
                p.pid.into(),
                p.cmd.into(),
                p.path.into(),
                p.alternate,
                p.sizers == "manual" || p.sizers.parse::<u16>().is_ok_and(|n| n > 1),
            );
        }
        let parsed = AgentStatus::parse(p.status);
        let agent = is_agent_command(p.cmd);
        if agent {
            s.subs.extend(parse_subs(p.subs));
            if !p.sock.is_empty() {
                s.peer_socks.push(p.sock.into());
            }
            if let Some((from, rest)) = p.recv.split_once(' ') {
                s.recv.push((from.into(), rest.into()));
            }
            if s.note.is_none() {
                s.note = parse_note(p.note);
            }
        }
        if agent && parsed != AgentStatus::None {
            s.agents = s.agents.saturating_add(1);
        }
        let status = match parsed {
            _ if agent => parsed,
            AgentStatus::None | AgentStatus::Done => AgentStatus::None,
            // A live status on a non-agent command: the agent died without SessionEnd.
            _ => AgentStatus::Exited,
        };
        if status > s.status {
            let last = clip(p.last, LAST_CHARS);
            let (task, tool, desc, questions) = if agent {
                (
                    clip(&clean_task(p.task), TASK_CHARS),
                    clip(p.tool, TOOL_CHARS),
                    clip(p.desc, DESC_CHARS),
                    parse_questions(p.q),
                )
            } else {
                // The agent is gone: its tool and questions are stale; its last reply isn't.
                (
                    "Agent exited".to_string(),
                    String::new(),
                    String::new(),
                    Vec::new(),
                )
            };
            (s.tool, s.desc, s.questions) = (tool, desc, questions);
            (
                s.status,
                s.task,
                s.since,
                s.last,
                s.urgent_pane,
                s.urgent_window,
            ) = (status, task, p.since, last, p.pid.into(), p.wid.into());
        }
    }
    for s in &mut sessions {
        s.windows.sort_by_key(|w| w.index);
    }
    // Grouped sessions share windows; show each group once, as its leader.
    let leaders: Vec<String> = sessions
        .iter()
        .filter(|s| !s.group.is_empty())
        .filter_map(|s| group_leader(&sessions, &s.group))
        .collect();
    sessions.retain(|s| s.group.is_empty() || leaders.contains(&s.key.id));
    sessions.sort_by(|a, b| (&a.name, &a.key.id).cmp(&(&b.name, &b.key.id)));
    sessions
}

/// The session named like the group, else the one with the lowest `$n` id.
fn group_leader(sessions: &[SessionInfo], group: &str) -> Option<String> {
    let members = || sessions.iter().filter(|s| s.group == group);
    let num = |s: &&SessionInfo| s.key.id.trim_start_matches('$').parse().unwrap_or(u64::MAX);
    let leader = members().find(|s| s.name == group);
    leader
        .or_else(|| members().min_by_key(num))
        .map(|s| s.key.id.clone())
}

/// One `PANE_FORMAT` line.
struct Pane<'a> {
    sid: &'a str,
    sname: &'a str,
    wid: &'a str,
    widx: u32,
    wname: &'a str,
    wactive: bool,
    pid: &'a str,
    pactive: bool,
    cols: u16,
    rows: u16,
    cmd: &'a str,
    status: &'a str,
    task: &'a str,
    since: Option<u64>,
    last: &'a str,
    path: &'a str,
    group: &'a str,
    alternate: bool,
    tool: &'a str,
    desc: &'a str,
    q: &'a str,
    subs: &'a str,
    sock: &'a str,
    recv: &'a str,
    usage: &'a str,
    note: &'a str,
    /// "manual" (`resize-window`) or how many clients show the window.
    sizers: &'a str,
}

impl<'a> Pane<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let f: Vec<&str> = line.split('\t').collect();
        let [
            sid,
            sname,
            wid,
            widx,
            wname,
            wactive,
            pid,
            pactive,
            cols,
            rows,
            cmd,
            status,
            task,
            since,
            last,
            status_lines,
            path,
            group,
            alternate,
            tool,
            desc,
            q,
            subs,
            sock,
            recv,
            usage,
            note,
            sizers,
        ] = f[..]
        else {
            return None;
        };
        Some(Pane {
            sid,
            sname,
            wid,
            widx: widx.parse().ok()?,
            wname,
            wactive: wactive == "1",
            pid,
            pactive: pactive == "1",
            cols: cols.parse().ok()?,
            // Client size: tmux sizes the window from a sole ignore-size client anyway.
            rows: rows
                .parse::<u16>()
                .ok()?
                .saturating_add(status_line_count(status_lines)),
            cmd,
            status,
            task,
            since: since.parse().ok(),
            last,
            path,
            group,
            alternate: alternate == "1",
            tool,
            desc,
            q,
            subs,
            sock,
            recv,
            usage,
            note,
            sizers,
        })
    }
}

/// `@agent_note`: `<tag>␟<line>`; no tag means no note.
pub fn parse_note(s: &str) -> Option<Note> {
    let (tag, line) = s.split_once('\u{241f}')?;
    let tag = clip(tag, 20);
    (!tag.is_empty()).then(|| Note {
        tag,
        line: clip(line, 240),
    })
}

/// `#{status}`: "on" = 1 line, "off" = 0, "2".."5" = that many.
fn status_line_count(s: &str) -> u16 {
    match s {
        "off" => 0,
        _ => s.parse().ok().filter(|n| *n <= 5).unwrap_or(1),
    }
}

/// `@agent_subs`: `<id>/<type>/<start>[/<end>]` entries split by spaces; malformed ones are skipped.
pub fn parse_subs(s: &str) -> Vec<Subagent> {
    s.split(' ')
        .filter_map(|e| {
            let f: Vec<&str> = e.split('/').collect();
            let (id, kind, start, end) = match f[..] {
                [id, kind, start] => (id, kind, start, None),
                [id, kind, start, end] => (id, kind, start, Some(end.parse().ok()?)),
                _ => return None,
            };
            (!id.is_empty()).then_some(Subagent {
                id: id.into(),
                kind: kind.into(),
                start: start.parse().ok()?,
                end,
            })
        })
        .collect()
}

/// `@tc_usage`: `<name>:<p5>:<r5>:<p7>:<r7>:<seen>` entries split by spaces; "claude" first,
/// then by name. A window needs both fields; an entry with no window or a bad `seen` is skipped.
pub fn parse_usage(s: &str) -> Vec<AccountUsage> {
    let window = |p: &str, r: &str| {
        Some(UsageWindow {
            pct: p.parse().ok()?,
            resets: r.parse().ok()?,
        })
    };
    let mut v: Vec<AccountUsage> = s
        .split(' ')
        .filter_map(|e| {
            let [name, p5, r5, p7, r7, seen] = e.split(':').collect::<Vec<_>>()[..] else {
                return None;
            };
            let (five, week) = (window(p5, r5), window(p7, r7));
            (!name.is_empty() && (five.is_some() || week.is_some())).then_some(AccountUsage {
                name: name.into(),
                five,
                week,
                seen: seen.parse().ok()?,
            })
        })
        .collect();
    v.sort_by(|a, b| (a.name != "claude", &a.name).cmp(&(b.name != "claude", &b.name)));
    v
}

/// `@tc_usage` is global: read it from the first valid line.
pub fn usage_from_panes(out: &str) -> Vec<AccountUsage> {
    out.lines()
        .find_map(Pane::parse)
        .map_or_else(Vec::new, |p| parse_usage(p.usage))
}

/// The hook cuts by bytes (4 per char of these); the app shows at most this many chars.
const TASK_CHARS: usize = 120;
const LAST_CHARS: usize = 600;
const TOOL_CHARS: usize = 480;
const DESC_CHARS: usize = 240;

/// `@agent_q`: questions split by `␞`, fields by `␟` (`M␟question␟label…`, `M` = 1 for
/// multi-select). A chunk with under 2 fields or a flag other than 0/1 is skipped.
pub fn parse_questions(s: &str) -> Vec<Question> {
    s.trim_end_matches('\u{FFFD}')
        .split('␞')
        .filter_map(|chunk| {
            let mut f = chunk.split('␟');
            let multi = match f.next()? {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            let text = f.next()?.to_string();
            Some(Question {
                text,
                multi,
                options: f.map(str::to_string).collect(),
            })
        })
        .collect()
}

/// At most `n` chars, without the U+FFFD a byte cut through a multibyte char decodes to.
fn clip(s: &str, n: usize) -> String {
    s.trim_end_matches('\u{FFFD}').chars().take(n).collect()
}

/// A task as shown on cards and toasts. A finished background command reaches Claude as a
/// synthetic `<task-notification>` prompt; older hooks (and this hook before 2026-12-11) stored
/// it raw and cut at 120 chars. Show its summary, or a plain phrase when the summary was cut.
/// Other XML-like wrappers (e.g. `<cross-session-message from=…>`) are stripped.
pub fn clean_task(task: &str) -> String {
    if let Some(rest) = task.strip_prefix("<task-notification>") {
        return rest
            .split_once("<summary>")
            .and_then(|(_, s)| s.split_once("</summary>"))
            .map(|(s, _)| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("Background task finished")
            .to_string();
    }
    let mut text = task.trim();
    let mut tag = "";
    while let Some(open) = text.strip_prefix('<') {
        let Some(end) = open.find('>') else { break };
        tag = open[..end].split_whitespace().next().unwrap_or("");
        let after = &open[end + 1..];
        let close = format!("</{tag}>");
        text = match after.find(&close) {
            // The element is the whole text: keep its inner text.
            Some(i) if after[i + close.len()..].trim().is_empty() => &after[..i],
            Some(i) => &after[i + close.len()..],
            None => after,
        }
        .trim();
    }
    if !text.is_empty() {
        text.to_string()
    } else if tag == "cross-session-message" {
        "Message from another session".to_string()
    } else {
        task.to_string()
    }
}

/// `claude` or a bare version like `2.1.341` (Claude's binary is named by its version).
pub fn is_agent_command(cmd: &str) -> bool {
    if cmd == "claude" {
        return true;
    }
    let parts: Vec<&str> = cmd.split('.').collect();
    (2..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_types::AgentStatus;

    // Field order: session_id session_name window_id window_index window_name window_active
    //              pane_id pane_active window_width window_height cmd @agent_status @agent_task
    //              @agent_since [@agent_last] status [pane_current_path session_group]
    //              [alternate_on]
    /// A full line with empty `@agent_last`, path and group, not in the alternate screen.
    fn line(f: [&str; 15]) -> String {
        full(f, "", "", "")
    }

    fn line_last(f: [&str; 15], last: &str) -> String {
        full(f, last, "", "")
    }

    fn full(f: [&str; 15], last: &str, path: &str, group: &str) -> String {
        with_tail(f, last, path, group, ["", "", ""])
    }

    /// `tail` = `@agent_tool @agent_desc @agent_q`.
    fn with_tail(f: [&str; 15], last: &str, path: &str, group: &str, tail: [&str; 3]) -> String {
        with_new(f, last, path, group, tail, ["", "", "", "", ""])
    }

    /// `new` = `@agent_subs @agent_sock @agent_recv @tc_usage @agent_note`.
    fn with_new(
        f: [&str; 15],
        last: &str,
        path: &str,
        group: &str,
        tail: [&str; 3],
        new: [&str; 5],
    ) -> String {
        let mut v = f.to_vec();
        v.insert(14, last);
        v.extend([path, group, "0"]);
        v.extend(tail);
        v.extend(new);
        v.push("1");
        v.join("\t")
    }

    fn pane_with(cmd: &str, pid: &str, new: [&str; 5]) -> String {
        let f = [
            "$0", "s", "@0", "0", "w", "1", pid, "1", "80", "24", cmd, "working", "t", "5", "off",
        ];
        with_new(f, "", "", "", ["", "", ""], new)
    }

    #[test]
    fn subs_parse_running_and_ended() {
        let v = parse_subs("a1/Explore/100 a2/worker-opus/90/120 bad");
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].id.as_str(), v[0].end), ("a1", None));
        assert_eq!((v[1].kind.as_str(), v[1].end), ("worker-opus", Some(120)));
    }

    #[test]
    fn subs_join_across_agent_panes() {
        let out = [
            pane_with("claude", "%0", ["a/X/1", "", "", "", ""]),
            pane_with("claude", "%1", ["b/Y/2/3", "", "", "", ""]),
            pane_with("zsh", "%2", ["z/Z/4", "", "", "", ""]),
        ]
        .join("\n");
        let ids: Vec<_> = parse_panes(1, &out)[0]
            .subs
            .iter()
            .map(|s| s.id.clone())
            .collect();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn peer_fields_parse() {
        let out = pane_with(
            "claude",
            "%0",
            ["", "/run/x/1.sock", "uds:/run/x/2.sock 170 p-7", "", ""],
        );
        let s = &parse_panes(1, &out)[0];
        assert_eq!(s.peer_socks, ["/run/x/1.sock"]);
        assert_eq!(
            s.recv,
            [("uds:/run/x/2.sock".to_string(), "170 p-7".to_string())]
        );
    }

    #[test]
    fn usage_parses_and_orders() {
        let u = parse_usage(
            "account2:88:1700000000:31:1700500000:1699990000 claude:42.5:1:67:2:3 junk",
        );
        let names: Vec<_> = u.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["claude", "account2"]);
        assert_eq!(u[0].five.as_ref().unwrap().pct, 42.5);
        let out = pane_with("zsh", "%0", ["", "", "", "claude:42:1:::3", ""]);
        assert_eq!(usage_from_panes(&out).len(), 1);
    }

    #[test]
    fn usage_missing_window_is_none() {
        let u = parse_usage("claude:42:1:::3");
        assert!(u[0].five.is_some() && u[0].week.is_none());
    }

    #[test]
    fn sized_elsewhere_from_the_active_window() {
        let with = |sizers: &str| {
            let l = pane_with("zsh", "%0", ["", "", "", "", ""]);
            format!("{}\t{sizers}", l.strip_suffix("\t1").unwrap())
        };
        let elsewhere = |sizers| parse_panes(0, &with(sizers))[0].sized_elsewhere;
        assert!(!elsewhere("1"), "only our tile");
        assert!(!elsewhere("0"), "no client yet");
        assert!(elsewhere("2"), "another client shows the window");
        assert!(elsewhere("manual"), "resize-window");
    }

    #[test]
    fn new_fields_empty_parse_to_empty() {
        let out = pane_with("claude", "%0", ["", "", "", "", ""]);
        assert_eq!(out.split('\t').count(), 28);
        let s = &parse_panes(1, &out)[0];
        assert!(s.subs.is_empty() && s.peer_socks.is_empty() && s.recv.is_empty());
        assert!(usage_from_panes(&out).is_empty());
    }

    #[test]
    fn note_parses_tag_and_line() {
        assert_eq!(
            parse_note("Heads up\u{241f}No backup"),
            Some(Note {
                tag: "Heads up".into(),
                line: "No backup".into()
            })
        );
        assert_eq!(
            parse_note("Heads up\u{241f}"),
            Some(Note {
                tag: "Heads up".into(),
                line: String::new()
            })
        );
        assert_eq!(parse_note(""), None);
        assert_eq!(parse_note("\u{241f}x"), None);
        assert_eq!(parse_note("no separator"), None);
    }

    #[test]
    fn note_needs_a_live_agent() {
        let note = "Heads up\u{241f}No backup";
        let of = |cmd| {
            parse_panes(1, &pane_with(cmd, "%0", ["", "", "", "", note]))[0]
                .note
                .clone()
        };
        assert!(of("claude").is_some());
        assert_eq!(of("zsh"), None);
    }

    #[test]
    fn first_agent_pane_with_a_note_wins() {
        let out = [
            pane_with("claude", "%0", ["", "", "", "", ""]),
            pane_with("claude", "%1", ["", "", "", "", "Heads up\u{241f}second"]),
            pane_with("claude", "%2", ["", "", "", "", "Heads up\u{241f}third"]),
        ]
        .join("\n");
        let n = parse_panes(1, &out)[0].note.clone().unwrap();
        assert_eq!(n.line, "second");
    }

    fn asking_line(tool: &str, desc: &str, q: &str) -> String {
        let f = [
            "$0", "s", "@0", "0", "w", "1", "%0", "1", "80", "24", "claude", "asking", "t", "5",
            "off",
        ];
        with_tail(f, "", "", "", [tool, desc, q])
    }

    fn exited_line_with_last(last: &str) -> String {
        let f = [
            "$0", "s", "@0", "0", "w", "1", "%0", "1", "80", "24", "zsh", "working", "t", "5",
            "off",
        ];
        line_last(f, last)
    }

    #[test]
    fn questions_parse_and_skip_junk() {
        let q = parse_questions("0␟Which auth?␟OAuth␟API key␞1␟Which checks?␟clippy␞x␟bad␞");
        assert_eq!(
            q,
            vec![
                Question {
                    text: "Which auth?".into(),
                    multi: false,
                    options: vec!["OAuth".into(), "API key".into()]
                },
                Question {
                    text: "Which checks?".into(),
                    multi: true,
                    options: vec!["clippy".into()]
                },
            ]
        );
        assert!(parse_questions("").is_empty());
    }

    #[test]
    fn urgent_pane_brings_tool_desc_and_questions() {
        let s = &parse_panes(1, &asking_line("Bash: cargo b", "Build it", "0␟Q?␟A␟B"))[0];
        assert_eq!(
            (s.tool.as_str(), s.desc.as_str()),
            ("Bash: cargo b", "Build it")
        );
        assert_eq!(s.questions[0].options, ["A", "B"]);
    }

    #[test]
    fn exited_keeps_the_last_reply() {
        // a non-agent command with a live status → Exited; `last` is kept, not cleared
        let s = &parse_panes(1, &exited_line_with_last("Re-running the job."))[0];
        assert_eq!(
            (s.status, s.last.as_str()),
            (AgentStatus::Exited, "Re-running the job.")
        );
    }

    /// `(session_id, session_name, window_id, window_active, pane_id, pane_active, cmd, status)`.
    type P<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
    );

    fn pane(p: P<'_>, path: &str, group: &str) -> String {
        let (sid, name, wid, wact, pid, pact, cmd, status) = p;
        let widx = wid.trim_start_matches('@');
        full(
            [
                sid, name, wid, widx, "w", wact, pid, pact, "80", "24", cmd, status, "t", "7",
                "off",
            ],
            "",
            path,
            group,
        )
    }

    #[test]
    fn first_malformed_finds_the_bad_line() {
        let good = pane(("$0", "s", "@1", "1", "%1", "1", "zsh", ""), "", "");
        assert_eq!(
            first_malformed(&format!("{good}\ngarbage\n")),
            Some("garbage")
        );
        assert_eq!(first_malformed(&format!("{good}\n\n")), None);
    }

    #[test]
    fn urgent_pane_is_recorded() {
        let out = [
            pane(("$0", "s", "@1", "1", "%1", "1", "zsh", ""), "", ""),
            pane(
                ("$0", "s", "@2", "0", "%2", "1", "claude", "asking"),
                "",
                "",
            ),
        ]
        .join("\n");
        let s = &parse_panes(0, &out)[0];
        assert_eq!(s.status, AgentStatus::Asking);
        assert_eq!(
            (s.urgent_pane.as_str(), s.urgent_window.as_str()),
            ("%2", "@2")
        );
        assert_eq!(s.active_pane, "%1");
        assert_eq!(s.agents, 1);
    }

    #[test]
    fn dead_agent_shows_exited() {
        let out = pane(("$0", "s", "@0", "1", "%0", "1", "zsh", "working"), "", "");
        let s = &parse_panes(0, &out)[0];
        assert_eq!(s.status, AgentStatus::Exited);
        assert_eq!((s.task.as_str(), s.since), ("Agent exited", Some(7)));
        assert_eq!((s.urgent_pane.as_str(), s.agents), ("%0", 0));
        let out = pane(("$0", "s", "@0", "1", "%0", "1", "zsh", "done"), "", "");
        assert_eq!(parse_panes(0, &out)[0].status, AgentStatus::None);
    }

    #[test]
    fn node_is_not_an_agent() {
        assert!(!is_agent_command("node"));
        assert!(is_agent_command("claude"));
        assert!(is_agent_command("2.1.341"));
    }

    #[test]
    fn two_agents_are_counted() {
        let out = [
            pane(
                ("$0", "s", "@0", "1", "%0", "1", "claude", "working"),
                "",
                "",
            ),
            pane(
                ("$0", "s", "@0", "1", "%1", "0", "claude", "asking"),
                "",
                "",
            ),
        ]
        .join("\n");
        let s = &parse_panes(0, &out)[0];
        assert_eq!((s.agents, s.status), (2, AgentStatus::Asking));
    }

    #[test]
    fn grouped_sessions_collapse_to_the_group_leader() {
        let out = [
            pane(
                ("$2", "main-1", "@1", "1", "%1", "1", "zsh", ""),
                "",
                "main",
            ),
            pane(("$1", "main", "@1", "1", "%1", "1", "zsh", ""), "", "main"),
        ]
        .join("\n");
        let s = parse_panes(0, &out);
        let ids: Vec<_> = s.iter().map(|s| s.key.id.as_str()).collect();
        assert_eq!(ids, ["$1"]);
        // No session named like the group: the lowest id wins.
        let out = [
            pane(("$10", "a", "@1", "1", "%1", "1", "zsh", ""), "", "g"),
            pane(("$9", "b", "@1", "1", "%1", "1", "zsh", ""), "", "g"),
            pane(("$3", "c", "@3", "1", "%3", "1", "zsh", ""), "", ""),
        ]
        .join("\n");
        let s = parse_panes(0, &out);
        let ids: Vec<_> = s.iter().map(|s| s.key.id.as_str()).collect();
        assert_eq!(ids, ["$9", "$3"]);
    }

    #[test]
    fn path_comes_from_the_active_pane() {
        let out = [
            pane(("$0", "s", "@0", "0", "%0", "1", "zsh", ""), "/tmp", ""),
            pane(("$0", "s", "@1", "1", "%1", "0", "zsh", ""), "/srv", ""),
            pane(
                ("$0", "s", "@1", "1", "%2", "1", "zsh", ""),
                "/home/u/proj",
                "",
            ),
        ]
        .join("\n");
        assert_eq!(parse_panes(0, &out)[0].path, "/home/u/proj");
    }

    #[test]
    fn alternate_comes_from_the_active_pane() {
        let alt = |l: String| {
            format!(
                "{}\t1\t\t\t\t\t\t\t\t\t1",
                l.strip_suffix("\t0\t\t\t\t\t\t\t\t\t1").unwrap()
            )
        };
        let out = [
            alt(pane(("$0", "s", "@0", "0", "%0", "1", "less", ""), "", "")),
            pane(("$0", "s", "@1", "1", "%1", "1", "zsh", ""), "", ""),
            alt(pane(("$1", "t", "@2", "1", "%2", "0", "vim", ""), "", "")),
            pane(("$1", "t", "@2", "1", "%3", "1", "zsh", ""), "", ""),
            alt(pane(("$2", "u", "@3", "1", "%4", "1", "vim", ""), "", "")),
        ]
        .join("\n");
        let s = parse_panes(0, &out);
        let alts: Vec<_> = s.iter().map(|s| (s.name.as_str(), s.alternate)).collect();
        assert_eq!(alts, [("s", false), ("t", false), ("u", true)]);
    }

    #[test]
    fn cross_session_wrapper_is_stripped() {
        let msg = "<cross-session-message from=\"uds:/run/x.sock\">Ship it</cross-session-message>";
        assert_eq!(clean_task(msg), "Ship it");
        assert_eq!(
            clean_task("<cross-session-message from=\"x\">"),
            "Message from another session"
        );
        assert_eq!(clean_task("<note>aside</note> fix it"), "fix it");
        assert_eq!(clean_task("plain"), "plain");
    }

    fn fixture() -> String {
        [
            line([
                "$1", "zeta", "@1", "1", "editor", "0", "%1", "1", "80", "24", "vim", "", "", "",
                "off",
            ]),
            line([
                "$1", "zeta", "@2", "0", "shell", "1", "%2", "0", "120", "40", "zsh", "", "", "",
                "off",
            ]),
            line([
                "$1",
                "zeta",
                "@2",
                "0",
                "shell",
                "1",
                "%3",
                "1",
                "120",
                "40",
                "claude",
                "working",
                "fix tests",
                "1700",
                "off",
            ]),
            line([
                "$0", "alpha", "@0", "0", "main", "1", "%0", "1", "100", "30", "bash", "", "", "",
                "off",
            ]),
        ]
        .join("\n")
            + "\n"
    }

    #[test]
    fn parses_sessions_windows_and_status() {
        let s = parse_panes(2, &fixture());
        let names: Vec<_> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["alpha", "zeta"]);
        let (a, z) = (&s[0], &s[1]);
        assert_eq!(a.key.host, 2);
        assert_eq!(a.key.id, "$0");
        assert_eq!(
            (a.cols, a.rows, a.active_pane.as_str(), a.command.as_str()),
            (100, 30, "%0", "bash")
        );
        assert_eq!(a.status, AgentStatus::None);
        assert_eq!((a.task.as_str(), a.since), ("", None));
        let wins: Vec<_> = z
            .windows
            .iter()
            .map(|w| (w.id.as_str(), w.index, w.name.as_str(), w.active))
            .collect();
        assert_eq!(wins, [("@2", 0, "shell", true), ("@1", 1, "editor", false)]);
        assert_eq!(
            (z.cols, z.rows, z.active_pane.as_str(), z.command.as_str()),
            (120, 40, "%3", "claude")
        );
        assert_eq!(z.status, AgentStatus::Working);
        assert_eq!((z.task.as_str(), z.since), ("fix tests", Some(1700)));
    }

    #[test]
    fn rows_include_status_lines() {
        for (status, rows) in [("on", 25), ("off", 24), ("2", 26)] {
            let out = line([
                "$0", "s", "@0", "0", "w", "1", "%0", "1", "80", "24", "zsh", "", "", "", status,
            ]);
            let s = &parse_panes(0, &out)[0];
            assert_eq!((s.cols, s.rows), (80, rows), "status {status}");
            assert_eq!((s.windows[0].cols, s.windows[0].rows), (80, rows));
        }
    }

    #[test]
    fn stale_status_ignored_when_not_claude() {
        let out = line([
            "$0",
            "s",
            "@0",
            "0",
            "w",
            "1",
            "%0",
            "1",
            "80",
            "24",
            "zsh",
            "done",
            "Allow Bash?",
            "5",
            "off",
        ]);
        let s = parse_panes(0, &out);
        assert_eq!(s[0].status, AgentStatus::None);
        assert_eq!((s[0].task.as_str(), s[0].since), ("", None));
    }

    #[test]
    fn precedence_across_panes() {
        let out = [
            line([
                "$0", "s", "@0", "0", "w", "1", "%0", "1", "80", "24", "claude", "working",
                "build", "1", "off",
            ]),
            line([
                "$0",
                "s",
                "@0",
                "0",
                "w",
                "1",
                "%1",
                "0",
                "80",
                "24",
                "claude",
                "asking",
                "Allow Bash?",
                "2",
                "off",
            ]),
            line([
                "$0", "s", "@0", "0", "w", "1", "%2", "0", "80", "24", "node", "done", "old", "3",
                "off",
            ]),
        ]
        .join("\n");
        let s = parse_panes(0, &out);
        assert_eq!(s[0].status, AgentStatus::Asking);
        assert_eq!((s[0].task.as_str(), s[0].since), ("Allow Bash?", Some(2)));
    }

    #[test]
    fn agent_last_comes_from_the_urgent_pane() {
        let pane = |id, status, since| {
            [
                "$0", "s", "@0", "0", "w", "1", id, "1", "80", "24", "claude", status, "t", since,
                "off",
            ]
        };
        let out = [
            line_last(pane("%0", "done", "1"), "A"),
            line_last(pane("%1", "asking", "2"), "B"),
        ]
        .join("\n");
        let s = parse_panes(0, &out);
        assert_eq!(s[0].status, AgentStatus::Asking);
        assert_eq!(s[0].last, "B");
        // a reply on a pane that's no longer an agent is stale
        let mut shell = pane("%0", "done", "1");
        shell[10] = "zsh";
        assert_eq!(parse_panes(0, &line_last(shell, "old"))[0].last, "");
    }

    #[test]
    fn hook_text_is_clipped_by_chars_without_a_split_char() {
        // The hook cuts bytes; a multibyte char cut in two arrives as U+FFFD (lossy decode).
        let task = format!("{}\u{FFFD}", "é".repeat(130));
        let last = format!("{}\u{FFFD}", "字".repeat(700));
        let p = [
            "$0", "s", "@0", "0", "w", "1", "%0", "1", "80", "24", "claude", "done", &task, "1",
            "off",
        ];
        let s = &parse_panes(0, &line_last(p, &last))[0];
        assert_eq!(s.task, "é".repeat(120));
        assert_eq!(s.last, "字".repeat(600));
        let p = [
            "$0",
            "s",
            "@0",
            "0",
            "w",
            "1",
            "%0",
            "1",
            "80",
            "24",
            "claude",
            "done",
            "ok\u{FFFD}",
            "1",
            "off",
        ];
        assert_eq!(parse_panes(0, &line_last(p, "fine"))[0].task, "ok");
    }

    #[test]
    fn task_notification_shows_its_summary() {
        // As stored by the old hook: cut at 120 chars, before the summary.
        let cut = "<task-notification> <task-id>baxzkf9fg</task-id> <tool-use-id>toolu_01PEHFHg4VtjKSrPzu1vLoXj</tool-use-id> <output-file>";
        assert_eq!(clean_task(cut), "Background task finished");
        let full = "<task-notification> <task-id>x</task-id> <summary>Background command \"sleep\" completed (exit code 0)</summary> </task-notification>";
        assert_eq!(
            clean_task(full),
            "Background command \"sleep\" completed (exit code 0)"
        );
        assert_eq!(clean_task("fix the tests"), "fix the tests");
    }

    #[test]
    fn version_named_binary_counts() {
        assert!(is_agent_command("2.1.341"));
        assert!(is_agent_command("claude"));
        assert!(!is_agent_command("2.1.341x"));
        assert!(!is_agent_command("bash"));
    }

    #[test]
    fn malformed_line_skipped() {
        let bad = line([
            "$9", "bad", "@9", "0", "w", "1", "%9", "1", "80", "24", "zsh", "", "", "", "off",
        ]);
        let bad = bad.strip_suffix("\t\t\t0\t\t\t\t\t\t\t\t\t1").unwrap(); // 16 fields: the pre-path/group format
        let out = [
            line([
                "$0", "ok", "@0", "0", "w", "1", "%0", "1", "80", "24", "zsh", "", "", "", "off",
            ]),
            bad.into(),
        ]
        .join("\n");
        let s = parse_panes(0, &out);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "ok");
    }
}
