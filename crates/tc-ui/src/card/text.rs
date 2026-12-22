use tc_types::SessionInfo;

/// The session's label, plus ` — <folder>` (or ` — <session id>` without a path) when another
/// session on the same host has the same label.
pub(crate) fn display_name(s: &SessionInfo, siblings: &[SessionInfo]) -> String {
    match twin_dir(s, siblings) {
        Some(dir) => format!("{} — {dir}", s.label()),
        None => s.label().to_string(),
    }
}

/// The folder (or session id) that tells `s` apart from a same-label session on its host.
pub(crate) fn twin_dir<'a>(s: &'a SessionInfo, siblings: &[SessionInfo]) -> Option<&'a str> {
    let label = s.label();
    siblings
        .iter()
        .any(|o| o.key != s.key && o.key.host == s.key.host && o.label() == label)
        .then(|| {
            s.path
                .rsplit('/')
                .find(|c| !c.is_empty())
                .unwrap_or(s.key.id.as_str())
        })
}

/// Chars of `size` that fit in `w` (the estimate `est_w` uses; mono cells are 0.6 em).
pub(crate) fn cols(w: f32, size: f32, mono: bool) -> usize {
    let em = if mono { 0.6 } else { 0.55 };
    (w / (em * size)).floor().max(0.0) as usize
}

/// Word-wraps `text` to lines of at most `cols` chars, breaking words longer than a line. Past
/// `max_lines`, the last line ends with `…`.
pub(crate) fn wrap(text: &str, cols: usize, max_lines: usize) -> Vec<String> {
    if cols == 0 || max_lines == 0 {
        return Vec::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur: Vec<char> = Vec::new();
    for word in text.split_whitespace() {
        let mut w: Vec<char> = word.chars().collect();
        while !w.is_empty() {
            let sep = usize::from(!cur.is_empty());
            if cur.len() + sep + w.len() <= cols {
                if sep == 1 {
                    cur.push(' ');
                }
                cur.append(&mut w);
            } else if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur).into_iter().collect());
            } else {
                let rest = w.split_off(cols);
                lines.push(std::mem::replace(&mut w, rest).into_iter().collect());
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur.into_iter().collect());
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            let mut kept: String = last.chars().take(cols - 1).collect();
            kept.truncate(kept.trim_end().len());
            *last = kept + "…";
        }
    }
    lines
}

/// Drops leading `cd <dir> && `, squeezes whitespace, and writes `/home/<u>/` and `/Users/<u>/` as `~/`.
pub(crate) fn short_command(cmd: &str) -> String {
    let mut s = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
    while let Some(rest) = s
        .strip_prefix("cd ")
        .and_then(|r| r.split_once(" && "))
        .filter(|(dir, _)| !dir.contains([';', '|', '&']))
    {
        s = rest.1.to_string();
    }
    let home = |w: &str| {
        let rest = w
            .strip_prefix("/home/")
            .or_else(|| w.strip_prefix("/Users/"))?;
        Some(match rest.split_once('/') {
            Some((_, r)) => format!("~/{r}"),
            None => "~".into(),
        })
    };
    s.split(' ')
        .map(|w| home(w).unwrap_or_else(|| w.to_string()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Fits `s` in `cols` chars: keeps `cols - 3` chars of it, 60% head and the rest tail, joined
/// by ` … ` (spaces at the join trimmed).
pub(crate) fn middle_ellipsis(s: &str, cols: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= cols {
        return s.to_string();
    }
    if cols < 3 {
        return "…".into();
    }
    let keep = cols - 3;
    let head = keep * 3 / 5;
    let h: String = c[..head].iter().collect();
    let t: String = c[c.len() - (keep - head)..].iter().collect();
    format!("{} … {}", h.trim_end(), t.trim_start())
}

/// `Edit: /a/b/auth.rs` -> `Edit · auth.rs`; `Bash: cmd` -> `$ cmd` (shortened); bare `Task` as is.
pub(crate) fn tool_chip(tool: &str) -> String {
    let Some((name, input)) = tool.split_once(": ") else {
        return tool.to_string();
    };
    if name == "Bash" {
        return format!("$ {}", short_command(input));
    }
    let input = match input.starts_with('/') {
        true => input.rsplit('/').next().unwrap_or(input),
        false => input,
    };
    format!("{name} · {input}")
}

/// The tool's name: the text before `": "`.
pub(crate) fn tool_name(tool: &str) -> &str {
    tool.split_once(": ").map_or(tool, |(n, _)| n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_breaks_on_words_and_ellipsizes() {
        assert_eq!(wrap("aa bb cc dd", 5, 3), ["aa bb", "cc dd"]);
        assert_eq!(wrap("aaaa bbbb cccc dddd", 4, 2), ["aaaa", "bbb…"]);
        assert_eq!(wrap("aa bb cc", 4, 2), ["aa", "bb…"]);
        assert_eq!(wrap("abcdefghij", 4, 3), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("x  é\tü", 10, 3), ["x é ü"]);
        assert!(wrap("", 10, 3).is_empty());
        assert!(wrap("abc", 0, 3).is_empty());
    }

    #[test]
    fn commands_are_shortened() {
        assert_eq!(
            short_command("cd /home/ryze/p && cd x &&  cargo   test -p tc-hook"),
            "cargo test -p tc-hook"
        );
        assert_eq!(short_command("ls /home/ryze/Desktop"), "ls ~/Desktop");
        assert_eq!(short_command("/home/ryze"), "~");
        assert_eq!(short_command("cd /home/ryze"), "cd ~");
        assert_eq!(
            middle_ellipsis("cargo test --workspace 2>&1 | tail -40", 21),
            "cargo test … tail -40"
        );
        assert_eq!(middle_ellipsis("short", 20), "short");
        assert_eq!(middle_ellipsis("abcdef", 1), "…");
        // Never wider than asked: the card clips anything past `cols`.
        let long = "ping -c 25 -i 1 127.0.0.1 > /dev/null 2>&1 && ls -la /x | sort -k9 | head -20";
        assert!((3..60).all(|n| middle_ellipsis(long, n).chars().count() <= n));
        assert_eq!(short_command("cd a; rm x && make"), "cd a; rm x && make");
    }

    #[test]
    fn tool_chips_read_plainly() {
        assert_eq!(
            tool_chip("Edit: /home/ryze/p/src/auth.rs"),
            "Edit · auth.rs"
        );
        assert_eq!(tool_chip("Bash: cd /x && make"), "$ make");
        assert_eq!(tool_chip("Grep: rate_limit"), "Grep · rate_limit");
        assert_eq!(tool_name("WebFetch: https://x"), "WebFetch");
    }
}
