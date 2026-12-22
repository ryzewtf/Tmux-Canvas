#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// sRGB-encoded components 0..1, straight alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgba(pub [f32; 4]);

/// screen = (world - center) * zoom + viewport / 2   (logical px)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub center: Vec2,
    pub zoom: f32,
}

impl Vec2 {
    pub const fn new(x: f32, y: f32) -> Vec2 {
        Vec2 { x, y }
    }

    pub fn len(self) -> f32 {
        self.x.hypot(self.y)
    }
}

impl std::ops::Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x + o.x, self.y + o.y)
    }
}

impl std::ops::Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x - o.x, self.y - o.y)
    }
}

impl std::ops::Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, k: f32) -> Vec2 {
        Vec2::new(self.x * k, self.y * k)
    }
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// Half-open: x <= p.x < x+w.
    pub fn contains(&self, p: Vec2) -> bool {
        self.x <= p.x && p.x < self.right() && self.y <= p.y && p.y < self.bottom()
    }

    pub fn center(&self) -> Vec2 {
        Vec2::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Touching edges = false.
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    pub fn inflate(&self, d: f32) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }

    pub fn union(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect::new(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }

    /// 0 inside.
    pub fn distance_to(&self, p: Vec2) -> f32 {
        let dx = (self.x - p.x).max(p.x - self.right()).max(0.0);
        let dy = (self.y - p.y).max(p.y - self.bottom()).max(0.0);
        dx.hypot(dy)
    }

    pub fn lerp(&self, o: &Rect, t: f32) -> Rect {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Rect::new(
            l(self.x, o.x),
            l(self.y, o.y),
            l(self.w, o.w),
            l(self.h, o.h),
        )
    }
}

/// One shared conversion so `hex` and `parse` give bit-identical channels.
const fn channel(c: u32) -> f32 {
    (c & 0xFF) as f32 / 255.0
}

impl Rgba {
    /// Alpha 1.
    pub const fn hex(rgb: u32) -> Rgba {
        Rgba([channel(rgb >> 16), channel(rgb >> 8), channel(rgb), 1.0])
    }

    /// "#RRGGBB" | "#RRGGBBAA", case-insensitive.
    pub fn parse(s: &str) -> Option<Rgba> {
        let h = s.strip_prefix('#')?;
        if !(h.len() == 6 || h.len() == 8) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut c = Rgba::hex(u32::from_str_radix(&h[..6], 16).ok()?);
        if h.len() == 8 {
            c.0[3] = channel(u32::from_str_radix(&h[6..], 16).ok()?);
        }
        Some(c)
    }

    /// Multiplies alpha.
    pub fn alpha(self, a: f32) -> Rgba {
        let [r, g, b, al] = self.0;
        Rgba([r, g, b, al * a])
    }
}

impl Default for Camera {
    fn default() -> Camera {
        Camera {
            center: Vec2::default(),
            zoom: 1.0,
        }
    }
}

impl Camera {
    pub fn to_screen(&self, world: Vec2, viewport: Vec2) -> Vec2 {
        (world - self.center) * self.zoom + viewport * 0.5
    }

    pub fn to_world(&self, screen: Vec2, viewport: Vec2) -> Vec2 {
        (screen - viewport * 0.5) * (1.0 / self.zoom) + self.center
    }

    pub fn rect_to_screen(&self, r: Rect, viewport: Vec2) -> Rect {
        let p = self.to_screen(Vec2::new(r.x, r.y), viewport);
        Rect::new(p.x, p.y, r.w * self.zoom, r.h * self.zoom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentStatus, Theme, theme::TITLE_TINT};

    #[test]
    fn camera_roundtrip() {
        let c = Camera {
            center: Vec2::new(100., 50.),
            zoom: 0.5,
        };
        let vp = Vec2::new(800., 600.);
        let w = Vec2::new(-30., 420.);
        let back = c.to_world(c.to_screen(w, vp), vp);
        assert!((back.x - w.x).abs() < 1e-3 && (back.y - w.y).abs() < 1e-3);
        assert_eq!(c.to_screen(Vec2::new(100., 50.), vp), Vec2::new(400., 300.));
    }

    #[test]
    fn rgba_parse() {
        assert_eq!(Rgba::parse("#0A0B0D"), Some(Rgba::hex(0x0A0B0D)));
        assert_eq!(Rgba::parse("#ffffff80").unwrap().0[3], 128.0 / 255.0);
        assert_eq!(Rgba::parse("0A0B0D"), None);
    }

    #[test]
    fn rect_basics() {
        let r = Rect::new(0., 0., 10., 10.);
        assert!(r.contains(Vec2::new(0., 0.)) && !r.contains(Vec2::new(10., 5.)));
        assert!(!r.intersects(&Rect::new(10., 0., 5., 5.)));
        assert_eq!(r.distance_to(Vec2::new(13., 14.)), 5.0);
    }

    #[test]
    fn status_order_is_urgency() {
        use AgentStatus::*;
        assert!(
            Asking > Exited
                && Exited > Running
                && Running > Working
                && Working > Done
                && Done > None
        );
        // Hooks before version 6 still write "waiting" a minute after a turn: that is Done.
        assert_eq!(AgentStatus::parse("waiting"), Done);
        assert_eq!(AgentStatus::parse("bogus"), None);
    }

    #[test]
    fn theme_title_bar_is_tinted_by_status() {
        let t = Theme::default();
        assert_eq!(
            t.status_bar(AgentStatus::Asking),
            t.asking.alpha(TITLE_TINT)
        );
        assert_eq!(
            t.status_bar(AgentStatus::Working),
            t.working.alpha(TITLE_TINT)
        );
        assert_eq!(t.status_bar(AgentStatus::None), t.surface);
        assert_eq!(t.status(AgentStatus::None), t.line);
    }
}
