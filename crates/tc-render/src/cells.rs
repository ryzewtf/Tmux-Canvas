//! Terminal cells into a cached per-tile texture (`cells.wgsl`). A tile is re-rasterized only
//! when its term is damaged, the cursor changed, or its size changed while `settled`, so the
//! 30 fps tick only composites. `update_capped` also limits how often a tile is redrawn.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Point;
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermDamage};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, LayoutGlyph, Metrics, Shaping, Style, Weight,
};
use tc_types::{Rgba, SessionKey, Theme};

use crate::atlas::{Atlas, Full};
use crate::{Fonts, Gpu};

const MAX_PX: u32 = 4096;
/// Textures not drawn for this many frames are freed (~2 s at 60 fps).
const KEEP_FRAMES: u64 = 120;
/// Line height / font size. [call]
const LINE: f32 = 1.2;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Shaped-cell cache entries before it is dropped and rebuilt.
const MAX_SHAPED: usize = 8192;
/// Shortest gap between two redraws of a tile that is not focused (`update_capped`).
const CAP: Duration = Duration::from_millis(100);

/// Mirrors `Inst` in cells.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Inst {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    kind: [f32; 4],
}

impl Inst {
    const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4
    ];

    fn solid(x: f32, y: f32, w: f32, h: f32, c: Rgba) -> Inst {
        Inst {
            rect: [x, y, w, h],
            uv: [0.0; 4],
            color: c.0,
            kind: [0.0; 4],
        }
    }
}

struct Entry {
    view: wgpu::TextureView,
    /// Composite bind group for `view`, made on first draw and kept with the texture.
    group: Option<wgpu::BindGroup>,
    /// Frame this was last drawn (or made).
    used: u64,
    px: (u32, u32),
    /// Frame and time of the last redraw, and whether a change waits for the next allowed one.
    drawn: u64,
    last_draw: Instant,
    deferred: bool,
    /// What the texture shows: focus, cursor shape, the grid cursor and the cell under it, theme,
    /// selection (changing it doesn't damage the term).
    focused: bool,
    shape: CursorShape,
    at: Point,
    cell: Cell,
    theme: Theme,
    sel: Option<SelectionRange>,
}

/// Whether a tile with pending changes (`dirty`) may redraw now: the focused tile always, any
/// other at most every `CAP` since its last redraw.
fn should_redraw(dirty: bool, focused: bool, last: Option<Instant>, now: Instant) -> bool {
    dirty && (focused || last.is_none_or(|t| now.saturating_duration_since(t) >= CAP))
}

/// The drawn cursor: the term's shape (`Hidden` when it hides it); an unfocused block is hollow.
// shortcut: no cursor blink; add a 0.5 s phase if missed
fn cursor_shape(shape: CursorShape, focused: bool) -> CursorShape {
    match shape {
        CursorShape::Block if !focused => CursorShape::HollowBlock,
        s => s,
    }
}

/// Solid quads for a non-block cursor over the cell `(x, y, w, h)`; `Block` (a colour swap done
/// by `build`) and `Hidden` give none.
fn cursor_insts(shape: CursorShape, (x, y, w, h): (f32, f32, f32, f32), c: Rgba) -> Vec<Inst> {
    match shape {
        CursorShape::Beam => vec![Inst::solid(x, y, (w * 0.12).round().max(1.0), h, c)],
        CursorShape::Underline => {
            let t = (h * 0.1).round().max(1.0);
            vec![Inst::solid(x, y + h - t, w, t, c)]
        }
        CursorShape::HollowBlock => vec![
            Inst::solid(x, y, w, 1.0, c),
            Inst::solid(x, y + h - 1.0, w, 1.0, c),
            Inst::solid(x, y + 1.0, 1.0, h - 2.0, c),
            Inst::solid(x + w - 1.0, y + 1.0, 1.0, h - 2.0, c),
        ],
        CursorShape::Block | CursorShape::Hidden => vec![],
    }
}

/// Scales `px` down (keeping its aspect) to fit within `limit`; at least 1×1.
fn fit_limit(px: (u32, u32), limit: (u32, u32)) -> (u32, u32) {
    let (w, h) = (px.0.max(1) as f64, px.1.max(1) as f64);
    let k = (limit.0 as f64 / w).min(limit.1 as f64 / h).min(1.0);
    (
        ((w * k).round() as u32).clamp(1, limit.0),
        ((h * k).round() as u32).clamp(1, limit.1),
    )
}

/// (text, bold, italic, font size bits) -> glyphs relative to the pen, and the baseline.
type ShapeKey = (char, Vec<char>, bool, bool, u32);

pub struct TermCache {
    entries: HashMap<SessionKey, Entry>,
    fonts: FontSystem,
    family: String,
    shaped: HashMap<ShapeKey, (Vec<LayoutGlyph>, f32)>,
    atlas: Atlas,
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    globals: wgpu::Buffer,
    insts: wgpu::Buffer,
    aspect: f32,
    /// Largest texture: twice the window's physical size, ≤ MAX_PX (see `set_limit`).
    limit: (u32, u32),
    frame: u64,
}

impl TermCache {
    pub fn new(gpu: &Gpu, fonts: &Fonts) -> TermCache {
        let device = &gpu.device;
        let mut font_system = FontSystem::new();
        let family = crate::text::resolve_family(&fonts.terminal_family);
        let (m, _) = shape(&mut font_system, &family, "M", false, false, 100.0);
        let aspect = m.first().map_or(0.5, |g| g.w / (100.0 * LINE));
        let atlas = Atlas::new(gpu);
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cells globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cells"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cells"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&atlas.view),
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cells"),
            source: wgpu::ShaderSource::Wgsl(include_str!("cells.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cells"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cells"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Inst>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &Inst::ATTRS,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        TermCache {
            entries: HashMap::new(),
            fonts: font_system,
            family,
            shaped: HashMap::new(),
            atlas,
            pipeline,
            group,
            globals,
            insts: inst_buffer(device, 1 << 16),
            aspect,
            limit: (MAX_PX, MAX_PX),
            frame: 0,
        }
    }

    /// Re-rasterize if: no texture yet, term damaged, cursor (focus, shape, place) changed, or
    /// size changed while `settled`. `focused`: the tile has keyboard focus (solid block cursor;
    /// otherwise hollow). Returns true if it re-rendered. Resets the term's damage.
    #[allow(clippy::too_many_arguments)]
    pub fn update<T: EventListener>(
        &mut self,
        gpu: &Gpu,
        key: &SessionKey,
        term: &mut Term<T>,
        px: (u32, u32),
        settled: bool,
        focused: bool,
        theme: &Theme,
    ) -> bool {
        self.redraw(gpu, key, term, px, settled, focused, theme, None)
    }

    /// `update`, but redraws a tile at most once per frame and, unless `focused`, at most every
    /// 100 ms; a change that has to wait keeps the term's damage and is drawn on a later call
    /// (see `next_redraw`).
    #[allow(clippy::too_many_arguments)]
    pub fn update_capped<T: EventListener>(
        &mut self,
        gpu: &Gpu,
        key: &SessionKey,
        term: &mut Term<T>,
        px: (u32, u32),
        settled: bool,
        focused: bool,
        theme: &Theme,
        now: Instant,
    ) -> bool {
        self.redraw(gpu, key, term, px, settled, focused, theme, Some(now))
    }

    /// When the earliest change held back by `update_capped` may be drawn: the caller schedules
    /// a frame then, or the tile stays stale.
    pub fn next_redraw(&self) -> Option<Instant> {
        self.entries
            .values()
            .filter(|e| e.deferred)
            .map(|e| e.last_draw + CAP)
            .min()
    }

    /// `update`; with `now`, capped as in `update_capped`.
    #[allow(clippy::too_many_arguments)]
    fn redraw<T: EventListener>(
        &mut self,
        gpu: &Gpu,
        key: &SessionKey,
        term: &mut Term<T>,
        px: (u32, u32),
        settled: bool,
        focused: bool,
        theme: &Theme,
        now: Option<Instant>,
    ) -> bool {
        let px = fit_limit(px, self.limit);
        let shape = cursor_shape(term.renderable_content().cursor.shape, focused);
        // `damage()` always marks the cursor cell itself; that alone is not a change
        let at = term.grid().cursor.point;
        let damaged = match term.damage() {
            TermDamage::Full => true,
            TermDamage::Partial(mut lines) => lines.any(|l| {
                (l.line, l.left, l.right) != (at.line.0 as usize, at.column.0, at.column.0)
            }),
        };
        let cell = term.grid()[at].clone();
        // same as `renderable_content().selection`
        let sel = term.selection.as_ref().and_then(|s| s.to_range(term));
        // shortcut: full-tile redraw on any damage; switch to line damage if profiling shows cost
        let frame = self.frame;
        let size = match self.entries.get_mut(key) {
            None => px,
            Some(e) => {
                let resized = settled && e.px != px;
                let dirty = resized
                    || damaged
                    || e.focused != focused
                    || e.shape != shape
                    || e.at != at
                    || e.cell != cell
                    || e.theme != *theme
                    || e.sel != sel;
                if !dirty {
                    e.deferred = false;
                    term.reset_damage();
                    return false;
                }
                let held = now.is_some_and(|now| {
                    e.drawn == frame || !should_redraw(true, focused, Some(e.last_draw), now)
                });
                if held {
                    // the damage stays on the term for the next allowed redraw
                    e.deferred = true;
                    return false;
                }
                if resized { px } else { e.px }
            }
        };
        term.reset_damage();
        let (view, group) = match self.entries.remove(key) {
            Some(e) if e.px == size => (e.view, e.group),
            _ => (target(gpu, size), None),
        };
        let insts = match self.build(gpu, term, size, shape, theme, false) {
            Ok(v) => v,
            Err(Full) => {
                self.atlas.clear();
                self.build(gpu, term, size, shape, theme, true)
                    .unwrap_or_default()
            }
        };
        self.draw(gpu, &view, size, &insts, theme);
        self.entries.insert(
            key.clone(),
            Entry {
                view,
                group,
                used: frame,
                px: size,
                drawn: frame,
                last_draw: now.unwrap_or_else(Instant::now),
                deferred: false,
                focused,
                shape,
                at,
                cell,
                theme: theme.clone(),
                sel,
            },
        );
        true
    }

    /// The cached texture and its size in px.
    pub fn texture(&self, key: &SessionKey) -> Option<(&wgpu::TextureView, (u32, u32))> {
        self.entries.get(key).map(|e| (&e.view, e.px))
    }

    pub fn remove(&mut self, key: &SessionKey) {
        self.entries.remove(key);
    }

    /// Caps texture size at twice the window (`px` = the surface's physical size, set by the
    /// renderer each frame): a tile zoomed past the window stays sharp, while a tile zoomed
    /// far past it can't allocate a huge texture. Never above `MAX_PX`.
    pub fn set_limit(&mut self, px: (u32, u32)) {
        let cap = |v: u32| v.saturating_mul(2).clamp(1, MAX_PX);
        self.limit = (cap(px.0), cap(px.1));
    }

    /// For a draw: marks the texture used this frame and returns its bind group (made once
    /// by `make`) and size in px.
    pub(crate) fn drawn(
        &mut self,
        key: &SessionKey,
        make: impl FnOnce(&wgpu::TextureView) -> wgpu::BindGroup,
    ) -> Option<(&wgpu::BindGroup, (u32, u32))> {
        let frame = self.frame;
        let e = self.entries.get_mut(key)?;
        e.used = frame;
        let px = e.px;
        Some((e.group.get_or_insert_with(|| make(&e.view)), px))
    }

    /// Once per rendered frame: frees textures not drawn for `KEEP_FRAMES` frames.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        self.entries
            .retain(|_, e| frame.saturating_sub(e.used) < KEEP_FRAMES);
        self.frame += 1;
    }

    /// Advance width / line height of the terminal font.
    pub fn cell_aspect(&self) -> f32 {
        self.aspect
    }

    /// Instances in draw order: backgrounds, glyphs, underline and strike lines, then the cursor.
    /// A `Block` cursor is the cell's background in `term_fg` with its glyph in `term_bg`; other
    /// shapes are `cursor_insts` in `term_fg`. `Err(Full)` when the
    /// atlas ran out of room, unless `skip_full`, which drops the glyphs that don't fit.
    fn build<T: EventListener>(
        &mut self,
        gpu: &Gpu,
        term: &Term<T>,
        size: (u32, u32),
        cursor_shape: CursorShape,
        theme: &Theme,
        skip_full: bool,
    ) -> Result<Vec<Inst>, Full> {
        let (cols, rows) = (term.columns().max(1), term.screen_lines().max(1));
        let (cw, ch) = (size.0 as f32 / cols as f32, size.1 as f32 / rows as f32);
        let fs = ((ch / LINE) * 2.0).round().max(2.0) / 2.0;
        // center the font's own line box in the cell
        let pad = ((ch - fs * LINE) / 2.0).round();
        let x_of = |c: usize| (c as f32 * cw).round();
        let y_of = |r: usize| (r as f32 * ch).round();
        let content = term.renderable_content();
        let off = content.display_offset as i32;
        let cur_at = content.cursor.point;
        let cur = (cursor_shape == CursorShape::Block).then_some(cur_at);
        let (mut bgs, mut glyphs, mut lines) = (Vec::new(), Vec::new(), Vec::new());
        for ic in content.display_iter {
            let cell = ic.cell;
            let f = cell.flags;
            if f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let (col, row) = (ic.point.column.0, (ic.point.line.0 + off) as usize);
            let span = if f.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            let (x0, x1, y0, y1) = (x_of(col), x_of(col + span), y_of(row), y_of(row + 1));
            let (mut fg, mut bg) = (color(cell.fg, theme), color(cell.bg, theme));
            // a non-Block shape: the cursor override below wins over the selection anyway
            let selected = content
                .selection
                .is_some_and(|s| s.contains_cell(&ic, ic.point, CursorShape::Hidden));
            if f.contains(Flags::INVERSE) != selected {
                (fg, bg) = (bg, fg);
            }
            if f.contains(Flags::DIM) {
                fg = fg.alpha(0.66);
            }
            if cur == Some(ic.point) {
                (fg, bg) = (theme.term_bg, theme.term_fg);
            }
            if bg != theme.term_bg {
                bgs.push(Inst::solid(x0, y0, x1 - x0, y1 - y0, bg));
            }
            let zw = cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default();
            if !f.contains(Flags::HIDDEN) && (cell.c != ' ' || !zw.is_empty()) {
                let (bold, italic) = (f.contains(Flags::BOLD), f.contains(Flags::ITALIC));
                if self.shaped.len() >= MAX_SHAPED {
                    self.shaped.clear();
                }
                let (fonts, family) = (&mut self.fonts, &self.family);
                let (shaped, baseline) = self
                    .shaped
                    .entry((cell.c, zw, bold, italic, fs.to_bits()))
                    .or_insert_with_key(|k| {
                        let text: String =
                            std::iter::once(k.0).chain(k.1.iter().copied()).collect();
                        shape(fonts, family, &text, bold, italic, fs)
                    });
                for lg in shaped.iter() {
                    let p = lg.physical((x0, y0 + pad + *baseline), 1.0);
                    let g = match self.atlas.get(gpu, &mut self.fonts, p.cache_key) {
                        Ok(Some(g)) => g,
                        Ok(None) => continue,
                        Err(Full) if skip_full => continue,
                        Err(e) => return Err(e),
                    };
                    let c = if g.color {
                        Rgba([1.0, 1.0, 1.0, fg.0[3]])
                    } else {
                        fg
                    };
                    glyphs.push(Inst {
                        rect: [
                            (p.x + g.left) as f32,
                            (p.y - g.top) as f32,
                            g.uv[2],
                            g.uv[3],
                        ],
                        uv: g.uv,
                        color: c.0,
                        kind: [if g.color { 2.0 } else { 1.0 }, 0.0, 0.0, 0.0],
                    });
                }
            }
            if f.intersects(Flags::ALL_UNDERLINES) {
                let y = (y0 + pad + fs * 0.95).round().min(y1 - 1.0);
                lines.push(Inst::solid(x0, y, x1 - x0, 1.0, fg));
            }
            if f.contains(Flags::STRIKEOUT) {
                lines.push(Inst::solid(x0, ((y0 + y1) / 2.0).floor(), x1 - x0, 1.0, fg));
            }
        }
        bgs.append(&mut glyphs);
        // the cursor point is in grid lines; on screen it is shifted by the scroll offset
        let row = cur_at.line.0 + off;
        if (0..rows as i32).contains(&row) {
            let (col, row) = (cur_at.column.0, row as usize);
            let span = if term.grid()[cur_at].flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            let (x0, y0) = (x_of(col), y_of(row));
            let cell = (x0, y0, x_of(col + span) - x0, y_of(row + 1) - y0);
            lines.extend(cursor_insts(cursor_shape, cell, theme.term_fg));
        }
        bgs.append(&mut lines);
        Ok(bgs)
    }

    fn draw(
        &mut self,
        gpu: &Gpu,
        view: &wgpu::TextureView,
        size: (u32, u32),
        insts: &[Inst],
        theme: &Theme,
    ) {
        let globals = [size.0 as f32, size.1 as f32, 0.0, 0.0];
        gpu.queue
            .write_buffer(&self.globals, 0, bytemuck::cast_slice(&globals));
        let bytes: &[u8] = bytemuck::cast_slice(insts);
        if bytes.len() as u64 > self.insts.size() {
            self.insts = inst_buffer(&gpu.device, (bytes.len() as u64).next_power_of_two());
        }
        if !bytes.is_empty() {
            gpu.queue.write_buffer(&self.insts, 0, bytes);
        }
        let [r, g, b, _] = theme.term_bg.0.map(|c| srgb_to_linear(c) as f64);
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("cells"),
            });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cells"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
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
            if !insts.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.group, &[]);
                pass.set_vertex_buffer(0, self.insts.slice(..));
                pass.draw(0..4, 0..insts.len() as u32);
            }
        }
        gpu.queue.submit(Some(enc.finish()));
    }
}

/// Shapes one cell's text with font fallback; returns its glyphs and the baseline below the top
/// of a `size × LINE` line box.
fn shape(
    fonts: &mut FontSystem,
    family: &str,
    text: &str,
    bold: bool,
    italic: bool,
    size: f32,
) -> (Vec<LayoutGlyph>, f32) {
    let family = if family.eq_ignore_ascii_case("monospace") {
        Family::Monospace
    } else {
        Family::Name(family)
    };
    let attrs = Attrs::new()
        .family(family)
        .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
        .style(if italic { Style::Italic } else { Style::Normal });
    let mut b = Buffer::new(fonts, Metrics::new(size, size * LINE));
    b.set_size(None, None);
    b.set_text(text, &attrs, Shaping::Advanced, None);
    b.shape_until_scroll(fonts, false);
    b.layout_runs()
        .next()
        .map(|r| (r.glyphs.to_vec(), r.line_y))
        .unwrap_or_default()
}

fn color(c: Color, t: &Theme) -> Rgba {
    match c {
        Color::Spec(rgb) => Rgba([rgb.r, rgb.g, rgb.b, 255].map(|v| v as f32 / 255.0)),
        Color::Indexed(i) => indexed(i, t),
        Color::Named(n) => {
            let i = n as usize;
            match n {
                NamedColor::Foreground
                | NamedColor::BrightForeground
                | NamedColor::DimForeground
                | NamedColor::Cursor => t.term_fg,
                NamedColor::Background => t.term_bg,
                _ if i < 16 => t.ansi[i],
                // DimBlack..=DimWhite
                _ => t.ansi[i - NamedColor::DimBlack as usize],
            }
        }
    }
}

/// 0–15 theme, 16–231 the xterm 6×6×6 cube, 232–255 grays.
fn indexed(i: u8, t: &Theme) -> Rgba {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let v = |b: u8| b as f32 / 255.0;
    match i {
        0..=15 => t.ansi[i as usize],
        16..=231 => {
            let i = i - 16;
            Rgba([
                v(LEVELS[(i / 36) as usize]),
                v(LEVELS[(i / 6 % 6) as usize]),
                v(LEVELS[(i % 6) as usize]),
                1.0,
            ])
        }
        _ => {
            let g = v(8 + 10 * (i - 232));
            Rgba([g, g, g, 1.0])
        }
    }
}

fn target(gpu: &Gpu, (w, h): (u32, u32)) -> wgpu::TextureView {
    gpu.device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("terminal"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn inst_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("cell instances"),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_term::text::{feed, test_term};

    /// The cursor's quads for a 20x40 px cell, as `build` places them.
    fn cursor_of(bytes: &[u8], focused: bool) -> Vec<Inst> {
        let mut term = test_term(20, 5);
        feed(&mut term, bytes);
        let shape = cursor_shape(term.renderable_content().cursor.shape, focused);
        cursor_insts(shape, (0.0, 0.0, 20.0, 40.0), Rgba([1.0; 4]))
    }

    #[test]
    fn beam_cursor_is_a_thin_bar() {
        let insts = cursor_of(b"\x1b[6 q", true);
        assert_eq!(insts.len(), 1);
        let [_, _, w, h] = insts[0].rect;
        assert!((1.0..=(20.0f32 * 0.12).ceil()).contains(&w), "width {w}");
        assert_eq!(h, 40.0);
    }

    #[test]
    fn underline_cursor_sits_at_the_bottom() {
        let insts = cursor_of(b"\x1b[4 q", true);
        assert_eq!(insts.len(), 1);
        let [_, y, w, h] = insts[0].rect;
        assert_eq!((y + h, w, h), (40.0, 20.0, 4.0));
    }

    #[test]
    fn unfocused_block_cursor_is_hollow() {
        // focused: a colour swap in `build`, no quads
        assert!(cursor_of(b"", true).is_empty());
        let insts = cursor_of(b"", false);
        assert_eq!(insts.len(), 4);
        assert!(insts.iter().all(|i| i.rect[2] == 1.0 || i.rect[3] == 1.0));
    }

    #[test]
    fn hidden_cursor_draws_nothing() {
        assert!(cursor_of(b"\x1b[?25l", false).is_empty());
        assert!(cursor_of(b"\x1b[?25l\x1b[6 q", true).is_empty());
    }

    #[test]
    fn unfocused_tile_redraws_at_most_every_100ms() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        assert!(!should_redraw(true, false, Some(t0), t0 + ms(50)));
        assert!(should_redraw(true, false, Some(t0), t0 + ms(100)));
        assert!(should_redraw(true, false, None, t0));
        assert!(should_redraw(true, true, Some(t0), t0));
        assert!(!should_redraw(false, true, Some(t0), t0 + ms(500)));
    }
}
