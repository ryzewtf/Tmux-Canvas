//! Feeding bytes, reading text back, and selection.

use alacritty_terminal::Term;
use alacritty_terminal::event::{EventListener, VoidListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::Processor;

use crate::tile::{TermSize, term_config};

pub fn test_term(cols: u16, rows: u16) -> Term<VoidListener> {
    Term::new(term_config(), &TermSize { cols, rows }, VoidListener)
}

pub fn feed<T: EventListener>(term: &mut Term<T>, bytes: &[u8]) {
    let mut p: Processor = Processor::new();
    p.advance(term, bytes);
}

/// Visible rows, right-trimmed.
pub fn screen_lines<T: EventListener>(term: &Term<T>) -> Vec<String> {
    let grid = term.grid();
    let offset = grid.display_offset() as i32;
    (0..term.screen_lines() as i32)
        .map(|r| {
            let row = &grid[Line(r - offset)];
            let s: String = (0..term.columns())
                .map(|c| &row[Column(c)])
                .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
                .map(|cell| cell.c)
                .collect();
            s.trim_end().to_string()
        })
        .collect()
}

/// Last `n` non-empty rows, excluding the bottom row (tmux status line) and a trailing input
/// box (a rule with a prompt right under it, e.g. Claude Code's `❯`). Rules in ordinary output
/// (test runners, psql tables) have no prompt under them and stay.
pub fn last_lines<T: EventListener>(term: &Term<T>, n: usize) -> Vec<String> {
    let mut lines = screen_lines(term);
    lines.pop();
    lines.retain(|l| !l.is_empty());
    let tail = lines.len().saturating_sub(6);
    let is_prompt = |l: &String| matches!(l.trim_start().chars().next(), Some('❯' | '>'));
    let box_top = (tail..lines.len())
        .find(|&i| is_rule(&lines[i]) && lines.get(i + 1).is_some_and(is_prompt));
    if let Some(i) = box_top {
        lines.truncate(i);
        // The box's own status row above it, right-aligned (e.g. a token counter).
        if lines
            .last()
            .is_some_and(|l| is_right_aligned(l, term.columns()))
        {
            lines.pop();
        }
    }
    lines.split_off(lines.len().saturating_sub(n))
}

/// Numbered choices of a prompt on screen: the last run `1. a`, `2. b`, ... (at least two, no
/// gaps, optional `❯` highlight) among the bottom 15 non-empty lines, with at most 3 non-empty
/// lines after it (footer hint), so a list in Claude's reply is not taken for a prompt.
/// shortcut: a wrapped label (indented 4+, unnumbered, inside a run) is ignored, so its label
/// is cut at the first row; upgrade by joining if cards need the full text.
pub fn prompt_choices(lines: &[String]) -> Vec<String> {
    let lines: Vec<&String> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(15);
    let (mut run, mut best): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut best_end = 0;
    for (i, l) in lines.iter().enumerate().skip(start) {
        let t = l.trim_start();
        let t = t.strip_prefix('❯').unwrap_or(t).trim_start();
        // shortcut: single-digit options only (Claude prompts have ≤ 9); handle "10." if prompts grow.
        let num = t.split_once(". ").and_then(|(n, label)| {
            let mut c = n.chars();
            let d = c.next()?.to_digit(10)?;
            (c.next().is_none() && !label.trim().is_empty()).then(|| (d as usize, label.trim()))
        });
        match num {
            Some((1, label)) => run = vec![label.trim_end_matches(" (esc)").to_string()],
            Some((n, label)) if n == run.len() + 1 => {
                run.push(label.trim_end_matches(" (esc)").to_string())
            }
            Some(_) => run.clear(),
            None if l.len() - t.len() >= 4 && !run.is_empty() => continue,
            None => run.clear(),
        }
        if run.len() >= 2 {
            (best, best_end) = (run.clone(), i);
        }
    }
    if !best.is_empty() && lines.len() - 1 - best_end <= 3 {
        best
    } else {
        vec![]
    }
}

/// Ends within 4 columns of the right edge with more leading space than text: a right-aligned
/// status, not output (deeply indented code ends far from the edge).
fn is_right_aligned(line: &str, columns: usize) -> bool {
    let (len, text) = (line.chars().count(), line.trim_start().chars().count());
    len + 4 >= columns && len - text > text
}

/// A horizontal rule: at least 10 chars, at least 80 % of them box-drawing lines or dashes.
fn is_rule(line: &str) -> bool {
    let t = line.trim();
    let total = t.chars().count();
    let rule = t
        .chars()
        .filter(|c| matches!(c, '─' | '━' | '═' | '-'))
        .count();
    total >= 10 && rule * 5 >= total * 4
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SelKind {
    Simple,
    Word,
    Line,
}

pub fn select_start<T: EventListener>(term: &mut Term<T>, col: u16, row: u16, kind: SelKind) {
    let ty = match kind {
        SelKind::Simple => SelectionType::Simple,
        SelKind::Word => SelectionType::Semantic,
        SelKind::Line => SelectionType::Lines,
    };
    let point = viewport_point(term, col, row);
    term.selection = Some(Selection::new(ty, point, Side::Left));
}

pub fn select_update<T: EventListener>(term: &mut Term<T>, col: u16, row: u16) {
    let point = viewport_point(term, col, row);
    if let Some(sel) = term.selection.as_mut() {
        sel.update(point, Side::Right);
    }
}

pub fn selection_text<T: EventListener>(term: &Term<T>) -> Option<String> {
    term.selection_to_string().filter(|s| !s.is_empty())
}

pub fn select_clear<T: EventListener>(term: &mut Term<T>) {
    term.selection = None;
}

/// Viewport cell -> grid point, clamped to the screen.
pub(crate) fn viewport_point<T>(term: &Term<T>, col: u16, row: u16) -> Point {
    let col = (col as usize).min(term.columns() - 1);
    let row = (row as usize).min(term.screen_lines() - 1);
    Point::new(
        Line(row as i32 - term.grid().display_offset() as i32),
        Column(col),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_prompt_choices_are_read() {
        assert!(prompt_choices(&[]).is_empty());
        assert!(prompt_choices(&["".into(), "  ".into()]).is_empty());
        let lines: Vec<String> = [
            "❯ Run this exact Bash command with the Bash tool: touch /tmp/claude-1000/s/908211080227/scratchpad/spike/t1 && ls -la",
            "  /tmp | head -3",
            "  Creating an empty file named t1 in the working folder",
            "  ⎿  $ touch /tmp/claude-1000/s/908211080227/scratchpad/spike/t1 && ls -la /tmp | head -3",
            "────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
            " Bash command",
            " Create an empty file named t1 in the working folder",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " │ touch /tmp/claude-1000/s/908211080227/scratchpad/spike/t1 && ls -la /tmp | head -3",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. Yes, and allow access to /tmp and touch /tmp/claude-1000/s/908211080227/scratchpad/spike/t1 commands",
            "   3. Yes, and switch to auto mode · auto mode handles these prompts for you",
            "   4. No",
            " tab to amend · ctrl+x r to report unwanted prompt · esc to cancel",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            prompt_choices(&lines),
            [
                "Yes",
                "Yes, and allow access to /tmp and touch /tmp/claude-1000/s/908211080227/scratchpad/spike/t1 commands",
                "Yes, and switch to auto mode · auto mode handles these prompts for you",
                "No"
            ]
        );
        assert!(prompt_choices(&["1. not a prompt".into(), "3. gap".into()]).is_empty());
    }

    #[test]
    fn prompt_choices_ignore_replies_and_join_nothing() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let reply = v(&["1. foo", "2. bar", "text a", "text b", "text c", "text d"]);
        assert!(prompt_choices(&reply).is_empty());
        let wrapped = v(&[
            "Do you want to proceed?",
            "❯ 1. Yes",
            "   2. No, and a very",
            "      long tail (esc)",
            "   3. Maybe",
            " footer",
        ]);
        assert_eq!(prompt_choices(&wrapped), ["Yes", "No, and a very", "Maybe"]);
    }

    #[test]
    fn feed_and_last_lines() {
        let mut t = test_term(20, 4);
        feed(&mut t, b"one\r\ntwo\r\n\r\nstatus");
        assert_eq!(last_lines(&t, 3), ["one", "two"]); // bottom row (status) excluded, empty skipped
    }

    #[test]
    fn last_lines_skip_an_input_box() {
        // Claude Code's bottom: output, rule, prompt, rule, footer; then the tmux status line.
        let mut t = test_term(40, 8);
        let rule = "─".repeat(40);
        let screen = format!(
            "● Sleep finished with exit code 0.\r\n✻ Churned for 1s\r\n\r\n{rule}\r\n❯ \r\n{rule}\r\n  ⏵⏵ accept edits on\r\n[0] 0:claude*"
        );
        feed(&mut t, screen.as_bytes());
        assert_eq!(
            last_lines(&t, 3),
            ["● Sleep finished with exit code 0.", "✻ Churned for 1s"]
        );
    }

    #[test]
    fn last_lines_drop_a_right_aligned_counter_above_the_box() {
        // Claude Code right-aligns a token counter on the row above its input box.
        let mut t = test_term(40, 7);
        let (rule, counter) = ("─".repeat(40), format!("{}1234 tokens", " ".repeat(29)));
        let screen = format!(
            "● All tests pass.\r\n  indented output\r\n{counter}\r\n{rule}\r\n❯ \r\n{rule}\r\n[0] 0:claude*"
        );
        feed(&mut t, screen.as_bytes());
        assert_eq!(
            last_lines(&t, 3),
            ["● All tests pass.", "  indented output"]
        );
    }

    #[test]
    fn last_lines_keep_rules_in_shell_output() {
        // A dash rule that isn't an input box (no prompt glyph right under it) stays.
        let mut t = test_term(80, 6);
        let dashes = "-".repeat(70);
        let screen = format!("...\r\n{dashes}\r\nRan 3 tests in 0.001s\r\nOK\r\n$\r\n[0] 0:zsh*");
        feed(&mut t, screen.as_bytes());
        assert_eq!(last_lines(&t, 3), ["Ran 3 tests in 0.001s", "OK", "$"]);
        let mut t = test_term(40, 6);
        feed(
            &mut t,
            b" id | name\r\n----+------\r\n  1 | ann\r\n(1 row)\r\ndb=#\r\n[0] 0:psql*",
        );
        assert_eq!(last_lines(&t, 3), ["  1 | ann", "(1 row)", "db=#"]);
    }

    #[test]
    fn last_lines_keep_indented_code_above_the_box() {
        // Deep indentation isn't right alignment: only a row reaching the right edge is dropped.
        let mut t = test_term(40, 7);
        let rule = "─".repeat(40);
        let screen = format!(
            "fn main() {{\r\n            }}\r\n{rule}\r\n❯ \r\n{rule}\r\n  footer\r\n[0] 0:claude*"
        );
        feed(&mut t, screen.as_bytes());
        assert_eq!(last_lines(&t, 3), ["fn main() {", "            }"]);
    }

    #[test]
    fn last_lines_keep_plain_output() {
        // a shell screen: no rule line, so the last 3 lines stay as they are, dashes included
        let mut t = test_term(40, 6);
        feed(
            &mut t,
            b"$ make\r\ncc -o app main.c\r\n-- done --\r\n$ ls\r\napp main.c\r\n[0] 0:zsh*",
        );
        assert_eq!(last_lines(&t, 3), ["-- done --", "$ ls", "app main.c"]);
    }

    #[test]
    fn word_selection() {
        let mut t = test_term(20, 1);
        feed(&mut t, b"alpha beta");
        select_start(&mut t, 7, 0, SelKind::Word);
        assert_eq!(selection_text(&t).as_deref(), Some("beta"));
    }
}
