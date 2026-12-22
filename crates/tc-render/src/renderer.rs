use std::ops::Range;

use tc_types::{BARS, DrawCmd, FallingStar, Rect, Scene, Theme, TrailPoint};

use crate::composite::{self, TermInstance};
use crate::shapes::ShapeInstance;
use crate::text::{TextItem, TextLayer};
use crate::{Fonts, Gpu, TermCache, background};

pub const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Mirrors `Globals` in every .wgsl file.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    target_px: [f32; 2],
    viewport: [f32; 2],
    cam_center: [f32; 2],
    zoom: f32,
    scale: f32,
    time: f32,
    /// Points used in `trail`.
    trail_n: f32,
    /// Stars used in `falling`.
    falling_n: u32,
    /// How hard the bass hits, 0..1: brightens the stars.
    bass: f32,
    void_c: [f32; 4],
    grid: [f32; 4],
    /// Trail bounding box, physical px: x0, y0, x1, y1.
    trail_box: [f32; 4],
    /// The trail, oldest first: physical px x, y, life, width (negative = starts a stroke).
    trail: [[f32; 4]; TRAIL_MAX],
    /// Falling stars, see `pack_falling`.
    falling: [[f32; 4]; 3 * STAR_MAX],
    /// Sound levels, 4 per vector.
    bars: [[f32; 4]; BARS / 4],
}

/// Falling stars drawn; older ones are dropped. Matches background.wgsl.
const STAR_MAX: usize = 16;

/// The newest `STAR_MAX` falling stars as background.wgsl reads them, 3 vectors each: head,
/// dir | tail, alpha, 1 = rainbow, _ | colour. Logical px. And their count.
fn pack_falling(stars: &[FallingStar]) -> ([[f32; 4]; 3 * STAR_MAX], usize) {
    let mut out = [[0.0; 4]; 3 * STAR_MAX];
    let newest = &stars[stars.len().saturating_sub(STAR_MAX)..];
    for (o, s) in out.as_chunks_mut::<3>().0.iter_mut().zip(newest) {
        let rainbow = s.color.is_none() as u32 as f32;
        o[0] = [s.head.x, s.head.y, s.dir.x, s.dir.y];
        o[1] = [s.tail, s.alpha, rainbow, 0.0];
        o[2] = s.color.unwrap_or_default().0;
    }
    (out, newest.len())
}

/// Trail points drawn; older ones are dropped. Matches background.wgsl.
pub const TRAIL_MAX: usize = 64;

/// The newest `TRAIL_MAX` trail points in physical px as (x, y, life, width), width negated
/// on a point that starts a stroke; their count; and their bounding box (x0, y0, x1, y1)
/// grown by half the widest stroke, so the shader skips pixels far from the trail.
fn pack_trail(trail: &[TrailPoint], scale: f32) -> ([[f32; 4]; TRAIL_MAX], usize, [f32; 4]) {
    let mut out = [[0.0; 4]; TRAIL_MAX];
    let newest = &trail[trail.len().saturating_sub(TRAIL_MAX)..];
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut half: f32 = 0.0;
    for (o, p) in out.iter_mut().zip(newest) {
        let (x, y, w) = (p.pos.x * scale, p.pos.y * scale, p.width * scale);
        *o = [x, y, p.life.clamp(0.0, 1.0), if p.start { -w } else { w }];
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        half = half.max(w / 2.0);
    }
    if newest.is_empty() {
        return (out, 0, [0.0; 4]);
    }
    let g = half + 2.0;
    (out, newest.len(), [b[0] - g, b[1] - g, b[2] + g, b[3] + g])
}

enum Draw {
    Background,
    Shapes(Range<u32>),
    Text(usize),
    Term(u32),
}

/// One draw in command order, with its scissor in physical px (x0, y0, x1, y1).
struct Step {
    draw: Draw,
    clip: [f32; 4],
}

/// `render`'s per-frame lists, kept between frames so a frame doesn't allocate them anew.
#[derive(Default)]
struct Scratch {
    steps: Vec<Step>,
    shapes: Vec<ShapeInstance>,
    terms: Vec<TermInstance>,
    term_groups: Vec<wgpu::BindGroup>,
    texts: Vec<Vec<TextItem>>,
    clips: Vec<[f32; 4]>,
}

pub struct Renderer {
    pub terms: TermCache,
    format: wgpu::TextureFormat,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    background: wgpu::RenderPipeline,
    shapes: wgpu::RenderPipeline,
    shape_buf: wgpu::Buffer,
    composite: wgpu::RenderPipeline,
    term_layout: wgpu::BindGroupLayout,
    term_buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    text: TextLayer,
    scratch: Scratch,
}

impl Renderer {
    pub fn new(gpu: &Gpu, format: wgpu::TextureFormat, fonts: Fonts) -> Renderer {
        let device = &gpu.device;
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let term_layout = composite::texture_layout(device);
        let premul = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let strip = wgpu::PrimitiveTopology::TriangleStrip;
        let instanced = |stride: usize, attrs: &'static [wgpu::VertexAttribute]| {
            Some(wgpu::VertexBufferLayout {
                array_stride: stride as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: attrs,
            })
        };
        let background = pipeline(
            device,
            format,
            "background",
            background::SHADER,
            &[Some(&globals_layout)],
            &[],
            wgpu::PrimitiveTopology::TriangleList,
            None,
        );
        let shapes = pipeline(
            device,
            format,
            "shapes",
            include_str!("shapes.wgsl"),
            &[Some(&globals_layout)],
            &[instanced(
                std::mem::size_of::<ShapeInstance>(),
                &ShapeInstance::ATTRS,
            )],
            strip,
            premul,
        );
        let composite = pipeline(
            device,
            format,
            "composite",
            composite::SHADER,
            &[Some(&globals_layout), Some(&term_layout)],
            &[instanced(
                std::mem::size_of::<TermInstance>(),
                &TermInstance::ATTRS,
            )],
            strip,
            premul,
        );
        Renderer {
            terms: TermCache::new(gpu, &fonts),
            format,
            globals,
            globals_group,
            background,
            shapes,
            shape_buf: vertex_buffer(device, 1 << 14),
            composite,
            term_layout,
            term_buf: vertex_buffer(device, 1 << 10),
            sampler: composite::sampler(device),
            text: TextLayer::new(gpu, format, &fonts),
            scratch: Scratch::default(),
        }
    }

    /// size_px = physical; scale = logical->physical; time = seconds (drives the trail's and
    /// rainbow stars' colours only)
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        gpu: &Gpu,
        target: &wgpu::TextureView,
        size_px: (u32, u32),
        scale: f32,
        scene: &Scene,
        theme: &Theme,
        time: f32,
    ) {
        let (w, h) = (size_px.0 as f32, size_px.1 as f32);
        let cam = scene.camera;
        let vp = scene.viewport;
        // Taken out of `self` so the lists can be filled while `self.text` shapes text.
        let mut scratch = std::mem::take(&mut self.scratch);
        let Scratch {
            steps,
            shapes,
            terms,
            term_groups,
            texts,
            clips,
        } = &mut scratch;
        steps.clear();
        shapes.clear();
        terms.clear();
        term_groups.clear();
        texts.clear();
        self.terms.set_limit(size_px);
        let mut trail_pts = ([[0.0; 4]; TRAIL_MAX], 0, [0.0; 4]);
        let mut falling = ([[0.0; 4]; 3 * STAR_MAX], 0);
        let (mut bars, mut bass) = ([0.0; BARS], 0.0);

        for (list, world) in [(&scene.world, true), (&scene.screen, false)] {
            // lengths scale with zoom in the world, like the geometry they belong to
            let k = if world { cam.zoom * scale } else { scale };
            let to_px = |r: Rect| {
                let r = if world { cam.rect_to_screen(r, vp) } else { r };
                Rect::new(r.x * scale, r.y * scale, r.w * scale, r.h * scale)
            };
            clips.clear();
            clips.push([0.0, 0.0, w, h]);
            for cmd in list {
                let clip = *clips.last().expect("base clip");
                match cmd {
                    DrawCmd::Background { trail, sky } => {
                        trail_pts = pack_trail(trail, scale);
                        falling = pack_falling(&sky.falling);
                        (bars, bass) = (sky.bars, sky.bass);
                        steps.push(Step {
                            draw: Draw::Background,
                            clip,
                        });
                    }
                    DrawCmd::Shape(s) => {
                        shapes.push(ShapeInstance::from_shape(s, to_px(s.rect), k));
                        push_shape(steps, clip, shapes.len());
                    }
                    DrawCmd::Text(run) => {
                        let p = to_px(Rect::new(run.pos.x, run.pos.y, 0.0, 0.0));
                        let max_w = run.max_w.map(|m| m * k);
                        let Some(item) = self.text.item(run, (p.x, p.y), run.size * k, max_w, clip)
                        else {
                            continue;
                        };
                        match steps.last() {
                            Some(Step {
                                draw: Draw::Text(i),
                                clip: c,
                            }) if *c == clip => texts[*i].push(item),
                            _ => {
                                texts.push(vec![item]);
                                steps.push(Step {
                                    draw: Draw::Text(texts.len() - 1),
                                    clip,
                                });
                            }
                        }
                    }
                    DrawCmd::Terminal { key, rect, alpha } => {
                        let r = to_px(*rect);
                        let (layout, sampler) = (&self.term_layout, &self.sampler);
                        let make =
                            |view: &wgpu::TextureView| term_group(gpu, layout, sampler, view);
                        match self.terms.drawn(key, make) {
                            Some((group, tex)) => {
                                term_groups.push(group.clone());
                                let r = term_rect(r, tex);
                                terms.push(TermInstance {
                                    rect: [r.x, r.y, r.w, r.h],
                                    alpha: [*alpha, 0.0, 0.0, 0.0],
                                });
                                steps.push(Step {
                                    draw: Draw::Term(terms.len() as u32 - 1),
                                    clip,
                                });
                            }
                            None => {
                                shapes.push(ShapeInstance::fill(r, theme.term_bg.alpha(*alpha)));
                                push_shape(steps, clip, shapes.len());
                            }
                        }
                    }
                    DrawCmd::ClipPush(r) => {
                        let r = to_px(*r);
                        clips.push([
                            r.x.max(clip[0]),
                            r.y.max(clip[1]),
                            r.right().min(clip[2]),
                            r.bottom().min(clip[3]),
                        ]);
                    }
                    DrawCmd::ClipPop => {
                        if clips.len() > 1 {
                            clips.pop();
                        }
                    }
                }
            }
        }

        let globals = Globals {
            target_px: [w, h],
            viewport: [vp.x, vp.y],
            cam_center: [cam.center.x, cam.center.y],
            zoom: cam.zoom,
            scale,
            time,
            trail_n: trail_pts.1 as f32,
            falling_n: falling.1 as u32,
            bass,
            void_c: theme.void.0,
            grid: theme.grid.0,
            trail_box: trail_pts.2,
            trail: trail_pts.0,
            falling: falling.0,
            bars: bytemuck::cast(bars),
        };
        gpu.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        upload(
            gpu,
            &mut self.shape_buf,
            bytemuck::cast_slice(shapes.as_slice()),
        );
        upload(
            gpu,
            &mut self.term_buf,
            bytemuck::cast_slice(terms.as_slice()),
        );
        self.text.prepare(gpu, size_px, texts);

        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("scene"),
            });
        {
            let [r, g, b, _] = theme.void.0.map(|c| srgb_to_linear(c) as f64);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for step in steps.iter() {
                let c = step.clip;
                let (x0, y0) = (c[0].max(0.0).floor() as u32, c[1].max(0.0).floor() as u32);
                let (x1, y1) = (c[2].min(w).ceil() as u32, c[3].min(h).ceil() as u32);
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                match &step.draw {
                    Draw::Background => {
                        pass.set_pipeline(&self.background);
                        pass.set_bind_group(0, &self.globals_group, &[]);
                        pass.draw(0..3, 0..1);
                    }
                    Draw::Shapes(range) => {
                        pass.set_pipeline(&self.shapes);
                        pass.set_bind_group(0, &self.globals_group, &[]);
                        pass.set_vertex_buffer(0, self.shape_buf.slice(..));
                        pass.draw(0..4, range.clone());
                    }
                    Draw::Text(i) => self.text.render(*i, &mut pass),
                    Draw::Term(i) => {
                        pass.set_pipeline(&self.composite);
                        pass.set_bind_group(0, &self.globals_group, &[]);
                        pass.set_bind_group(1, &term_groups[*i as usize], &[]);
                        pass.set_vertex_buffer(0, self.term_buf.slice(..));
                        pass.draw(0..4, *i..*i + 1);
                    }
                }
            }
        }
        gpu.queue.submit(Some(enc.finish()));
        self.scratch = scratch;
        self.text.end_frame();
        self.terms.end_frame();
    }

    /// Renders offscreen and reads the pixels back. The renderer must have been made with
    /// `OFFSCREEN_FORMAT`.
    pub fn render_to_image(
        &mut self,
        gpu: &Gpu,
        size_px: (u32, u32),
        scale: f32,
        scene: &Scene,
        theme: &Theme,
        time: f32,
    ) -> image::RgbaImage {
        assert_eq!(
            self.format, OFFSCREEN_FORMAT,
            "render_to_image needs a Renderer built for OFFSCREEN_FORMAT"
        );
        let (w, h) = size_px;
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.render(gpu, &view, size_px, scale, scene, theme, time);

        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("readback"),
            });
        enc.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit(Some(enc.finish()));
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map readback buffer"));
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("GPU poll");
        let data = slice.get_mapped_range().expect("read mapped readback");
        let mut img = image::RgbaImage::new(w, h);
        for (y, line) in data.chunks(row as usize).enumerate() {
            let px = &line[..(w * 4) as usize];
            img.as_mut()[y * px.len()..(y + 1) * px.len()].copy_from_slice(px);
        }
        img
    }
}

fn term_group(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("terminal texture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Appends instance `n − 1` to the last shape batch if it has the same clip.
fn push_shape(steps: &mut Vec<Step>, clip: [f32; 4], n: usize) {
    let n = n as u32;
    if let Some(Step {
        draw: Draw::Shapes(r),
        clip: c,
    }) = steps.last_mut()
        && *c == clip
    {
        r.end = n;
        return;
    }
    steps.push(Step {
        draw: Draw::Shapes(n - 1..n),
        clip,
    });
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn vertex_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instances"),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Writes `bytes`, growing the buffer to the next power of two when it is too small.
fn upload(gpu: &Gpu, buf: &mut wgpu::Buffer, bytes: &[u8]) {
    if bytes.len() as u64 > buf.size() {
        *buf = vertex_buffer(&gpu.device, (bytes.len() as u64).next_power_of_two());
    }
    if !bytes.is_empty() {
        gpu.queue.write_buffer(buf, 0, bytes);
    }
}

#[allow(clippy::too_many_arguments)]
fn pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &str,
    src: &str,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    buffers: &[Option<wgpu::VertexBufferLayout>],
    topology: wgpu::PrimitiveTopology,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    pipeline_fs(
        device, format, label, src, "fs", layouts, buffers, topology, blend,
    )
}

#[allow(clippy::too_many_arguments)]
fn pipeline_fs(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &str,
    src: &str,
    fs: &str,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    buffers: &[Option<wgpu::VertexBufferLayout>],
    topology: wgpu::PrimitiveTopology,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Where a cached terminal texture of `tex` px is drawn for the tile rect `r` (physical px).
/// When the texture was rasterized for this size (within rounding), draw it 1:1 on whole
/// pixels: a fractional origin or a 1 px size mismatch makes linear sampling blur every glyph.
/// A texture of another size (mid-zoom, before it re-rasterizes) is stretched to `r`.
pub fn term_rect(r: Rect, tex: (u32, u32)) -> Rect {
    let (tw, th) = (tex.0 as f32, tex.1 as f32);
    if (r.w - tw).abs() <= 1.5 && (r.h - th).abs() <= 1.5 {
        Rect::new(r.x.round(), r.y.round(), tw, th)
    } else {
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn term_rect_draws_matching_texture_one_to_one() {
        // Fractional origin, size off by rounding: snapped to whole pixels at texture size.
        let r = term_rect(Rect::new(440.4, 152.6, 1236.7, 760.2), (1237, 760));
        assert_eq!((r.x, r.y, r.w, r.h), (440.0, 153.0, 1237.0, 760.0));
    }

    #[test]
    fn term_rect_stretches_a_stale_texture() {
        let r = Rect::new(10.5, 20.5, 600.0, 400.0);
        let s = term_rect(r, (300, 200));
        assert_eq!((s.x, s.y, s.w, s.h), (r.x, r.y, r.w, r.h));
    }

    #[test]
    fn pack_trail_keeps_the_newest_marks_strokes_and_bounds_them() {
        use tc_types::Vec2;
        let trail: Vec<TrailPoint> = (0..70)
            .map(|n| TrailPoint {
                pos: Vec2::new(n as f32 * 10.0, 50.0),
                life: 0.5,
                width: 20.0,
                start: n == 0 || n == 40,
            })
            .collect();
        let (p, n, b) = pack_trail(&trail, 2.0);
        assert_eq!(n, TRAIL_MAX);
        assert_eq!(
            p[0],
            [120.0, 100.0, 0.5, 40.0],
            "the 6 oldest dropped; physical px"
        );
        assert_eq!(p[34][3], -40.0, "point 40 starts a stroke");
        assert_eq!(b, [120.0 - 22.0, 100.0 - 22.0, 1380.0 + 22.0, 100.0 + 22.0]);
        let (_, n, b) = pack_trail(&[], 1.0);
        assert_eq!((n, b), (0, [0.0; 4]));
    }

    #[test]
    fn pack_falling_keeps_the_newest_stars() {
        use tc_types::{Rgba, Vec2};
        let stars: Vec<FallingStar> = (0..STAR_MAX + 2)
            .map(|n| FallingStar {
                head: Vec2::new(n as f32, 1.0),
                dir: Vec2::new(-0.8, 0.6),
                tail: 50.0,
                alpha: 0.5,
                color: (n % 2 == 0).then_some(Rgba([0.1, 0.2, 0.3, 1.0])),
            })
            .collect();
        let (p, n) = pack_falling(&stars);
        assert_eq!(n, STAR_MAX);
        assert_eq!(p[0], [2.0, 1.0, -0.8, 0.6], "the 2 oldest dropped");
        assert_eq!(p[1], [50.0, 0.5, 0.0, 0.0]);
        assert_eq!(p[2], [0.1, 0.2, 0.3, 1.0]);
        assert_eq!(p[4][2], 1.0, "no colour is a rainbow");
        assert_eq!(pack_falling(&[]).1, 0);
    }
}
