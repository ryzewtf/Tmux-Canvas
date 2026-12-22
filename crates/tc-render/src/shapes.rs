//! Instanced SDF shapes (`shapes.wgsl`): rounded box, diamond, check, focus light.

use tc_types::{Rect, Rgba, Shape, ShapeKind, Side};

/// One shape in physical px; colors stay sRGB (the vertex stage linearizes).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ShapeInstance {
    rect: [f32; 4],
    fill: [f32; 4],
    border: [f32; 4],
    light: [f32; 4],
    params: [f32; 4],
    kind: [f32; 4],
}

impl ShapeInstance {
    pub(crate) const ATTRS: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
        0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4
    ];

    /// `r` is already in physical px; `k` scales the lengths (radius, border, light width).
    pub(crate) fn from_shape(s: &Shape, r: Rect, k: f32) -> ShapeInstance {
        let (kind, progress, boxed) = match s.kind {
            ShapeKind::RoundRect => (0.0, 0.0, 1.0),
            ShapeKind::Check { progress, boxed } => (1.0, progress, boxed as u8 as f32),
            ShapeKind::Diamond => (2.0, 0.0, 1.0),
            ShapeKind::Capsule { .. } => (3.0, 0.0, 1.0),
            ShapeKind::Sweep { from, t } => {
                let side = match from {
                    Side::Left => 0.0,
                    Side::Right => 1.0,
                    Side::Top => 2.0,
                    Side::Bottom => 3.0,
                };
                (4.0, t, side)
            }
        };
        // Capsule and Sweep never carry a focus light (the light slot holds the endpoints).
        let lit = if kind >= 3.0 { None } else { s.light.as_ref() };
        let (mut light, width, phase, on) = match lit {
            Some(l) => (l.color.0, l.width * k, l.phase, 1.0),
            None => ([0.0; 4], 0.0, 0.0, 0.0),
        };
        if let ShapeKind::Capsule { a, b } = s.kind {
            light = [a.x, a.y, b.x, b.y];
        }
        ShapeInstance {
            rect: [r.x, r.y, r.w, r.h],
            fill: s.fill.0,
            border: s.border.0,
            light,
            params: [s.radius * k, s.border_w * k, width, phase],
            kind: [kind, progress, boxed, on],
        }
    }

    /// A plain filled rect (terminal placeholders).
    pub(crate) fn fill(r: Rect, color: Rgba) -> ShapeInstance {
        ShapeInstance {
            rect: [r.x, r.y, r.w, r.h],
            fill: color.0,
            border: color.0,
            light: [0.0; 4],
            params: [0.0; 4],
            kind: [0.0, 0.0, 1.0, 0.0],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_types::{Light, Theme, Vec2};

    fn sh(kind: ShapeKind) -> Shape {
        let t = Theme::default();
        Shape {
            rect: Rect::new(0., 0., 100., 20.),
            radius: 3.0,
            fill: t.surface,
            border: t.line,
            border_w: 2.0,
            light: None,
            kind,
        }
    }

    #[test]
    fn capsule_packs_endpoints() {
        let s = sh(ShapeKind::Capsule {
            a: Vec2::new(0.1, 0.5),
            b: Vec2::new(0.9, 0.25),
        });
        let i = ShapeInstance::from_shape(&s, s.rect, 2.0);
        assert_eq!(i.kind[0], 3.0);
        assert_eq!(i.kind[3], 0.0);
        assert_eq!(i.light, [0.1, 0.5, 0.9, 0.25]);
        assert_eq!(i.params[0], 6.0);
    }

    #[test]
    fn sweep_packs_side_and_t() {
        let mut s = sh(ShapeKind::Sweep {
            from: Side::Bottom,
            t: 0.25,
        });
        s.light = Some(Light {
            color: Rgba::hex(0xFFFFFF),
            width: 4.0,
            phase: 0.0,
        });
        let i = ShapeInstance::from_shape(&s, s.rect, 1.0);
        assert_eq!(
            (i.kind[0], i.kind[1], i.kind[2], i.kind[3]),
            (4.0, 0.25, 3.0, 0.0)
        );
    }
}
