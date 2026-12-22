//! ssh / tmux command lines for a host (spec §5.2).

use std::path::PathBuf;
use std::process::Command;

use tc_types::{HostId, Spawn};

#[derive(Clone, Debug, PartialEq)]
pub enum HostKind {
    Local { socket: Option<String> },
    Ssh { alias: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostSpec {
    pub id: HostId,
    pub name: String,
    pub kind: HostKind,
}

#[derive(Clone, Debug)]
pub struct SshOpts {
    pub control_dir: PathBuf,
    pub connect_timeout: u32,
    /// Applied to every Local command/spawn; empty in the app, tests point HOME at a temp dir.
    pub local_env: Vec<(String, String)>,
}

/// `[localhost (id 0, Local{None})] + aliases (ids 1..)`.
pub fn host_list(aliases: &[String]) -> Vec<HostSpec> {
    let local = HostSpec {
        id: 0,
        name: "localhost".into(),
        kind: HostKind::Local { socket: None },
    };
    let ssh = aliases.iter().enumerate().map(|(i, a)| HostSpec {
        id: i + 1,
        name: a.clone(),
        kind: HostKind::Ssh { alias: a.clone() },
    });
    std::iter::once(local).chain(ssh).collect()
}

/// Always single-quoted; `'` becomes `'\''`.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `shell_quote` each arg, joined by spaces (also used for control-mode lines).
pub fn tmux_line(args: &[&str]) -> String {
    args.iter()
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Tiles per extra ssh master connection (`attach` slot >= 1). sshd MaxSessions defaults to
/// 10 per connection.
pub const TILES_PER_MASTER: usize = 8;
/// Tiles on slot 0, the master the probe already warmed: 6 + control client + probe + 2 jobs
/// = 10. Sharing it spares the first tiles a login each (and a 2FA prompt each).
pub const SLOT0_TILES: usize = 6;

/// `-o ControlMaster=auto -o ControlPath=<dir>/cm-%C[-slot] -o ControlPersist=10m`, the connect
/// timeout and keepalives.
/// Slot 0 is the master shared with probes and the control client.
fn ssh_common(o: &SshOpts, slot: usize) -> Vec<String> {
    let name = match slot {
        0 => "cm-%C".to_string(),
        n => format!("cm-%C-{n}"),
    };
    let path = format!("ControlPath={}", o.control_dir.join(name).display());
    let timeout = format!("ConnectTimeout={}", o.connect_timeout);
    [
        "-o",
        "ControlMaster=auto",
        "-o",
        &path,
        "-o",
        "ControlPersist=10m",
        // A tile respawned mid-outage fails fast instead of waiting out TCP (~2 min).
        "-o",
        &timeout,
        // A master dead after suspend or a network change fails in ~30 s instead of hanging.
        "-o",
        "ServerAliveInterval=10",
        "-o",
        "ServerAliveCountMax=3",
    ]
    .map(String::from)
    .to_vec()
}

/// `["-L", socket]` or nothing.
fn socket_args(socket: &Option<String>) -> Vec<String> {
    socket
        .iter()
        .flat_map(|s| ["-L".to_string(), s.clone()])
        .collect()
}

/// `tmux -u`: our terminal is UTF-8 whatever the locale. Without it, a non-UTF-8 locale
/// (the norm for `ssh host -- cmd`) makes tmux print tabs and non-ASCII as `_`, which
/// breaks the tab-separated list-panes lines and tile text.
const TMUX_UTF8: &str = "-u";

fn term_env() -> Vec<(String, String)> {
    vec![("TERM".into(), "xterm-256color".into())]
}

/// A local child that never inherits `$TMUX` (the app may run inside tmux).
fn local_cmd(program: &str, o: &SshOpts) -> Command {
    let mut c = Command::new(program);
    c.env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .envs(o.local_env.iter().map(|(k, v)| (k, v)));
    c
}

/// Our command runs, not the user's `RemoteCommand`, and their forwards aren't bound again by
/// every extra connection (a `RemoteCommand` host would otherwise refuse `ssh host -- cmd`).
fn ours_only() -> [&'static str; 4] {
    ["-o", "RemoteCommand=none", "-o", "ClearAllForwardings=yes"]
}

/// `ssh -T <common> <ours_only> -o BatchMode=yes <alias> -- <remote>`: no pty even when the
/// user's config says `RequestTTY yes`.
fn ssh_batch(alias: &str, remote: &str, o: &SshOpts) -> Command {
    let mut c = Command::new("ssh");
    c.arg("-T")
        .args(ssh_common(o, 0))
        .args(ours_only())
        .args(["-o", "BatchMode=yes"])
        .args([alias, "--", remote]);
    c
}

impl HostSpec {
    /// Non-interactive (BatchMode) tmux command.
    pub fn tmux(&self, args: &[&str], o: &SshOpts) -> Command {
        match &self.kind {
            HostKind::Local { socket } => {
                let mut c = local_cmd("tmux", o);
                c.arg(TMUX_UTF8).args(socket_args(socket)).args(args);
                c
            }
            HostKind::Ssh { alias } => {
                ssh_batch(alias, &format!("tmux {TMUX_UTF8} {}", tmux_line(args)), o)
            }
        }
    }

    /// Non-interactive `sh -c script`.
    pub fn sh(&self, script: &str, o: &SshOpts) -> Command {
        match &self.kind {
            HostKind::Local { .. } => {
                let mut c = local_cmd("sh", o);
                c.args(["-c", script]);
                c
            }
            HostKind::Ssh { alias } => {
                ssh_batch(alias, &format!("sh -c {}", shell_quote(script)), o)
            }
        }
    }

    /// The tile PTY process. `fit`: the tile is a normal sizing client, so tmux fits the
    /// window to it (window-size `latest` by default); else `ignore-size`, never sizing it.
    /// `slot`: which ssh master to share (see `TILES_PER_MASTER`); local hosts ignore it.
    pub fn attach(&self, session_id: &str, fit: bool, slot: usize, o: &SshOpts) -> Spawn {
        let attach: &[&str] = if fit {
            &["attach", "-t", session_id]
        } else {
            &["attach", "-t", session_id, "-f", "ignore-size"]
        };
        match &self.kind {
            HostKind::Local { socket } => {
                let mut args: Vec<String> = ["-u", "TMUX", "-u", "TMUX_PANE", "tmux", TMUX_UTF8]
                    .map(String::from)
                    .to_vec();
                args.extend(socket_args(socket));
                args.extend(attach.iter().map(|a| a.to_string()));
                let mut env = term_env();
                env.extend(o.local_env.iter().cloned());
                Spawn {
                    program: "env".into(),
                    args,
                    env,
                }
            }
            HostKind::Ssh { alias } => {
                let mut args = vec!["-t".to_string()];
                args.extend(ssh_common(o, slot));
                args.extend(ours_only().map(String::from));
                args.extend([
                    alias.clone(),
                    "--".into(),
                    format!("tmux {TMUX_UTF8} {}", tmux_line(attach)),
                ]);
                Spawn {
                    program: "ssh".into(),
                    args,
                    env: term_env(),
                }
            }
        }
    }

    /// Interactive ssh that warms the ControlMaster connection.
    pub fn login(&self, o: &SshOpts) -> Spawn {
        match &self.kind {
            // localhost never needs auth; a plain shell keeps this total.
            HostKind::Local { .. } => {
                let mut env = term_env();
                env.extend(o.local_env.iter().cloned());
                Spawn {
                    program: "sh".into(),
                    args: vec![],
                    env,
                }
            }
            HostKind::Ssh { alias } => {
                let mut args = vec!["-t".to_string()];
                args.extend(ssh_common(o, 0));
                args.push(alias.clone());
                Spawn {
                    program: "ssh".into(),
                    args,
                    env: term_env(),
                }
            }
        }
    }

    /// `tmux -u`, on this host's socket: never the default server for `Local{Some}`.
    pub fn tmux_prefix(&self) -> String {
        match &self.kind {
            HostKind::Local { socket: Some(s) } => {
                format!("tmux {TMUX_UTF8} -L {}", shell_quote(s))
            }
            _ => format!("tmux {TMUX_UTF8}"),
        }
    }

    /// `sh(probe_script(..))` against this host's socket.
    pub fn probe(&self, o: &SshOpts) -> Command {
        self.sh(&crate::probe::probe_script(&self.tmux_prefix()), o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> SshOpts {
        SshOpts {
            control_dir: "/run/user/1000/tmuxcanvas".into(),
            connect_timeout: 5,
            local_env: vec![],
        }
    }

    fn args(c: &Command) -> Vec<String> {
        c.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn shell_quote_roundtrips_through_sh() {
        for s in [
            "plain",
            "it's \"x\" $HOME",
            "a;b|c&d",
            "ünï ☃",
            "'",
            "",
            "$3",
        ] {
            let out = Command::new("sh")
                .arg("-c")
                .arg(format!("printf %s {}", shell_quote(s)))
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(out.stdout).unwrap(), s);
        }
    }

    #[test]
    fn our_commands_override_the_users_remote_command_and_forwards() {
        let h = &host_list(&["box".into()])[1];
        let o = opts();
        let batch = args(&h.tmux(&["ls"], &o));
        let tile = h.attach("$1", true, 1, &o).args;
        for a in [&batch, &tile] {
            assert!(a.iter().any(|x| x == "RemoteCommand=none"), "{a:?}");
            assert!(a.iter().any(|x| x == "ClearAllForwardings=yes"), "{a:?}");
            assert!(a.iter().any(|x| x == "ConnectTimeout=5"), "{a:?}");
        }
        assert!(
            batch.contains(&"-T".to_string()),
            "batch calls never get a pty"
        );
        let login = h.login(&o).args;
        assert!(
            !login
                .iter()
                .any(|x| x.starts_with("RemoteCommand") || x.starts_with("ClearAll"))
        );
        assert!(login.iter().any(|x| x == "ConnectTimeout=5"));
    }

    #[test]
    fn ssh_attach_spawn() {
        let h = &host_list(&["dev box".into()])[1];
        let o = opts();
        let sp = h.attach("$3", false, 0, &o);
        assert_eq!(sp.program, "ssh");
        assert!(sp.args.contains(&"-t".to_string()));
        assert!(sp.args.iter().any(|a| a == "ControlMaster=auto"));
        assert!(sp.args.iter().any(|a| a == "ServerAliveInterval=10"));
        assert!(sp.args.iter().any(|a| a == "ServerAliveCountMax=3"));
        assert!(sp.args.iter().any(|a| a.ends_with("/cm-%C")));
        assert!(!sp.args.iter().any(|a| a.contains("BatchMode")));
        assert_eq!(
            sp.args.last().unwrap(),
            "tmux -u 'attach' '-t' '$3' '-f' 'ignore-size'"
        );
        let fit = h.attach("$3", true, 0, &o);
        assert_eq!(fit.args.last().unwrap(), "tmux -u 'attach' '-t' '$3'");
        assert!(sp.env.contains(&("TERM".into(), "xterm-256color".into())));
    }

    #[test]
    fn tiles_shard_over_control_paths() {
        let o = opts();
        let h = &host_list(&["web".into()])[1];
        let dir = o.control_dir.display();
        let a0 = h.attach("$1", true, 0, &o).args;
        assert!(a0.contains(&format!("ControlPath={dir}/cm-%C")));
        let a2 = h.attach("$1", true, 2, &o).args;
        assert!(a2.contains(&format!("ControlPath={dir}/cm-%C-2")));
        let local = &host_list(&[])[0];
        assert_eq!(
            local.attach("$1", true, 0, &o).args,
            local.attach("$1", true, 3, &o).args
        );
    }

    #[test]
    fn local_attach_unsets_tmux_env() {
        let sp = host_list(&[])[0].attach("$0", false, 0, &opts());
        assert_eq!(sp.program, "env");
        assert_eq!(
            &sp.args[..6],
            ["-u", "TMUX", "-u", "TMUX_PANE", "tmux", "-u"]
        );
    }

    #[test]
    fn probe_uses_private_socket() {
        let h = HostSpec {
            id: 0,
            name: "localhost".into(),
            kind: HostKind::Local {
                socket: Some("tc x".into()),
            },
        };
        let a = args(&h.probe(&opts()));
        assert!(a.last().unwrap().contains("tmux -u -L 'tc x' ls"), "{a:?}");
        assert_eq!(host_list(&["b".into()])[1].tmux_prefix(), "tmux -u");
    }

    #[test]
    fn noninteractive_uses_batch_mode() {
        let a = args(&host_list(&["web".into()])[1].tmux(&["ls"], &opts()));
        assert!(a.iter().any(|x| x == "BatchMode=yes"));
        assert!(a.iter().any(|x| x == "ConnectTimeout=5"));
        assert!(a.iter().any(|x| x == "ServerAliveInterval=10"));
        assert_eq!(a.last().unwrap(), "tmux -u 'ls'");
    }
}
