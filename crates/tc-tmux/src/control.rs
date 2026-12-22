//! tmux control-mode (`-C`) line parser.

#[derive(Clone, Debug, PartialEq)]
pub enum CtlItem {
    /// `ours`: the `%begin` flags field is `1`, i.e. a reply to a command this client sent;
    /// tmux also emits flag-0 blocks for commands it runs itself (hooks, the attach).
    Reply {
        ok: bool,
        ours: bool,
        lines: Vec<String>,
    },
    Exit(Option<String>),
    Notice(String),
}

#[derive(Default)]
pub struct CtlParser {
    /// `"T N F"` of the open `%begin` block, and its output so far.
    open: Option<(String, Vec<String>)>,
}

impl CtlParser {
    /// Feed one line (without the newline); returns an item when one completes.
    pub fn push(&mut self, line: &str) -> Option<CtlItem> {
        if let Some((tag, lines)) = &mut self.open {
            let close = [("%end ", true), ("%error ", false)]
                .into_iter()
                .find_map(|(p, ok)| (line.strip_prefix(p) == Some(tag.as_str())).then_some(ok));
            let Some(ok) = close else {
                lines.push(line.to_string()); // output, even when it starts with '%'
                return None;
            };
            let ours = tag.rsplit(' ').next() == Some("1");
            let lines = std::mem::take(lines);
            self.open = None;
            return Some(CtlItem::Reply { ok, ours, lines });
        }
        if let Some(tag) = line.strip_prefix("%begin ") {
            self.open = Some((tag.to_string(), Vec::new()));
            None
        } else if line == "%exit" {
            Some(CtlItem::Exit(None))
        } else if let Some(reason) = line.strip_prefix("%exit ") {
            Some(CtlItem::Exit(Some(reason.to_string())))
        } else if line.starts_with('%') {
            Some(CtlItem::Notice(line.to_string()))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_with_percent_lines() {
        let mut p = CtlParser::default();
        assert_eq!(p.push("%begin 1 7 1"), None);
        assert_eq!(p.push("%weird line"), None);
        assert_eq!(
            p.push("%end 1 7 1"),
            Some(CtlItem::Reply {
                ok: true,
                ours: true,
                lines: vec!["%weird line".into()]
            })
        );
    }

    #[test]
    fn flag_zero_block_is_not_ours() {
        let mut p = CtlParser::default();
        p.push("%begin 1 9 0");
        p.push("hi");
        assert_eq!(
            p.push("%end 1 9 0"),
            Some(CtlItem::Reply {
                ok: true,
                ours: false,
                lines: vec!["hi".into()]
            })
        );
        p.push("%begin 1 10 1");
        assert_eq!(
            p.push("%end 1 10 1"),
            Some(CtlItem::Reply {
                ok: true,
                ours: true,
                lines: vec![]
            })
        );
    }

    #[test]
    fn error_block_and_exit() {
        let mut p = CtlParser::default();
        p.push("%begin 1 8 1");
        p.push("no such session");
        assert_eq!(
            p.push("%error 1 8 1"),
            Some(CtlItem::Reply {
                ok: false,
                ours: true,
                lines: vec!["no such session".into()]
            })
        );
        assert_eq!(
            p.push("%exit server exited"),
            Some(CtlItem::Exit(Some("server exited".into())))
        );
        assert_eq!(
            p.push("%sessions-changed"),
            Some(CtlItem::Notice("%sessions-changed".into()))
        );
    }
}
