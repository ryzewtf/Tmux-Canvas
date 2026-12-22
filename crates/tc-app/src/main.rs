//! `tmuxcanvas` binary: argument parsing and startup (spec §5.1, §8).

mod clipboard;
mod gestures;
mod pacing;
mod window;

use std::fs::TryLockError;
use std::io::{IsTerminal, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use tc_app::core::{CoreOpts, run_snapshot};
use tc_tmux::{HostKind, SshOpts, aliases_from_ssh_config, dedupe_logins, host_list};

const USAGE: &str = "usage: tmuxcanvas [--config PATH] [--snapshot OUT.png [--size WxH] \
                     [--wait SECS]] [--version] [--help]";

/// The log file keeps at most this much of its tail across restarts.
const LOG_MAX: usize = 1 << 20;

#[derive(Debug, PartialEq)]
pub struct Args {
    pub config: Option<PathBuf>,
    pub snapshot: Option<PathBuf>,
    pub size: (u32, u32),
    pub wait: u64,
    pub local_socket: Option<String>,
    pub help: bool,
}

/// `args` excludes argv[0]. `--version` is handled by `main` before this.
pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args {
        config: None,
        snapshot: None,
        size: (1600, 1000),
        wait: 3,
        local_socket: None,
        help: false,
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--config" => a.config = Some(value()?.into()),
            "--snapshot" => a.snapshot = Some(value()?.into()),
            "--size" => {
                let v = value()?;
                a.size = v
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                    .filter(|&(w, h)| w > 0 && h > 0)
                    .ok_or_else(|| format!("--size wants WxH, like 1600x1000 (got {v})"))?;
            }
            "--wait" => {
                let v = value()?;
                a.wait = v
                    .parse()
                    .map_err(|_| format!("--wait wants whole seconds (got {v})"))?;
            }
            "--local-socket" => a.local_socket = Some(value()?.clone()),
            "-h" | "--help" => a.help = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(a)
}

/// `$XDG_RUNTIME_DIR/tmuxcanvas`, or `/tmp/tmuxcanvas-$UID` (checked: ours, mode 0700).
fn control_dir() -> PathBuf {
    control_dir_from(std::env::var("XDG_RUNTIME_DIR").ok())
}

fn control_dir_from(xdg: Option<String>) -> PathBuf {
    // $UID is a shell variable, rarely exported; /proc/self is owned by our uid.
    let uid = std::fs::metadata("/proc/self").map_or(0, |m| m.uid());
    match xdg {
        Some(d) if !d.is_empty() => {
            // The runtime dir is emptied at reboot: create ours on the first launch after.
            let dir = Path::new(&d).join("tmuxcanvas");
            private_dir(&dir, uid);
            dir
        }
        _ => {
            let tmp = PathBuf::from(format!("/tmp/tmuxcanvas-{uid}"));
            if private_dir(&tmp, uid) {
                return tmp;
            }
            eprintln!(
                "tmuxcanvas: {} is not owned by you; ssh connection sharing is off",
                tmp.display()
            );
            let home = std::env::var("HOME").unwrap_or_default();
            let own = Path::new(&home).join(".cache/tmuxcanvas");
            private_dir(&own, uid);
            own
        }
    }
}

/// Creates `dir` (0700) if missing; true when it is owned by `uid` and now mode 0700.
fn private_dir(dir: &Path, uid: u32) -> bool {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let _ = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir);
    // symlink_metadata: a planted symlink is not our directory.
    let Ok(m) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    m.is_dir()
        && m.uid() == uid
        && (m.mode() & 0o777 == 0o700
            || std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).is_ok())
}

/// True when `alias` equals a pattern, or starts with a pattern's text before its trailing `*`.
fn excluded(alias: &str, pats: &[String]) -> bool {
    pats.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => alias.starts_with(prefix),
        None => alias == p,
    })
}

/// The suffix of `bytes` that fits in `max`, starting at a line boundary.
fn keep_tail(bytes: &[u8], max: usize) -> &[u8] {
    if bytes.len() <= max {
        return bytes;
    }
    let cut = bytes.len() - max;
    match bytes[cut..].iter().position(|&b| b == b'\n') {
        Some(i) => &bytes[cut + i + 1..],
        None => &[],
    }
}

/// Writes every log line to stderr and to the log file.
struct Tee(std::fs::File);

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf); // stderr may be closed; the file still logs.
        self.0.write_all(buf)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// `$XDG_STATE_HOME/tmuxcanvas/tmuxcanvas.log` (or `~/.local/state/...`), cut to its last
/// `LOG_MAX` bytes, opened for append.
fn open_log() -> std::io::Result<std::fs::File> {
    let dir = match std::env::var("XDG_STATE_HOME") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => Path::new(&std::env::var("HOME").unwrap_or_default()).join(".local/state"),
    }
    .join("tmuxcanvas");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("tmuxcanvas.log");
    match std::fs::read(&path) {
        Ok(old) if old.len() > LOG_MAX => std::fs::write(&path, keep_tail(&old, LOG_MAX))?,
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
}

/// `warn` and up by default (`RUST_LOG` overrides); also to a file when stderr goes nowhere
/// visible (launched from a key bind).
fn init_logging() {
    let env = env_logger::Env::default().default_filter_or("warn");
    let mut b = env_logger::Builder::from_env(env);
    let file_err = if std::io::stderr().is_terminal() {
        None
    } else {
        match open_log() {
            Ok(f) => {
                b.target(env_logger::Target::Pipe(Box::new(Tee(f))));
                None
            }
            Err(e) => Some(e),
        }
    };
    b.init();
    if let Some(e) = file_err {
        log::warn!("can't open the log file: {e}; logging to stderr only");
    }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("panic: {info}");
        prev(info);
    }));
}

/// Holds an exclusive lock on `control_dir()/instance.lock` for the life of the process;
/// `Err` is the message for the user.
fn single_instance(dir: &Path) -> Result<std::fs::File, String> {
    let path = dir.join("instance.lock");
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("can't open {}: {e}", path.display()))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(TryLockError::WouldBlock) => Err(format!(
            "tmuxcanvas is already running (lock: {})",
            path.display()
        )),
        Err(TryLockError::Error(e)) => Err(format!("can't lock {}: {e}", path.display())),
    }
}

fn main() -> ExitCode {
    init_logging();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "--version") {
        println!("tmuxcanvas {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let args = match parse_args(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("tmuxcanvas: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if args.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let control_dir = control_dir();
    // Bound for the whole run: dropping the file releases the lock.
    let _lock = if args.snapshot.is_some() {
        None
    } else {
        match single_instance(&control_dir) {
            Ok(f) => Some(f),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        }
    };
    let (config, mut warnings) =
        tc_config::load(&args.config.unwrap_or_else(tc_config::default_path));
    let layout_path = tc_config::layout_path(args.local_socket.as_deref());
    let (layout, layout_warning) = tc_config::load_layout(&layout_path);
    warnings.extend(layout_warning);
    for w in &warnings {
        log::warn!("{w}");
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let ssh_dir = Path::new(&home).join(".ssh");
    let mut aliases = aliases_from_ssh_config(&ssh_dir);
    aliases.retain(|a| !excluded(a, &config.exclude_hosts));
    let aliases = dedupe_logins(&ssh_dir, aliases);
    let mut hosts = host_list(&aliases);
    if let Some(name) = args.local_socket {
        hosts[0].kind = HostKind::Local { socket: Some(name) };
    }
    let ssh = SshOpts {
        control_dir,
        connect_timeout: config.connect_timeout,
        local_env: Vec::new(),
    };
    let opts = CoreOpts {
        config,
        hosts,
        ssh,
        spawn_tiles: true,
        warnings,
        layout: layout.map(|l| (layout_path, l)),
    };
    let result = match args.snapshot {
        Some(out) => run_snapshot(opts, &out, args.size, Duration::from_secs(args.wait)),
        None => window::run(opts),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tmuxcanvas: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_runtime_dir_gets_its_control_dir() {
        // $XDG_RUNTIME_DIR is wiped at reboot: the first launch must create tmuxcanvas/ in it.
        let rt = tempfile::tempdir().unwrap();
        let d = control_dir_from(Some(rt.path().to_str().unwrap().into()));
        assert_eq!(d, rt.path().join("tmuxcanvas"));
        assert!(single_instance(&d).is_ok(), "the lock opens");
    }

    fn s(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn args_defaults_and_flags() {
        assert_eq!(
            parse_args(&[]).unwrap(),
            Args {
                config: None,
                snapshot: None,
                size: (1600, 1000),
                wait: 3,
                local_socket: None,
                help: false,
            }
        );
        let a = parse_args(&s(&[
            "--snapshot",
            "o.png",
            "--size",
            "800x600",
            "--wait",
            "5",
            "--local-socket",
            "x",
        ]))
        .unwrap();
        assert_eq!(
            (a.size, a.wait, a.local_socket.as_deref()),
            ((800, 600), 5, Some("x"))
        );
        assert!(parse_args(&s(&["--size", "800"])).is_err());
        assert!(parse_args(&s(&["--bogus"])).is_err());
    }

    #[test]
    fn help_flag_is_accepted() {
        assert!(parse_args(&s(&["--help"])).unwrap().help);
        assert!(parse_args(&s(&["-h"])).unwrap().help);
        assert!(!parse_args(&[]).unwrap().help);
    }

    #[test]
    fn exclude_matches_exact_and_prefix() {
        let pats = s(&["github.com", "aur.*"]);
        assert!(excluded("github.com", &pats));
        assert!(excluded("aur.archlinux.org", &pats));
        assert!(!excluded("box", &pats));
        assert!(!excluded("github.com.au", &pats));
        assert!(!excluded("x", &[]));
    }

    #[test]
    fn log_tail_keeps_last_mib() {
        assert_eq!(keep_tail(b"short\n", 100), b"short\n");
        // len 12, max 5: cut at 7, which is the second newline.
        assert_eq!(keep_tail(b"aaa\nbbb\nccc\n", 5), b"ccc\n");
        assert_eq!(keep_tail(b"aaaaaaaaaa", 3), b"");
        let big = "line\n".repeat(300_000);
        let t = keep_tail(big.as_bytes(), 1 << 20);
        assert!(t.len() <= 1 << 20 && t.starts_with(b"line\n"));
    }

    #[test]
    fn private_dir_checks_owner_and_fixes_mode() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let uid = std::fs::metadata(t.path()).unwrap().uid();
        let d = t.path().join("c");
        std::fs::create_dir(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_dir(&d, uid));
        assert_eq!(std::fs::metadata(&d).unwrap().mode() & 0o777, 0o700);
        assert!(!private_dir(&d, uid + 1));
        assert!(private_dir(&t.path().join("new/sub"), uid));
    }
}
