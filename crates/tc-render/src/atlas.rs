//! Glyph atlas for terminal cells: RGBA8 2048², shelf-packed, keyed by cosmic-text's `CacheKey`
//! (font id, glyph id, size, subpixel bin, weight, flags). Masks are stored as white + alpha,
//! color glyphs as they are.

use std::collections::HashMap;

use cosmic_text::{CacheKey, FontSystem, SwashCache, SwashContent};

use crate::Gpu;

pub(crate) const SIZE: u32 = 2048;

/// A glyph's place in the atlas plus its bitmap offset from the pen position.
#[derive(Clone, Copy)]
pub(crate) struct Glyph {
    /// Atlas px x, y, w, h.
    pub uv: [f32; 4],
    pub left: i32,
    pub top: i32,
    pub color: bool,
}

/// The atlas has no room left; clear it and rebuild.
pub(crate) struct Full;

struct Shelf {
    y: u32,
    h: u32,
    x: u32,
}

pub(crate) struct Atlas {
    texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    shelves: Vec<Shelf>,
    /// None = the glyph has no pixels (a space).
    glyphs: HashMap<CacheKey, Option<Glyph>>,
    swash: SwashCache,
}

impl Atlas {
    pub(crate) fn new(gpu: &Gpu) -> Atlas {
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cell atlas"),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // alpha is coverage, so not sRGB; color glyphs are linearized in cells.wgsl
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Atlas {
            texture,
            view,
            shelves: Vec::new(),
            glyphs: HashMap::new(),
            swash: SwashCache::new(),
        }
    }

    // shortcut: atlas clear-on-full; add LRU eviction if thrash shows
    pub(crate) fn clear(&mut self) {
        self.shelves.clear();
        self.glyphs.clear();
    }

    /// Rasterizes and uploads the glyph on first use.
    pub(crate) fn get(
        &mut self,
        gpu: &Gpu,
        fonts: &mut FontSystem,
        key: CacheKey,
    ) -> Result<Option<Glyph>, Full> {
        if let Some(g) = self.glyphs.get(&key) {
            return Ok(*g);
        }
        let img = self
            .swash
            .get_image_uncached(fonts, key)
            .filter(|i| i.placement.width > 0 && i.placement.height > 0);
        let Some(img) = img else {
            self.glyphs.insert(key, None);
            return Ok(None);
        };
        let (w, h) = (img.placement.width, img.placement.height);
        let (x, y) = alloc(&mut self.shelves, w, h).ok_or(Full)?;
        let color = img.content == SwashContent::Color;
        let rgba: Vec<u8> = match img.content {
            SwashContent::Mask => img.data.iter().flat_map(|&a| [255, 255, 255, a]).collect(),
            // cosmic-text never asks swash for subpixel masks; RGBA either way
            SwashContent::Color | SwashContent::SubpixelMask => img.data,
        };
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        let g = Glyph {
            uv: [x as f32, y as f32, w as f32, h as f32],
            left: img.placement.left,
            top: img.placement.top,
            color,
        };
        self.glyphs.insert(key, Some(g));
        Ok(Some(g))
    }
}

/// Shelf packing with a 1 px gap; a shelf takes glyphs up to a quarter shorter than itself.
fn alloc(shelves: &mut Vec<Shelf>, w: u32, h: u32) -> Option<(u32, u32)> {
    let (pw, ph) = (w + 1, h + 1);
    if let Some(s) = shelves
        .iter_mut()
        .find(|s| s.h >= ph && s.h <= ph + ph / 4 + 1 && s.x + pw <= SIZE)
    {
        s.x += pw;
        return Some((s.x - pw, s.y));
    }
    let y = shelves.last().map_or(0, |s| s.y + s.h);
    if y + ph > SIZE || pw > SIZE {
        return None;
    }
    shelves.push(Shelf { y, h: ph, x: pw });
    Some((0, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelves_pack_and_fill() {
        let mut a = Vec::new();
        assert_eq!(alloc(&mut a, 10, 20), Some((0, 0)));
        assert_eq!(alloc(&mut a, 10, 20), Some((11, 0)));
        assert_eq!(alloc(&mut a, 10, 40), Some((0, 21)));
        assert_eq!(alloc(&mut a, SIZE, 5), None);
        let mut n = 0;
        while alloc(&mut a, 1000, 1000).is_some() {
            n += 1;
        }
        assert_eq!(n, 2);
    }
}
