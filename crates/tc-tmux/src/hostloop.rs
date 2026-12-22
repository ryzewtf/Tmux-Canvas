//! One thread per host: probe, control-mode client, commands (spec §5.2, §5.3, §5.6).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, after, bounded, never, select, unbounded};
use tc_hook::{
    CHECK_HOOK, LIST_DIRS, NOTES, RUN_NOTES, SCRIPT, STATUSLINE, config_dirs, hook_state,
    install_script, read_settings, settings_text, write_settings,
};
use tc_types::{
    AccountUsage, HostId, HostState, HostView, SessionInfo, SessionKey, TmuxCmd, TmuxEvent,
};

use crate::{
    CtlItem, CtlParser, HostSpec, PANE_FORMAT, SshOpts, classify, control_session_may_self_destroy,
    first_malformed, hidden_failure, parse_panes, shell_quote, tmux_line, usage_from_panes,
};

pub const POLL: Duration = Duration::from_secs(1); // [call] spec "about once a second"
/// How often the host's notes script looks for "You should know" cards.
const NOTES_POLL: Duration = Duration::from_secs(3);
pub const IDLE_POLL: Duration = Duration::from_secs(3); // [call] hosts with tmux but no sessions
pub const BACKOFF: [u64; 8] = [1, 2, 5, 10, 30, 60, 120, 300]; // secs, offline auto-retry
/// Needs auth, host key changed, no tmux, too old: BatchMode probes never prompt, so a quiet
/// re-check is free and notices a fix made outside the app.
pub const ATTENTION_POLL: Duration = Duration::from_secs(30);
/// The control client's own session, so killing any user session never ends the client.
const HIDDEN: &str = "__tmuxcanvas";
const TIMED_OUT: &str = "timed out";
/// The only keys `TmuxCmd::Answer` may type: a click never types free text.
/// Seconds between two keys of one answer: Claude Code drops keys sent in one burst.
const ANSWER_GAP: &str = "0.4";
const ANSWER_KEYS: [&str; 15] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "Enter", "Tab", "Space", "Up", "Down", "Escape",
];
/// The options the hook scripts set; `TmuxCmd::ClearStatus` unsets them all.
const AGENT_OPTS: [&str; 15] = [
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
    "@agent_subs",
    "@agent_sock",
    "@agent_recv",
    "@agent_idle",
];

pub(crate) fn run_host(
    spec: HostSpec,
    opts: SshOpts,
    new_size: (u16, u16),
    rx: Receiver<TmuxCmd>,
    tx: Sender<TmuxEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let secs = u64::from(opts.connect_timeout) + 5;
    // A slow host's first connect (ssh handshake + shell startup) may outlast the poll's limit.
    let probe_timeout = Duration::from_secs(secs.max(30));
    let (done, done_rx) = unbounded();
    let mut h = Host {
        j: Jobs {
            spec,
            opts,
            new_size,
            tx,
            wake,
            timeout: Duration::from_secs(secs),
            planned_old: Arc::default(),
            done,
        },
        rx,
        done_rx,
        last: None,
        backoff: 0,
        clipboard_checked: false,
        poll_failed: false,
        bad_line_warned: false,
    };
    // Probing is shown on start, Retry and client loss; silent re-probes keep the frame still.
    let mut show_probing = true;
    loop {
        if show_probing {
            // Keep the last sessions so tiles survive a reconnect.
            let sessions = h.last.as_ref().map(|v| v.sessions.clone());
            h.view(HostState::Probing, sessions.unwrap_or_default(), vec![]);
        }
        let out = run(h.j.spec.probe(&h.j.opts), None, probe_timeout);
        let mut state = if out.code.is_none() && out.stderr == TIMED_OUT {
            let s = probe_timeout.as_secs();
            HostState::Offline {
                error: format!("timed out after {s}s — raise [ssh] connect_timeout for slow hosts"),
            }
        } else {
            classify(out.code, &out.stdout, &out.stderr)
        };
        if !matches!(state, HostState::Offline { .. }) {
            h.backoff = 0;
        }
        if state == HostState::Online
            && let Some(e) = hidden_failure(&out.stdout)
        {
            let e = if e.is_empty() {
                "couldn't create the control session"
            } else {
                e
            };
            state = HostState::Offline { error: e.into() };
        }
        if state == HostState::Online {
            match h.online(control_session_may_self_destroy(&out.stdout)) {
                Ok(Flow::Quit) => return,
                Ok(_) => {
                    show_probing = true;
                    continue;
                }
                Err(error) => state = HostState::Offline { error },
            }
        }
        let wait = wait_for(&state, &mut h.backoff);
        let idle = state == HostState::Idle;
        h.view(state, vec![], vec![]);
        match h.wait(wait, idle) {
            Flow::Quit => return,
            Flow::Retry => show_probing = true,
            _ => show_probing = false,
        }
    }
}

/// How long to wait before re-probing after a probe that found `state`; `None` = only on a
/// command. Each Offline wait backs off one step further.
fn wait_for(state: &HostState, backoff: &mut usize) -> Option<Duration> {
    match state {
        HostState::Idle => Some(IDLE_POLL),
        HostState::Offline { .. } => {
            let secs = BACKOFF[(*backoff).min(BACKOFF.len() - 1)];
            *backoff += 1;
            Some(Duration::from_secs(secs))
        }
        HostState::NeedsAuth
        | HostState::HostKeyChanged
        | HostState::NoTmux
        | HostState::TooOld { .. } => Some(ATTENTION_POLL),
        HostState::Online | HostState::Probing => None,
    }
}

/// Drops the control client's own session.
fn visible(mut sessions: Vec<SessionInfo>) -> Vec<SessionInfo> {
    sessions.retain(|s| s.name != HIDDEN);
    sessions
}

#[derive(PartialEq)]
enum Flow {
    Stay,
    Reprobe,
    Retry,
    Quit,
}

struct Host {
    j: Jobs,
    rx: Receiver<TmuxCmd>,
    /// A job created a session: poll (or re-probe) now.
    done_rx: Receiver<()>,
    last: Option<HostView>,
    backoff: usize,
    clipboard_checked: bool,
    /// The last poll failed: log a failure once per streak.
    poll_failed: bool,
    /// The last poll had a malformed line, already logged.
    bad_line_warned: bool,
}

/// (config dir, settings.json as read), one per dir.
type Planned = Vec<(String, String)>;

/// What blocking jobs (ssh round trips) need; each runs on its own thread so a slow host never
/// holds up the poll or commands.
#[derive(Clone)]
struct Jobs {
    spec: HostSpec,
    opts: SshOpts,
    new_size: (u16, u16),
    tx: Sender<TmuxEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// For every child process but the probe and the control client.
    timeout: Duration,
    /// The settings text the last hook plan was made from; the install refuses if the file
    /// no longer matches it.
    planned_old: Arc<Mutex<Option<Planned>>>,
    done: Sender<()>,
}

impl Host {
    fn emit(&self, ev: TmuxEvent) {
        self.j.emit(ev);
    }

    fn fail(&self, message: String) {
        self.j.fail(message);
    }

    /// Runs `job` on its own thread; a panic becomes `TmuxEvent::Failed` naming `what`.
    fn spawn(&self, what: &'static str, job: impl FnOnce(&Jobs) + Send + 'static) {
        let j = self.j.clone();
        thread::spawn(move || {
            if !run_job(&j.tx, j.spec.id, what, || job(&j)) {
                (j.wake)();
            }
        });
    }

    /// Emits the view only if it changed.
    fn view(&mut self, state: HostState, sessions: Vec<SessionInfo>, usage: Vec<AccountUsage>) {
        let v = HostView {
            id: self.j.spec.id,
            name: self.j.spec.name.clone(),
            state,
            sessions,
            usage,
        };
        if self.last.as_ref() != Some(&v) {
            self.last = Some(v.clone());
            self.emit(TmuxEvent::Host(v));
        }
    }

    /// Idle / offline / needs-attention: wait for a command or the next re-probe.
    fn wait(&mut self, wait: Option<Duration>, idle: bool) -> Flow {
        let timer = wait.map_or_else(never, after);
        let (rx, done) = (self.rx.clone(), self.done_rx.clone());
        loop {
            let flow = select! {
                recv(rx) -> m => match m {
                    Ok(cmd) => self.handle(cmd, None, idle),
                    Err(_) => Flow::Quit,
                },
                // A session was created while idle.
                recv(done) -> _ => Flow::Reprobe,
                recv(timer) -> _ => Flow::Reprobe,
            };
            if flow != Flow::Stay {
                return flow;
            }
        }
    }

    /// Runs the control client until it ends. `Err` = it couldn't start.
    /// The probe made the hidden session (see `probe_script`).
    fn online(&mut self, self_destroy: bool) -> Result<Flow, String> {
        let mut ctl = Ctl::spawn(&self.j.spec, &self.j.opts, &format!("={HIDDEN}"))?;
        // Attached now: tmux removes the session when our client goes, so quitting leaves
        // nothing on the user's server. (Set while unattached, tmux would destroy it at once.)
        // Older tmux crashes doing that, taking every session with it: there the session
        // stays and the next connect reuses it.
        let gone = ["set-option", "-t", HIDDEN, "destroy-unattached", "on"];
        if self_destroy && ctl.send(&gone, Pending::Ignore).is_err() {
            return Ok(Flow::Reprobe);
        }
        // Once per host, not per reconnect.
        let clip = ["show", "-sv", "set-clipboard"];
        let asked = self.clipboard_checked || ctl.send(&clip, Pending::Clipboard).is_ok();
        if !asked || ctl.poll().is_err() {
            return Ok(Flow::Reprobe);
        }
        self.spawn("Hook check", Jobs::check_hook); // while the first poll is in flight
        let (rx, items, done) = (self.rx.clone(), ctl.items.clone(), self.done_rx.clone());
        let tick = crossbeam_channel::tick(POLL);
        let notes_tick = crossbeam_channel::tick(NOTES_POLL);
        // -b: one reply block at once, and a slow script never holds up the replies behind it.
        let notes = ["run-shell", "-b", RUN_NOTES];
        if ctl.send(&notes, Pending::Ignore).is_err() {
            return Ok(Flow::Reprobe);
        }
        loop {
            let flow = select! {
                recv(rx) -> m => match m {
                    Ok(cmd) => self.handle(cmd, Some(&mut ctl), true),
                    Err(_) => Flow::Quit,
                },
                recv(items) -> it => match it {
                    Ok(item @ CtlItem::Reply { .. }) => match route(&mut ctl.pending, item) {
                        Some((then, ok, lines)) => self.reply(&mut ctl, then, ok, lines),
                        None => Flow::Stay,
                    },
                    Ok(CtlItem::Notice(_)) => Flow::Stay,
                    // The hidden session or the server died: re-probe and attach again.
                    Ok(CtlItem::Exit(_)) | Err(_) => Flow::Reprobe,
                },
                recv(done) -> _ => ok_or_reprobe(ctl.poll_now()),
                recv(notes_tick) -> _ => ok_or_reprobe(ctl.send(&notes, Pending::Ignore)),
                recv(tick) -> _ => match ctl.poll_sent {
                    Some(t) if t.elapsed() > self.j.timeout => Flow::Reprobe, // hung connection
                    Some(_) => Flow::Stay,
                    None => ok_or_reprobe(ctl.poll()),
                },
            };
            if flow != Flow::Stay {
                return Ok(flow);
            }
        }
    }

    fn reply(&mut self, ctl: &mut Ctl, then: Pending, ok: bool, lines: Vec<String>) -> Flow {
        match then {
            Pending::Poll => {
                ctl.poll_sent = None;
                if ok {
                    self.poll_failed = false;
                    let out = lines.join("\n");
                    match first_malformed(&out) {
                        Some(l) if !std::mem::replace(&mut self.bad_line_warned, true) => {
                            log::warn!(
                                "{}: skipping malformed list-panes line: {l:?}",
                                self.j.spec.name
                            );
                        }
                        Some(_) => {}
                        None => self.bad_line_warned = false,
                    }
                    let sessions = visible(parse_panes(self.j.spec.id, &out));
                    self.view(HostState::Online, sessions, usage_from_panes(&out));
                } else if !std::mem::replace(&mut self.poll_failed, true) {
                    log::warn!("{}: list-panes failed: {lines:?}", self.j.spec.name);
                }
                if std::mem::take(&mut ctl.poll_again) {
                    return ok_or_reprobe(ctl.poll());
                }
            }
            Pending::Clipboard => {
                self.clipboard_checked = true;
                if ok && lines.first().map(|l| l.trim()) == Some("off") {
                    self.emit(TmuxEvent::ClipboardOff(self.j.spec.id));
                }
            }
            Pending::Report | Pending::AnswerTail if !ok => {
                self.fail(first_line(&lines.join("\n"), "tmux command failed"))
            }
            _ => {}
        }
        Flow::Stay
    }

    /// `ctl` is the control client when online; `can_create` allows `NewSession`.
    fn handle(&mut self, cmd: TmuxCmd, ctl: Option<&mut Ctl>, can_create: bool) -> Flow {
        match cmd {
            TmuxCmd::Shutdown => Flow::Quit,
            TmuxCmd::Retry(_) => {
                self.backoff = 0;
                Flow::Retry
            }
            TmuxCmd::PrepareHook(_) => {
                self.spawn("Hook setup", Jobs::prepare_hook);
                Flow::Stay
            }
            TmuxCmd::InstallHook { settings, .. } => {
                self.spawn("Hook install", move |j| j.install_hook(&settings));
                Flow::Stay
            }
            TmuxCmd::NewSession { command, .. } if can_create => {
                self.spawn("New session", move |j| j.new_session(command.as_deref()));
                Flow::Stay
            }
            cmd => match ctl {
                Some(c) => match c.control(cmd) {
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
                        self.fail("Names can't contain line breaks.".into());
                        Flow::Stay
                    }
                    r => ok_or_reprobe(r),
                },
                None => {
                    self.fail(format!("{} isn't connected", self.j.spec.name));
                    Flow::Stay
                }
            },
        }
    }
}

impl Jobs {
    fn emit(&self, ev: TmuxEvent) {
        let _ = self.tx.send(ev);
        (self.wake)();
    }

    fn fail(&self, message: String) {
        self.emit(TmuxEvent::Failed {
            host: self.spec.id,
            message,
        });
    }

    /// In `$HOME` (the remote shell's, or the local child's), running `command` if given.
    fn new_session(&self, command: Option<&str>) {
        let (c, r) = (self.new_size.0.to_string(), self.new_size.1.to_string());
        let args = ["new", "-d", "-x", &c, "-y", &r, "-P", "-F", "#{session_id}"];
        let tmux = self.spec.tmux_prefix();
        let command = command.map(|c| format!(" {}", shell_quote(c)));
        let script = format!(
            "exec {tmux} {} -c \"$HOME\"{}",
            tmux_line(&args),
            command.unwrap_or_default()
        );
        let out = run(self.spec.sh(&script, &self.opts), None, self.timeout);
        let id = out.stdout.trim();
        if out.code == Some(0) && id.starts_with('$') {
            self.emit(TmuxEvent::Created(SessionKey {
                host: self.spec.id,
                id: id.into(),
            }));
            let _ = self.done.send(());
        } else {
            self.fail(first_line(&out.stderr, "couldn't create a session"));
        }
    }

    fn prepare_hook(&self) {
        let list = run(self.spec.sh(LIST_DIRS, &self.opts), None, self.timeout);
        if list.code != Some(0) {
            return self.fail(first_line(&list.stderr, "couldn't list ~/.claude*"));
        }
        let (mut olds, mut news, mut diffs) = (Vec::new(), Vec::new(), Vec::new());
        for dir in config_dirs(&list.stdout) {
            let path = format!("~/{dir}/settings.json");
            let out = run(
                self.spec.sh(&read_settings(&dir), &self.opts),
                None,
                self.timeout,
            );
            if out.code != Some(0) {
                return self.fail(first_line(&out.stderr, &format!("couldn't read {path}")));
            }
            let Some(old) = settings_text(&out.stdout) else {
                return self.fail(format!("couldn't read {path}"));
            };
            let Ok(new) = tc_hook::merge(old) else {
                return self.fail(format!(
                    "{path} on {} isn't valid JSON. Nothing was changed; fix the file by hand, then try again.",
                    self.spec.name
                ));
            };
            diffs.push(tc_hook::diff(&path, old, &new));
            olds.push((dir.clone(), old.to_string()));
            news.push((dir, new));
        }
        *self.planned_old.lock().unwrap() = Some(olds);
        self.emit(TmuxEvent::HookPlan {
            host: self.spec.id,
            diff: diffs.join("\n\n"),
            settings: news,
        })
    }

    /// Read-only; once per connect and after an install. A failed check says nothing: the
    /// next connect retries.
    fn check_hook(&self) {
        let out = run(self.spec.sh(CHECK_HOOK, &self.opts), None, self.timeout);
        if out.code == Some(0) {
            self.emit(TmuxEvent::Hook {
                host: self.spec.id,
                state: hook_state(&out.stdout),
            });
        } else {
            log::warn!(
                "{}: hook check failed: {}",
                self.spec.name,
                out.stderr.trim()
            );
        }
    }

    fn install_hook(&self, settings: &[(String, String)]) {
        let Some(olds) = self.planned_old.lock().unwrap().take() else {
            return self.fail("Review the hook change again before installing.".into());
        };
        if olds.len() != settings.len() || olds.iter().zip(settings).any(|(o, n)| o.0 != n.0) {
            return self.fail("Review the hook change again before installing.".into());
        }
        for (name, body) in [
            ("tmuxcanvas-status.sh", SCRIPT),
            ("tmuxcanvas-statusline.sh", STATUSLINE),
            ("tmuxcanvas-notes.sh", NOTES),
        ] {
            let out = run(
                self.spec.sh(&install_script(name), &self.opts),
                Some(body),
                self.timeout,
            );
            if out.code != Some(0) {
                return self.fail(first_line(
                    &out.stderr,
                    &format!("installing ~/.claude/hooks/{name} failed"),
                ));
            }
        }
        for (n, ((dir, old), (_, new))) in olds.iter().zip(settings).enumerate() {
            let input = format!("{old}{new}");
            let write = write_settings(dir, old.len(), new.len());
            let out = run(
                self.spec.sh(&write, &self.opts),
                Some(input.as_str()),
                self.timeout,
            );
            if out.code != Some(0) {
                let why = first_line(&out.stderr, "write failed");
                let earlier = if n > 0 {
                    " (the files before it were updated)"
                } else {
                    ""
                };
                return self.fail(format!(
                    "installing the status hook failed in ~/{dir}/settings.json: {why}{earlier}"
                ));
            }
        }
        self.emit(TmuxEvent::HookInstalled(self.spec.id));
        self.check_hook();
    }
}

fn ok_or_reprobe(r: std::io::Result<()>) -> Flow {
    match r {
        Ok(()) => Flow::Stay,
        Err(_) => Flow::Reprobe,
    }
}

fn first_line(s: &str, fallback: &str) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty());
    line.unwrap_or(fallback).to_string()
}

/// Pairs a control-mode reply with the command it answers: only `ours` (flag-1) blocks pop
/// `pending`; flag-0 blocks (hooks, the attach) would otherwise shift every later reply.
fn route(pending: &mut VecDeque<Pending>, item: CtlItem) -> Option<(Pending, bool, Vec<String>)> {
    match item {
        CtlItem::Reply {
            ok,
            ours: true,
            lines,
        } => {
            let then = pending.pop_front()?;
            // A failed command ends its answer: tmux runs none of the rest, so they never reply.
            while !ok && pending.front() == Some(&Pending::AnswerTail) {
                pending.pop_front();
            }
            Some((then, ok, lines))
        }
        _ => None,
    }
}

/// What to do with the next control-mode reply (FIFO).
#[derive(PartialEq)]
enum Pending {
    /// Ignored: scroll-down outside copy mode.
    Ignore,
    Poll,
    Clipboard,
    /// A failure becomes `TmuxEvent::Failed`.
    Report,
    /// Like `Report`, for the commands an `Answer`'s branch runs after its `if-shell`.
    AnswerTail,
}

/// The `tmux -C attach` child; killed on drop.
struct Ctl {
    child: Child,
    /// Closing stdin detaches the client, so it lives as long as the client.
    stdin: ChildStdin,
    items: Receiver<CtlItem>,
    pending: VecDeque<Pending>,
    poll_sent: Option<Instant>,
    poll_again: bool,
}

impl Ctl {
    fn spawn(spec: &HostSpec, opts: &SshOpts, session: &str) -> Result<Ctl, String> {
        let args = [
            "-C",
            "attach",
            "-t",
            session,
            // Never `ignore-size`: tmux honours it only while some other client lacks it, and
            // tiles all have it, so a lone tile's pty would then size the window (spec §7).
            // shortcut: while this client reconnects, a lone tile can still resize its window;
            // upgrade if such resizes are seen in practice.
            "-f",
            "no-output", // not read-only: tmux 3.7+ refuses send-keys (card answers) from a read-only client
        ];
        let mut child = spec
            .tmux(&args, opts)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("couldn't start tmux control client: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            unreachable!("both are piped")
        };
        let (tx, items) = unbounded();
        thread::spawn(move || {
            let (mut r, mut p, mut buf) =
                (BufReader::new(stdout), CtlParser::default(), Vec::new());
            // Lossy: a non-UTF-8 window name must not look like EOF.
            while r.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
                let line = String::from_utf8_lossy(&buf);
                if let Some(item) = p.push(line.trim_end_matches('\n'))
                    && tx.send(item).is_err()
                {
                    break;
                }
                buf.clear();
            }
        });
        Ok(Ctl {
            child,
            stdin,
            items,
            // Empty: the attach's own reply block has flag 0, so `route` never pairs it.
            pending: VecDeque::new(),
            poll_sent: None,
            poll_again: false,
        })
    }

    /// `InvalidInput` (nothing sent) for an arg with a line break: control mode reads one
    /// command per line, so the rest would run as a command of its own.
    fn send(&mut self, args: &[&str], then: Pending) -> std::io::Result<()> {
        if args.iter().any(|a| a.contains(['\n', '\r'])) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        writeln!(self.stdin, "{}", tmux_line(args))?;
        self.pending.push_back(then);
        Ok(())
    }

    /// At most one poll in flight.
    fn poll(&mut self) -> std::io::Result<()> {
        if self.poll_sent.is_some() {
            return Ok(());
        }
        self.poll_sent = Some(Instant::now());
        self.send(&["list-panes", "-a", "-F", PANE_FORMAT], Pending::Poll)
    }

    /// Poll as soon as possible, so the UI sees a command's effect within one round trip.
    fn poll_now(&mut self) -> std::io::Result<()> {
        self.poll_again = self.poll_sent.is_some();
        self.poll()
    }

    fn control(&mut self, cmd: TmuxCmd) -> std::io::Result<()> {
        match cmd {
            TmuxCmd::Kill(k) => self.send(&["kill-session", "-t", &k.id], Pending::Report)?,
            TmuxCmd::Rename(k, name) => {
                // rename-session expands formats; `##` is a literal `#`.
                let name = name.replace('#', "##");
                self.send(
                    &["rename-session", "-t", &k.id, "--", &name],
                    Pending::Report,
                )?
            }
            TmuxCmd::SelectWindow(_, w) => {
                self.send(&["select-window", "-t", &w], Pending::Report)?
            }
            TmuxCmd::SelectPane(_, p) => self.send(&["select-pane", "-t", &p], Pending::Report)?,
            TmuxCmd::Scroll { pane, lines, .. } => {
                let n = lines.unsigned_abs().to_string();
                if lines > 0 {
                    self.send(&["copy-mode", "-e", "-t", &pane], Pending::Report)?;
                    let up = ["send-keys", "-X", "-N", &n, "-t", &pane, "scroll-up"];
                    self.send(&up, Pending::Report)?;
                } else if lines < 0 {
                    // Fails outside copy mode, which just means there's nothing to scroll back.
                    let down = ["send-keys", "-X", "-N", &n, "-t", &pane, "scroll-down"];
                    self.send(&down, Pending::Ignore)?;
                }
                return Ok(());
            }
            TmuxCmd::Answer {
                pane, since, keys, ..
            } => {
                // The pane id and keys go unquoted into the inner command, so both must be plain.
                let pane_ok = pane
                    .strip_prefix('%')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
                let keys_ok =
                    !keys.is_empty() && keys.iter().all(|k| ANSWER_KEYS.contains(&k.as_str()));
                if !pane_ok || !keys_ok {
                    log::warn!("answer to {pane:?} with keys {keys:?} refused; nothing sent");
                    return Ok(());
                }
                // Only if the pane still asks the prompt that started at `since`.
                // shortcut: @agent_since has 1 s resolution, so a prompt answered and re-asked within the same second accepts a late click; compare question text if that bites.
                let cond = format!(
                    "#{{?#{{==:#{{@agent_status}},asking}},#{{==:#{{@agent_since}},{since}}},0}}"
                );
                // One key per send-keys, ANSWER_GAP apart; tmux splits the `;`s only when the
                // guard passes (tmux_line quotes the whole list as one argument).
                let typed: Vec<_> = keys
                    .iter()
                    .map(|k| format!("send-keys -t {pane} {k}"))
                    .collect();
                let typed = typed.join(&format!(" ; run-shell -d {ANSWER_GAP} ; "));
                // Every command a branch runs replies in its own block, so the else branch runs
                // as many no-ops and the reply count is the same either way.
                let n = 2 * keys.len() - 1;
                let skip = vec!["run-shell -d 0"; n].join(" ; ");
                let line = ["if-shell", "-F", "-t", &pane, &cond, &typed, &skip];
                self.send(&line, Pending::Report)?;
                // A key that fails (pane gone) drops the rest; `route` unqueues their tails.
                self.pending.extend((0..n).map(|_| Pending::AnswerTail));
            }
            TmuxCmd::ClearStatus { pane, .. } => {
                for opt in AGENT_OPTS {
                    self.send(&["set", "-pu", "-t", &pane, opt], Pending::Report)?;
                }
            }
            _ => return Ok(()), // handled by `Host::handle`
        }
        self.poll_now()
    }
}

impl Drop for Ctl {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Out {
    /// `None`: killed, timed out or couldn't start.
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Runs `cmd` to completion or `timeout` (then kills it). Completion is the child's exit, not
/// pipe EOF: an ssh ControlPersist master or other grandchild may hold the pipes open.
fn run(mut cmd: Command, input: Option<&str>, timeout: Duration) -> Out {
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    let spawned = cmd
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            return Out {
                code: None,
                stdout: String::new(),
                stderr: e.to_string(),
            };
        }
    };
    if let (Some(mut w), Some(s)) = (child.stdin.take(), input) {
        let s = s.to_owned();
        thread::spawn(move || w.write_all(s.as_bytes()));
    }
    let (out, err) = (reader(child.stdout.take()), reader(child.stderr.take()));
    let deadline = Instant::now() + timeout;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Out {
                    code: None,
                    stdout: String::new(),
                    stderr: TIMED_OUT.into(),
                };
            }
        }
    };
    // A fresh ControlPersist master may keep stderr open, so only stdout must arrive; a missing
    // stdout is a failure, never an empty success (the hook install would act on it).
    // shortcut: the stderr reader then stays blocked until that master exits (at most one per
    // master start); upgrade to non-blocking pipes if thread counts ever matter.
    let Ok(stdout) = out.recv_timeout(Duration::from_secs(1)) else {
        return Out {
            code: None,
            stdout: String::new(),
            stderr: "output didn't arrive".into(),
        };
    };
    let stderr = err.recv_timeout(Duration::from_millis(100));
    Out {
        code,
        stdout,
        stderr: stderr.unwrap_or_default(),
    }
}

/// Runs `f`; on panic sends `Failed` through `tx` and returns false.
fn run_job(tx: &Sender<TmuxEvent>, host: HostId, what: &str, f: impl FnOnce()) -> bool {
    let Err(payload) = catch_unwind(AssertUnwindSafe(f)) else {
        return true;
    };
    let payload = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic");
    let message = format!("{what} crashed: {payload}");
    let _ = tx.send(TmuxEvent::Failed { host, message });
    false
}

fn reader(pipe: Option<impl Read + Send + 'static>) -> Receiver<String> {
    let (tx, rx) = bounded(1);
    if let Some(mut pipe) = pipe {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
        });
    }
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_zero_block_does_not_shift_replies() {
        let mut pending = VecDeque::from([Pending::Poll]);
        let mut p = CtlParser::default();
        let pane =
            "$1\tzeta\t@1\t0\tsh\t1\t%1\t1\t80\t24\tzsh\t\t\t\t\toff\t/w\t\t0\t\t\t\t\t\t\t\t\t1";
        let lines = [
            "%begin 1 1 0",
            "hi",
            "%end 1 1 0",
            "%begin 1 2 1",
            pane,
            "%end 1 2 1",
        ];
        let routed: Vec<_> = lines
            .into_iter()
            .filter_map(|l| p.push(l))
            .filter_map(|item| route(&mut pending, item))
            .collect();
        assert_eq!(routed.len(), 1);
        let (then, ok, lines) = &routed[0];
        assert!(*then == Pending::Poll && *ok);
        assert_eq!(parse_panes(0, &lines.join("\n")).len(), 1);
        assert!(pending.is_empty());
    }

    #[test]
    fn failed_answer_key_unqueues_the_rest_of_its_group() {
        use Pending::*;
        let mut pending = VecDeque::from([Report, AnswerTail, AnswerTail, AnswerTail, Poll]);
        let reply = |ok| CtlItem::Reply {
            ok,
            ours: true,
            lines: vec![],
        };
        assert!(route(&mut pending, reply(true)).is_some_and(|(t, ..)| t == Report));
        let failed = route(&mut pending, reply(false));
        assert!(failed.is_some_and(|(t, ok, _)| t == AnswerTail && !ok));
        assert!(pending == [Poll]);
    }

    #[test]
    fn panicking_job_reports_failed() {
        let (tx, rx) = unbounded();
        assert!(run_job(&tx, 3, "Hook check", || {}));
        assert!(rx.try_recv().is_err());
        let poisoned = Mutex::new(());
        let _ = std::panic::catch_unwind(|| {
            let _g = poisoned.lock().unwrap();
            panic!("first");
        });
        assert!(!run_job(&tx, 3, "New session", || {
            let _guard = poisoned.lock().unwrap();
        }));
        match rx.try_recv() {
            Ok(TmuxEvent::Failed { host: 3, message }) => {
                assert!(message.starts_with("New session crashed: "), "{message}");
                assert!(message.contains("PoisonError"), "{message}");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn wait_policy() {
        let mut b = 0;
        let off = HostState::Offline { error: "x".into() };
        let got: Vec<u64> = (0..9)
            .map(|_| wait_for(&off, &mut b).unwrap().as_secs())
            .collect();
        assert_eq!(got, [1, 2, 5, 10, 30, 60, 120, 300, 300]);
        let thirty = Some(Duration::from_secs(30));
        assert_eq!(wait_for(&HostState::NeedsAuth, &mut b), thirty);
        let old = HostState::TooOld { found: "3".into() };
        assert_eq!(wait_for(&old, &mut b), thirty);
        assert_eq!(wait_for(&HostState::Idle, &mut b), Some(IDLE_POLL));
    }

    #[test]
    fn control_session_is_hidden() {
        let line = |id: &str, name: &str| {
            format!(
                "${id}\t{name}\t@{id}\t0\tsh\t1\t%{id}\t1\t80\t24\tzsh\t\t\t\t\toff\t/w\t\t0\t\t\t\t\t\t\t\t\t1"
            )
        };
        let out = [line("1", "zeta"), line("2", HIDDEN)].join("\n");
        let names: Vec<_> = visible(parse_panes(0, &out))
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, ["zeta"]);
    }
}
