//! Touchpad / wheel scroll accumulation into whole terminal lines.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollInput {
    Pixels { dx: f32, dy: f32 },
    Lines { dx: f32, dy: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollOut {
    None,
    Lines(i32),
    Horizontal(f32),
}

pub struct ScrollAccum {
    line_px: f32,
    acc: f32,
    /// `Some(true)` = horizontal gesture, `Some(false)` = vertical, `None` = no gesture yet.
    axis: Option<bool>,
    last_t: Option<f64>,
}

impl ScrollAccum {
    pub fn new(line_px: f32) -> Self {
        Self {
            line_px,
            acc: 0.,
            axis: None,
            last_t: None,
        }
    }

    pub fn set_line_px(&mut self, px: f32) {
        self.line_px = px;
    }

    pub fn push(&mut self, i: ScrollInput, now: f64) -> ScrollOut {
        let (dx, dy) = match i {
            ScrollInput::Pixels { dx, dy } => (dx, dy),
            ScrollInput::Lines { dx, dy } => (dx * self.line_px, dy * self.line_px),
        };
        if self.last_t.is_none_or(|t| now - t > 0.15) {
            self.acc = 0.;
            self.axis = None;
        }
        self.last_t = Some(now);
        let horizontal = *self.axis.get_or_insert(dx.abs() > dy.abs());
        if horizontal {
            return ScrollOut::Horizontal(dx);
        }
        self.acc += dy;
        let n = (self.acc / self.line_px).trunc();
        self.acc -= n * self.line_px;
        if n == 0. {
            ScrollOut::None
        } else {
            ScrollOut::Lines(n as i32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_accumulate_into_whole_lines() {
        let mut a = ScrollAccum::new(20.);
        let p = |dy| ScrollInput::Pixels { dx: 0., dy };
        assert_eq!(a.push(p(7.), 0.00), ScrollOut::None);
        assert_eq!(a.push(p(7.), 0.01), ScrollOut::None);
        assert_eq!(a.push(p(7.), 0.02), ScrollOut::Lines(1));
        assert_eq!(a.push(p(39.), 0.03), ScrollOut::Lines(2));
    }

    #[test]
    fn axis_locks_per_gesture() {
        let mut a = ScrollAccum::new(10.);
        assert_eq!(
            a.push(ScrollInput::Pixels { dx: 1., dy: 12. }, 0.0),
            ScrollOut::Lines(1)
        );
        assert_eq!(
            a.push(ScrollInput::Pixels { dx: 30., dy: 0. }, 0.05),
            ScrollOut::None
        ); // horizontal ignored mid-gesture
        assert_eq!(
            a.push(ScrollInput::Pixels { dx: 30., dy: 2. }, 0.40),
            ScrollOut::Horizontal(30.)
        ); // new gesture
    }

    #[test]
    fn wheel_lines_and_fractions() {
        let mut a = ScrollAccum::new(16.);
        assert_eq!(
            a.push(ScrollInput::Lines { dx: 0., dy: 3. }, 0.0),
            ScrollOut::Lines(3)
        );
        assert_eq!(
            a.push(ScrollInput::Lines { dx: 0., dy: 0.5 }, 1.0),
            ScrollOut::None
        );
        assert_eq!(
            a.push(ScrollInput::Lines { dx: 0., dy: 0.5 }, 1.05),
            ScrollOut::Lines(1)
        );
    }
}
