//! Concrete host aliases from `~/.ssh/config` (spec §5.2).

use std::path::{Path, PathBuf};

const MAX_INCLUDE_DEPTH: u32 = 8;

/// Reads `ssh_dir/config`; a missing file gives an empty list.
pub fn aliases_from_ssh_config(ssh_dir: &Path) -> Vec<String> {
    let mut all = Vec::new();
    read_file(&ssh_dir.join("config"), ssh_dir, 0, &mut all);
    let mut out: Vec<String> = Vec::new();
    for a in all {
        if !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

fn read_file(path: &Path, ssh_dir: &Path, depth: u32, out: &mut Vec<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // `Keyword args` or `Keyword=args` / `Keyword = args`.
        let Some((kw, rest)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        let rest = rest.trim_start();
        let args = words(rest.strip_prefix('=').unwrap_or(rest));
        if kw.eq_ignore_ascii_case("host") {
            out.extend(args.into_iter().filter(|a| {
                // a leading `-` would reach ssh as an option (e.g. -oProxyCommand)
                !a.contains(['*', '?', '!'])
                    && !a.starts_with('-')
                    && !a.eq_ignore_ascii_case("localhost")
                    && a != "127.0.0.1"
            }));
        } else if kw.eq_ignore_ascii_case("include") && depth < MAX_INCLUDE_DEPTH {
            for a in args {
                for f in expand_include(&a, ssh_dir) {
                    read_file(&f, ssh_dir, depth + 1, out);
                }
            }
        }
    }
}

/// Splits ssh config arguments on whitespace, honoring '…' / "…" quoting; a `#` word ends the line.
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    let mut quote = None;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.get_or_insert_default().push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                cur.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => out.extend(cur.take()),
            (None, '#') if cur.is_none() => break,
            (None, c) => cur.get_or_insert_default().push(c),
        }
    }
    out.extend(cur);
    out
}

fn expand_include(arg: &str, ssh_dir: &Path) -> Vec<PathBuf> {
    let path = if let Some(rest) = arg.strip_prefix("~/") {
        std::env::var_os("HOME").map_or_else(|| ssh_dir.join(rest), |h| PathBuf::from(h).join(rest))
    } else {
        ssh_dir.join(arg) // join keeps an absolute `arg` as is
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !name.contains(['*', '?']) {
        return vec![path];
    }
    let dir = path.parent().unwrap_or(ssh_dir);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| glob_match(name.as_bytes(), e.file_name().to_string_lossy().as_bytes()))
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

/// Drops aliases that log in as the same user@host:port as another: they share one tmux server,
/// so each would show (and act on) the same sessions. Resolves each with `ssh -G` (local, no
/// network); an alias it can't resolve is kept as is.
pub fn dedupe_logins(ssh_dir: &Path, aliases: Vec<String>) -> Vec<String> {
    let config = ssh_dir.join("config");
    let resolved = aliases
        .into_iter()
        .map(|a| {
            let out = std::process::Command::new("ssh")
                .args(["-G", "-F"])
                .arg(&config)
                .arg(&a)
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output();
            let g = match out {
                Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
                _ => {
                    log::warn!("ssh -G {a} failed; not merging it with other aliases");
                    String::new()
                }
            };
            (a, g)
        })
        .collect();
    one_alias_per_login(resolved)
}

/// `(alias, ssh -G output)` → one alias per login, in first-seen order. Per login it keeps the
/// first alias without a `RemoteCommand` (our commands override it anyway, so that alias is the
/// one whose plain `ssh` matches what we run), else the first.
fn one_alias_per_login(resolved: Vec<(String, String)>) -> Vec<String> {
    let mut kept: Vec<(Option<String>, String, bool)> = Vec::new();
    for (alias, g) in resolved {
        let field = |k: &str| {
            g.lines()
                .find_map(|l| l.split_once(' ').filter(|(key, _)| *key == k))
                .map(|(_, v)| v.to_string())
        };
        let login = match (field("user"), field("hostname"), field("port")) {
            (Some(u), Some(h), Some(p)) => Some(format!("{u}@{h}:{p}")),
            _ => None,
        };
        let has_rc = field("remotecommand").is_some();
        match kept
            .iter_mut()
            .find(|(l, ..)| login.is_some() && *l == login)
        {
            Some(slot) => {
                log::info!("{alias} and {} reach the same login; showing one", slot.1);
                if slot.2 && !has_rc {
                    (slot.1, slot.2) = (alias, false);
                }
            }
            None => kept.push((login, alias, has_rc)),
        }
    }
    kept.into_iter().map(|(_, a, _)| a).collect()
}

/// `*` and `?` wildcard match on one file name.
fn glob_match(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) {
        (None, _) => s.is_empty(),
        (Some(b'*'), _) => glob_match(&p[1..], s) || (!s.is_empty() && glob_match(p, &s[1..])),
        (Some(b'?'), Some(_)) => glob_match(&p[1..], &s[1..]),
        (Some(a), Some(b)) if a == b => glob_match(&p[1..], &s[1..]),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_for_the_same_login_merge_into_the_plain_one() {
        let g = |host: &str, user: &str, rc: bool| {
            let rc = if rc { "remotecommand sh -c x\n" } else { "" };
            format!("user {user}\nhostname {host}\nport 22\nuserknownhostsfile ~/.k\n{rc}")
        };
        let resolved = vec![
            ("dev".to_string(), g("10.0.0.1", "a", true)),
            ("box".to_string(), g("10.0.0.2", "a", false)),
            ("dev-plain".to_string(), g("10.0.0.1", "a", true)),
            ("dev-vsc".to_string(), g("10.0.0.1", "a", false)),
            ("dev-root".to_string(), g("10.0.0.1", "root", false)),
            ("broken".to_string(), String::new()),
            ("broken2".to_string(), String::new()),
        ];
        assert_eq!(
            one_alias_per_login(resolved),
            ["dev-vsc", "box", "dev-root", "broken", "broken2"]
        );
    }

    #[test]
    fn ssh_config_real_world() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("config.d")).unwrap();
        std::fs::write(d.path().join("config"), "# c\nHost devbox gpu-1\n  HostName 10.0.0.2\nhost=web\nHost *\n  User x\nHost !bad ok?\nMatch host foo\nInclude config.d/*.conf\nHOST devbox\nHost localhost\n").unwrap();
        std::fs::write(d.path().join("config.d/b.conf"), "Host beta\n").unwrap();
        std::fs::write(d.path().join("config.d/a.conf"), "Host alpha\n").unwrap();
        assert_eq!(
            aliases_from_ssh_config(d.path()),
            ["devbox", "gpu-1", "web", "alpha", "beta"]
        );
    }

    #[test]
    fn dash_aliases_are_skipped() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("config"), "Host -oProxyCommand=x good\n").unwrap();
        assert_eq!(aliases_from_ssh_config(d.path()), ["good"]);
    }

    #[test]
    fn missing_config_is_empty() {
        assert!(aliases_from_ssh_config(Path::new("/nonexistent")).is_empty());
    }
}
