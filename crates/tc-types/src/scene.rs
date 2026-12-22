//! Coordinates are logical px for screen and world units for world; the renderer applies the scale factor.

use crate::{Camera, Rect, Rgba, SessionKey, Vec2};

/// The focus light: a rainbow running once around the border, turned by `phase` (turns 0..1).
/// Only `color`'s alpha is used, as the light's opacity.
#[derive(Clone, Debug, PartialEq)]
pub struct Light {
    pub phase: f32,
    pub color: Rgba,
    pub width: f32,
}

/// A side of a rect: where a message link enters a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// Check stroke drawn 0..progress; Diamond = |x|+|y| SDF filling rect.
/// Capsule: a segment a→b (rect-normalized 0..1) of half-width `Shape.radius`, filled with `fill`.
/// Sweep: a band of the rounded border (`border`, `border_w`) moving away from `from`, t 0..1.
#[derive(Clone, Debug, PartialEq)]
pub enum ShapeKind {
    RoundRect,
    Check { progress: f32, boxed: bool },
    Diamond,
    Capsule { a: Vec2, b: Vec2 },
    Sweep { from: Side, t: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub rect: Rect,
    pub radius: f32,
    pub fill: Rgba,
    pub border: Rgba,
    pub border_w: f32,
    pub light: Option<Light>,
    pub kind: ShapeKind,
}

/// pos = top-left; ellipsis past max_w.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub pos: Vec2,
    pub text: String,
    pub size: f32,
    pub weight: u16,
    pub color: Rgba,
    pub max_w: Option<f32>,
    pub mono: bool,
}

/// One point of the cursor's trail, a stroke along its recent path (as in
/// `drawing-cursor.json`): screen pos and stroke width in logical px, `life` 1 → 0 as it ages,
/// `start` = begins a new stroke (no segment joins it to the point before).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrailPoint {
    pub pos: Vec2,
    pub life: f32,
    pub width: f32,
    pub start: bool,
}

/// Sound levels the background shows, lowest pitch first.
pub const BARS: usize = 40;

/// A star falling on a beat: head in screen logical px, `dir` the unit vector it falls along,
/// `tail` in logical px. `color: None` = a tail of rainbow stripes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FallingStar {
    pub head: Vec2,
    pub dir: Vec2,
    pub tail: f32,
    pub alpha: f32,
    pub color: Option<Rgba>,
}

/// What the sound lights on the background; all zero in silence. Levels are 0..1.
#[derive(Clone, Debug, PartialEq)]
pub struct Sky {
    pub bars: [f32; BARS],
    pub bass: f32,
    pub falling: Vec<FallingStar>,
}

impl Default for Sky {
    fn default() -> Sky {
        Sky {
            bars: [0.0; BARS],
            bass: 0.0,
            falling: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrawCmd {
    /// First world cmd; renderer uses time. A screen-locked grid of 5 px cells (6 px pitch):
    /// `sky` lights single-cell stars and falling stars, and cells under `trail` light up,
    /// dithered, in a hue-cycling colour.
    Background {
        trail: Vec<TrailPoint>,
        sky: Sky,
    },
    Shape(Shape),
    Text(TextRun),
    /// rect = letterboxed content area.
    Terminal {
        key: SessionKey,
        rect: Rect,
        alpha: f32,
    },
    ClipPush(Rect),
    ClipPop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub camera: Camera,
    pub viewport: Vec2,
    pub world: Vec<DrawCmd>,
    pub screen: Vec<DrawCmd>,
}
