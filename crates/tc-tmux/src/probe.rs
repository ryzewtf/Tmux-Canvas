//! Host probe: is tmux there, new enough, and does it have sessions?

use tc_types::HostState;

/// `tmux` is `HostSpec::tmux_prefix`. Our hidden control session doesn't count. With sessions
/// (Online), it also makes that session, saving a round trip; `-N` never starts a server, and
/// `destroy-unattached off` keeps a user's global `on` from ending it before we attach.
pub fn probe_script(tmux: &str) -> String {
    format!(
        "command -v tmux >/dev/null 2>&1 || exit 127; {tmux} -V; \
s=$({tmux} ls -F '#{{session_id}}' -f '#{{!=:#{{session_name}},__tmuxcanvas}}' 2>/dev/null); \
[ -n \"$s\" ] && printf '%s\\n' \"$s\"; \
if [ -n \"$s\" ] && ! {tmux} has-session -t =__tmuxcanvas 2>/dev/null; then \
e=$({tmux} -N new-session -d -s __tmuxcanvas \\; set-option -t __tmuxcanvas destroy-unattached off 2>&1) \
|| printf 'hidden-failed: %s\\n' \"$e\"; fi; exit 0"
    )
}

/// The probe's report that it couldn't make the hidden session (may be empty).
pub fn hidden_failure(probe_stdout: &str) -> Option<&str> {
    probe_stdout
        .lines()
        .find_map(|l| l.strip_prefix("hidden-failed:").map(str::trim))
}

/// `"tmux 3.7c"` -> (3,7); `"tmux next-3.6"` -> (3,6).
pub fn parse_version(line: &str) -> Option<(u32, u32)> {
    let v = line.trim().strip_prefix("tmux ")?;
    let v = &v[v.find(|c: char| c.is_ascii_digit())?..];
    let (major, rest) = v.split_once('.')?;
    let minor: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// tmux before 3.8 can crash its server when `destroy-unattached` ends a session while its
/// last client is still leaving (fixed in 3.8, tmux issues 5357 and 5620). An unknown version
/// counts as old.
pub fn control_session_may_self_destroy(probe_stdout: &str) -> bool {
    probe_stdout
        .lines()
        .find_map(parse_version)
        .is_some_and(|v| v >= (3, 8))
}

pub fn classify(exit: Option<i32>, stdout: &str, stderr: &str) -> HostState {
    match exit {
        Some(0) => {
            if let Some((major, minor)) = stdout.lines().find_map(parse_version)
                && (major, minor) < (3, 2)
            {
                return HostState::TooOld {
                    found: format!("{major}.{minor}"),
                };
            }
            if stdout.lines().any(|l| l.starts_with('$')) {
                HostState::Online
            } else {
                HostState::Idle
            }
        }
        Some(255) | None => {
            if exit.is_some() {
                if stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
                    return HostState::HostKeyChanged;
                }
                // An unknown key also fails verification in BatchMode: the login tile lets ssh
                // ask about it.
                const AUTH: [&str; 3] = [
                    "Permission denied",
                    "keyboard-interactive",
                    "Host key verification failed",
                ];
                if AUTH.iter().any(|a| stderr.contains(a)) {
                    return HostState::NeedsAuth;
                }
            }
            let last = stderr.lines().map(str::trim).rfind(|l| !l.is_empty());
            HostState::Offline {
                error: last.unwrap_or("connection failed").into(),
            }
        }
        // 127 = no tmux; anything else = no usable shell (e.g. github.com).
        Some(_) => HostState::NoTmux,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_key_change_is_its_own_state() {
        let e = "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\nHost key verification failed.";
        assert_eq!(classify(Some(255), "", e), HostState::HostKeyChanged);
        // A first connect: ssh asks about the new key in the login tile.
        let unknown = "No ED25519 host key is known for box and you have requested strict checking.\nHost key verification failed.";
        assert_eq!(classify(Some(255), "", unknown), HostState::NeedsAuth);
    }

    #[test]
    fn password_in_a_banner_is_not_auth() {
        let e = "Welcome! Change your password monthly.\nssh: connect to host x port 22: Connection timed out";
        assert_eq!(
            classify(Some(255), "", e),
            HostState::Offline {
                error: "ssh: connect to host x port 22: Connection timed out".into()
            }
        );
        assert_eq!(
            classify(Some(255), "", "Permission denied (publickey,password)."),
            HostState::NeedsAuth
        );
    }

    #[test]
    fn classify_table() {
        assert_eq!(
            classify(Some(0), "tmux 3.7c\n$0\n$4\n", ""),
            HostState::Online
        );
        assert_eq!(classify(Some(0), "tmux 3.7c\n", ""), HostState::Idle);
        assert_eq!(
            classify(Some(0), "tmux 3.0a\n$1\n", ""),
            HostState::TooOld {
                found: "3.0".into()
            }
        );
        assert_eq!(classify(Some(127), "", ""), HostState::NoTmux);
        assert_eq!(
            classify(Some(255), "", "x@h: Permission denied (publickey).\n"),
            HostState::NeedsAuth
        );
        assert_eq!(
            classify(
                Some(255),
                "",
                "ssh: connect to host h port 22: No route to host\n"
            ),
            HostState::Offline {
                error: "ssh: connect to host h port 22: No route to host".into()
            }
        );
        assert_eq!(parse_version("tmux next-3.6"), Some((3, 6)));
        assert_eq!(
            classify(
                Some(1),
                "",
                "Hi x! You've successfully authenticated, but GitHub does not provide shell access."
            ),
            HostState::NoTmux
        );
    }

    #[test]
    fn only_tmux_3_8_and_later_may_destroy_the_control_session() {
        assert!(!control_session_may_self_destroy("tmux 3.7c\n$1\n"));
        assert!(!control_session_may_self_destroy("tmux 3.4\n"));
        assert!(!control_session_may_self_destroy("tmux master\n"));
        assert!(control_session_may_self_destroy("tmux 3.8\n$0\n"));
        assert!(control_session_may_self_destroy("tmux next-3.9\n"));
    }

    #[test]
    fn hidden_session_failures_are_reported() {
        assert_eq!(
            hidden_failure("tmux 3.8\n$0\nhidden-failed: no space\n"),
            Some("no space")
        );
        assert_eq!(hidden_failure("tmux 3.8\n$0\n"), None);
    }
}
