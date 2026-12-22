use crate::{AgentStatus, Rgba};

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub void: Rgba,
    pub grid: Rgba,
    pub surface: Rgba,
    pub line: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    /// Text and glyphs drawn on a status-coloured fill.
    pub ink: Rgba,
    /// Raised controls: buttons, kbd chips, quiet dock items.
    pub raised: Rgba,
    /// Hovered or selected row.
    pub hover: Rgba,
    /// Strong borders: host chips, frame outlines.
    pub edge: Rgba,
    /// Secondary body text.
    pub soft: Rgba,
    /// Least important text.
    pub faint: Rgba,
    pub asking: Rgba,
    pub running: Rgba,
    pub working: Rgba,
    pub done: Rgba,
    pub error: Rgba,
    /// Inter-tile messages: bulges and the arrival sweep.
    pub message: Rgba,
    /// The "You should know" badge.
    pub note: Rgba,
    pub term_bg: Rgba,
    pub term_fg: Rgba,
    pub ansi: [Rgba; 16],
}

impl Default for Theme {
    /// The 2026-12-13 wireframe palette; terminal colors are a [call].
    fn default() -> Theme {
        let h = Rgba::hex;
        Theme {
            void: h(0x000000),
            grid: h(0x101010),
            surface: h(0x0A0A0A),
            line: h(0x1F1F1F),
            text: h(0xEDEDED),
            muted: h(0x8A8A8A),
            ink: h(0x000000),
            raised: h(0x141414),
            hover: h(0x161616),
            edge: h(0x2A2A2A),
            soft: h(0xA8A8A8),
            faint: h(0x6B6B6B),
            asking: h(0xE8A93B),
            running: h(0xA47CFF),
            working: h(0xE6E6E6),
            done: h(0x2FBF71),
            error: h(0xE5484D),
            message: h(0xFF5FC8),
            note: h(0x4C8DFF),
            term_bg: h(0x050505),
            term_fg: h(0xD7DAE0),
            ansi: [
                h(0x1A1C20),
                h(0xE5484D),
                h(0x2FBF71),
                h(0xE8A93B),
                h(0x4C8DFF),
                h(0xA47CFF),
                h(0x4CC9D9),
                h(0xC9CCD1),
                h(0x4A4F57),
                h(0xFF6B6F),
                h(0x5BD68F),
                h(0xF5C25F),
                h(0x7AA9FF),
                h(0xC0A3FF),
                h(0x7FDDE8),
                h(0xEDEDEF),
            ],
        }
    }
}

/// Opacity of the status color on a tile's title bar.
pub const TITLE_TINT: f32 = 0.28;

impl Theme {
    /// None -> line.
    pub fn status(&self, s: AgentStatus) -> Rgba {
        match s {
            AgentStatus::None => self.line,
            AgentStatus::Done => self.done,
            AgentStatus::Working => self.working,
            AgentStatus::Running => self.running,
            AgentStatus::Exited => self.error,
            AgentStatus::Asking => self.asking,
        }
    }

    /// A solid title bar (zoomed out) as (fill, text): status colour with
    /// `ink` when it needs you, a dark tint of the status otherwise.
    pub fn solid_bar(&self, s: AgentStatus) -> (Rgba, Rgba) {
        match s {
            AgentStatus::Asking | AgentStatus::Exited => (self.status(s), self.ink),
            AgentStatus::Running => (Rgba::hex(0x2A2238), self.text),
            AgentStatus::Working => (Rgba::hex(0x1A1A1A), self.text),
            AgentStatus::Done => (Rgba::hex(0x10291C), self.text),
            AgentStatus::None => (Rgba::hex(0x0E0E0E), Rgba::hex(0xB8B8B8)),
        }
    }

    /// The tile title bar fill: the status color at TITLE_TINT over
    /// `surface`; no status -> plain surface.
    pub fn status_bar(&self, s: AgentStatus) -> Rgba {
        match s {
            AgentStatus::None => self.surface,
            _ => self.status(s).alpha(TITLE_TINT),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_bar_is_status_fill_with_ink_when_it_needs_you() {
        let t = Theme::default();
        assert_eq!(
            t.solid_bar(AgentStatus::Asking),
            (t.asking, Rgba::hex(0x000000))
        );
        assert_eq!(t.solid_bar(AgentStatus::Exited), (t.error, t.ink));
        assert_eq!(
            t.solid_bar(AgentStatus::Done),
            (Rgba::hex(0x10291C), t.text)
        );
        assert_eq!(
            t.solid_bar(AgentStatus::None),
            (Rgba::hex(0x0E0E0E), Rgba::hex(0xB8B8B8))
        );
    }
}
