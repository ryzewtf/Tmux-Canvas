use crate::AgentStatus;

/// Index in the host list; localhost = 0.
pub type HostId = usize;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionKey {
    pub host: HostId,
    /// tmux session id, e.g. "$3".
    pub id: String,
}

/// `cols`/`rows` = client size: window cols × (window rows + status lines).
#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    /// e.g. "@1".
    pub id: String,
    pub index: u32,
    pub name: String,
    pub active: bool,
    pub cols: u16,
    pub rows: u16,
}

/// A card of Claude Code's "You should know" plugin (`@agent_note`).
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    /// "Heads up" or "You should know".
    pub tag: String,
    /// The sentence; "" if unknown.
    pub line: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    pub key: SessionKey,
    pub name: String,
    /// Active window's client size: rows = window rows + status lines.
    pub cols: u16,
    pub rows: u16,
    /// Sorted by index.
    pub windows: Vec<WindowInfo>,
    /// e.g. "%5".
    pub active_pane: String,
    /// The active pane's pane_current_command.
    pub command: String,
    /// After stale guard + precedence.
    pub status: AgentStatus,
    /// From the most urgent agent pane, "" if none.
    pub task: String,
    /// Unix secs.
    pub since: Option<u64>,
    /// Claude's last reply from the most urgent agent pane, "" if none.
    pub last: String,
    /// Pane id of the most urgent agent pane, "" if none.
    pub urgent_pane: String,
    /// Window id of `urgent_pane`, "" if none.
    pub urgent_window: String,
    /// The active pane's pane_current_path, "" if unknown.
    pub path: String,
    /// session_group, "" if not grouped.
    pub group: String,
    /// Number of panes whose status passed the agent guard.
    pub agents: u8,
    /// The active pane shows the alternate screen (less, vim, htop): the wheel sends arrows.
    pub alternate: bool,
    /// `@agent_tool` of `urgent_pane` (at most 480 chars), "" if none.
    pub tool: String,
    /// `@agent_desc` of `urgent_pane`: the Bash description (at most 240 chars), "" if none.
    pub desc: String,
    /// `@agent_q` of `urgent_pane`, in order; empty if none.
    pub questions: Vec<Question>,
    /// `@agent_subs` of every agent pane, in pane order.
    pub subs: Vec<Subagent>,
    /// Non-empty `@agent_sock` of every agent pane.
    pub peer_socks: Vec<String>,
    /// The active window is sized by another client too (or by `resize-window`), not just
    /// our tile: a bigger size than the tile's is theirs, worth following.
    pub sized_elsewhere: bool,
    /// `@agent_recv` of every agent pane, split as (from, rest).
    pub recv: Vec<(String, String)>,
    /// The first agent pane's "You should know" card, if one is up.
    pub note: Option<Note>,
}

/// One subagent from `@agent_subs`.
#[derive(Clone, Debug, PartialEq)]
pub struct Subagent {
    pub id: String,
    pub kind: String,
    /// Unix secs.
    pub start: u64,
    /// Unix secs; `None` while running.
    pub end: Option<u64>,
}

/// One rate-limit window of a Claude account.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageWindow {
    pub pct: f32,
    /// Unix secs.
    pub resets: u64,
}

/// One Claude account's usage, from the global `@tc_usage`.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountUsage {
    pub name: String,
    pub five: Option<UsageWindow>,
    pub week: Option<UsageWindow>,
    /// Unix secs of the statusLine update that wrote it.
    pub seen: u64,
}

/// One AskUserQuestion question, from `@agent_q`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    pub text: String,
    pub multi: bool,
    pub options: Vec<String>,
}

/// A half-answered question card: valid only while `since` matches the session's `since`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub since: Option<u64>,
    /// The question shown, 0-based.
    pub step: usize,
    /// Per question, the option indices picked so far.
    pub picks: Vec<Vec<usize>>,
    /// The answer went out: until `since` moves, the card shows it as sent and takes no picks.
    pub sent: bool,
}

impl SessionInfo {
    /// The one name shown for this session. tmux numbers unnamed sessions ("0", "1", …);
    /// those are named by their active window instead, so "0" + "0:claude" reads "claude".
    pub fn label(&self) -> &str {
        let numbered = !self.name.is_empty() && self.name.bytes().all(|b| b.is_ascii_digit());
        match self.windows.iter().find(|w| w.active) {
            Some(w) if numbered && !w.name.is_empty() => &w.name,
            _ => &self.name,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HostState {
    Probing,
    Online,
    Idle,
    NoTmux,
    NeedsAuth,
    /// The host key differs from known_hosts.
    HostKeyChanged,
    Offline {
        error: String,
    },
    TooOld {
        found: String,
    },
}

/// The status hook on a host (spec §5.3), from a read-only check on each connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookState {
    /// `settings.json` has none of our hooks (or there is no `~/.claude`).
    Missing,
    /// Our hooks are registered, but the script is missing or older than this app's.
    Outdated,
    Current,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostView {
    pub id: HostId,
    pub name: String,
    pub state: HostState,
    /// Sorted by name.
    pub sessions: Vec<SessionInfo>,
    /// Claude accounts' usage: "claude" first, then by name.
    pub usage: Vec<AccountUsage>,
}

/// A process to run in a PTY (built by tc-tmux, run by tc-term).
#[derive(Clone, Debug, PartialEq)]
pub struct Spawn {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TmuxCmd {
    NewSession {
        host: HostId,
        /// Command the session runs; `None` = the default shell.
        command: Option<String>,
    },
    Kill(SessionKey),
    Rename(SessionKey, String),
    /// Window id, e.g. "@2".
    SelectWindow(SessionKey, String),
    /// Pane id, e.g. "%7".
    SelectPane(SessionKey, String),
    /// Copy-mode scroll; + = back in history.
    Scroll {
        key: SessionKey,
        pane: String,
        lines: i32,
    },
    /// Type whitelisted `keys` into `pane`, only if it is still asking the prompt that
    /// started at `since` (`@agent_status`/`@agent_since`).
    Answer {
        key: SessionKey,
        pane: String,
        since: u64,
        keys: Vec<String>,
    },
    /// Unset every `@agent_*` option on `pane`.
    ClearStatus {
        key: SessionKey,
        pane: String,
    },
    Retry(HostId),
    /// -> TmuxEvent::HookPlan
    PrepareHook(HostId),
    /// -> HookInstalled | Failed
    InstallHook {
        host: HostId,
        /// (config dir, merged settings.json), e.g. (".claude-account2", "{…}").
        settings: Vec<(String, String)>,
    },
    Shutdown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TmuxEvent {
    /// Only sent when the view changed.
    Host(HostView),
    Created(SessionKey),
    Failed {
        host: HostId,
        message: String,
    },
    /// tmux set-clipboard is off.
    ClipboardOff(HostId),
    HookPlan {
        host: HostId,
        diff: String,
        /// (config dir, merged settings.json).
        settings: Vec<(String, String)>,
    },
    HookInstalled(HostId),
    /// Sent on every connect, and as `Current` after a successful install.
    Hook {
        host: HostId,
        state: HookState,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, windows: &[(&str, bool)]) -> SessionInfo {
        SessionInfo {
            key: SessionKey {
                host: 0,
                id: "$1".into(),
            },
            name: name.into(),
            cols: 80,
            rows: 24,
            windows: windows
                .iter()
                .enumerate()
                .map(|(n, (w, active))| WindowInfo {
                    id: format!("@{n}"),
                    index: n as u32,
                    name: (*w).into(),
                    active: *active,
                    cols: 80,
                    rows: 24,
                })
                .collect(),
            active_pane: "%1".into(),
            command: "claude".into(),
            status: Default::default(),
            task: String::new(),
            since: None,
            last: String::new(),
            urgent_pane: String::new(),
            urgent_window: String::new(),
            path: String::new(),
            group: String::new(),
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
        }
    }

    #[test]
    fn label_names_a_numbered_session_by_its_window() {
        assert_eq!(info("0", &[("claude", true)]).label(), "claude");
        assert_eq!(info("12", &[("zsh", false), ("vim", true)]).label(), "vim");
        assert_eq!(info("api", &[("claude", true)]).label(), "api");
        assert_eq!(info("0", &[]).label(), "0");
        assert_eq!(info("0", &[("", true)]).label(), "0");
    }
}
