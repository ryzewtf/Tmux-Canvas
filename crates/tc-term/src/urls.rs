//! URL under a cell.

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;

use crate::text::viewport_point;

/// http(s):// and mailto: only [call]. `col`, `row` are viewport cells.
/// A row whose last cell is filled continues onto the next row (tmux and full-screen apps
/// hard-wrap with cursor moves, not WRAPLINE); a URL stops at a pane border `│`.
pub fn url_at<T: EventListener>(term: &Term<T>, col: u16, row: u16) -> Option<String> {
    let point = viewport_point(term, col, row);
    let grid = term.grid();
    let off = grid.display_offset() as i32;
    let line = |r: usize| Line(r as i32 - off);
    let last = term.last_column();
    let joins = |r: usize| {
        let cell = &grid[line(r)][last];
        cell.flags.contains(Flags::WRAPLINE) || cell.c != ' '
    };
    let r = (point.line.0 + off) as usize;
    let mut top = r;
    while top > 0 && joins(top - 1) {
        top -= 1;
    }
    let mut bottom = r;
    while bottom + 1 < term.screen_lines() && joins(bottom) {
        bottom += 1;
    }
    let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
    let cells: Vec<(Point, char)> = (top..=bottom)
        .flat_map(|r| (0..term.columns()).map(move |c| Point::new(line(r), Column(c))))
        .filter(|&p| !grid[p].flags.intersects(spacer))
        .map(|p| (p, grid[p].c))
        .collect();
    let chars: Vec<char> = cells.iter().map(|&(_, c)| c).collect();
    let mut i = 0;
    while i < chars.len() {
        let Some(n) = prefix_len(&chars[i..]) else {
            i += 1;
            continue;
        };
        let body = chars[i + n..].iter().take_while(|&&c| url_char(c)).count();
        if body == 0 {
            i += 1;
            continue;
        }
        let end = i + n + body;
        if (cells[i].0..=cells[end - 1].0).contains(&point) {
            return Some(chars[i..end].iter().collect());
        }
        i = end;
    }
    None
}

/// Length of a case-insensitive `https://`, `http://` or `mailto:` at the start of `s`.
fn prefix_len(s: &[char]) -> Option<usize> {
    let head: String = s.iter().take(8).map(|c| c.to_ascii_lowercase()).collect();
    ["https://", "http://", "mailto:"]
        .into_iter()
        .find(|p| head.starts_with(p))
        .map(str::len)
}

/// alacritty's default hint character class, plus the tmux pane border `│`.
fn url_char(c: char) -> bool {
    !(c.is_control() || c.is_whitespace() || "<>\"{|}^⟨⟩`\\│".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{feed, test_term};

    #[test]
    fn url_under_cursor() {
        let mut t = test_term(60, 2);
        feed(&mut t, b"see https://example.com/a?b=1 now");
        assert_eq!(
            url_at(&t, 10, 0).as_deref(),
            Some("https://example.com/a?b=1")
        );
        assert_eq!(url_at(&t, 1, 0), None);
    }

    #[test]
    fn url_at_twice_same_answer() {
        let mut t = test_term(60, 2);
        feed(&mut t, b"go https://a.example/x then https://b.example/y");
        let a = url_at(&t, 8, 0);
        assert_eq!(a.as_deref(), Some("https://a.example/x"));
        assert_eq!(url_at(&t, 8, 0), a);
        assert_eq!(url_at(&t, 35, 0).as_deref(), Some("https://b.example/y"));
        assert_eq!(url_at(&t, 8, 0), a);
    }

    #[test]
    fn url_stops_at_pane_border() {
        let mut t = test_term(40, 2);
        feed(&mut t, "https://a.example/x│other".as_bytes());
        assert_eq!(url_at(&t, 5, 0).as_deref(), Some("https://a.example/x"));
        assert_eq!(url_at(&t, 22, 0), None);
    }

    #[test]
    fn url_continues_after_a_hard_wrap() {
        let mut t = test_term(80, 3);
        let url = format!("https://example.com/{}", "a".repeat(80));
        assert_eq!(url.len(), 100);
        // Second row placed by a cursor move: the first row has no WRAPLINE.
        let screen = format!("{}\x1b[2;1H{} tail", &url[..80], &url[80..]);
        feed(&mut t, screen.as_bytes());
        assert_eq!(url_at(&t, 10, 0).as_deref(), Some(url.as_str()));
        assert_eq!(url_at(&t, 3, 1).as_deref(), Some(url.as_str()));
        assert_eq!(url_at(&t, 22, 1), None);
    }
}
