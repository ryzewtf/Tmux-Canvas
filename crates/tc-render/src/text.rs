//! UI text through glyphon: Inter from `Fonts`, a buffer cache, `…` truncation, and one
//! `TextRenderer` per text batch so text keeps its place in the draw order.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use glyphon::{
    Attrs, Buffer, Cache, Color, Family, FontSystem, Metrics, Resolution, Shaping, SwashCache,
    TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight,
};
use tc_types::TextRun;

use crate::{Fonts, Gpu};

/// Buffers unused for this many frames are dropped.
const KEEP_FRAMES: u64 = 120;

/// Hash of (text, size key, weight, mono, width key), all in physical px.
type Key = u64;
/// What a key stands for; a hit whose id differs (a hash collision) is a miss.
type Id = (String, u32, u16, bool, Option<u32>);

/// Size in ≈2.5 % steps, so a zoom animation reuses shaped text instead of
/// reshaping every frame. Text is shaped at `from_key(size_key(px))`.
fn size_key(px: f32) -> u32 {
    (px.max(1.0).ln() * 40.0).round() as u32
}

/// A max width in ≈0.25 % steps, rounded down so the decoded width never exceeds the real
/// one. Much finer than `size_key`: a coarse step cut text that fits ("perm" -> "per…").
fn width_key(px: f32) -> u32 {
    (px.max(1.0).ln() * 400.0).floor() as u32
}

fn from_width_key(k: u32) -> f32 {
    (k as f32 / 400.0).exp()
}

fn from_key(k: u32) -> f32 {
    (k as f32 / 40.0).exp()
}

/// Longest char count k in 0..n (n = chars in the text, which is known NOT to fit)
/// with `fits(k)`; `fits` must be monotone. 0 if none fit.
fn fit_prefix(n: usize, mut fits: impl FnMut(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n.saturating_sub(1));
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

struct Entry {
    id: Id,
    buffer: Buffer,
    w: f32,
    h: f32,
    used: u64,
}

/// One placed text run, ready for `prepare`.
pub(crate) struct TextItem {
    key: Key,
    left: f32,
    top: f32,
    color: Color,
    bounds: TextBounds,
}

pub(crate) struct TextLayer {
    font_system: FontSystem,
    swash: SwashCache,
    viewport: Viewport,
    atlas: TextAtlas,
    renderers: Vec<TextRenderer>,
    buffers: HashMap<Key, Entry>,
    mono: String,
    frame: u64,
    /// Signature of the last prepared frame; an equal frame reuses glyphon's vertex buffers.
    last_sig: Option<u64>,
    /// The atlas is trimmed only after a frame that prepared (trim drops glyphs not used since).
    trim_pending: bool,
}

impl TextLayer {
    pub(crate) fn new(gpu: &Gpu, format: wgpu::TextureFormat, fonts: &Fonts) -> TextLayer {
        let mut font_system = FontSystem::new();
        let db = font_system.db_mut();
        db.load_font_data(fonts.ui_regular.to_vec());
        db.load_font_data(fonts.ui_medium.to_vec());
        db.load_font_data(fonts.ui_semibold.to_vec());
        let cache = Cache::new(&gpu.device);
        TextLayer {
            font_system,
            swash: SwashCache::new(),
            viewport: Viewport::new(&gpu.device, &cache),
            atlas: TextAtlas::new(&gpu.device, &gpu.queue, &cache, format),
            renderers: Vec::new(),
            buffers: HashMap::new(),
            mono: resolve_family(&fonts.terminal_family),
            frame: 0,
            last_sig: None,
            trim_pending: false,
        }
    }

    /// Shapes (or reuses) `run` at `size` physical px and places it at `pos`.
    /// None if it is under 3 px or entirely outside `clip` (x0, y0, x1, y1).
    pub(crate) fn item(
        &mut self,
        run: &TextRun,
        pos: (f32, f32),
        size: f32,
        max_w: Option<f32>,
        clip: [f32; 4],
    ) -> Option<TextItem> {
        if size < 3.0 || run.text.is_empty() {
            return None;
        }
        let (sk, wk) = (size_key(size), max_w.map(width_key));
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&run.text, sk, run.weight, run.mono, wk).hash(&mut h);
        let key: Key = h.finish();
        let hit = self.buffers.get(&key).is_some_and(|e| {
            let (t, s, w, m, mw) = &e.id;
            *t == run.text && (*s, *w, *m, *mw) == (sk, run.weight, run.mono, wk)
        });
        if !hit {
            let id = (run.text.clone(), sk, run.weight, run.mono, wk);
            // The room in the shaped size's px: the fit is judged at the requested size, so
            // rounding the size up never ellipsizes text that fits (it may draw ≤1.25 % wider).
            let shaped = from_key(sk);
            let room = wk.map(|k| from_width_key(k) * shaped / size);
            let e = self.shape(run, shaped, room, id);
            self.buffers.insert(key, e);
        }
        let frame = self.frame;
        let entry = self.buffers.get_mut(&key).expect("just inserted");
        entry.used = frame;
        let (x1, y1) = (pos.0 + entry.w, pos.1 + entry.h);
        if x1 <= clip[0] || pos.0 >= clip[2] || y1 <= clip[1] || pos.1 >= clip[3] {
            return None;
        }
        let [r, g, b, a] = run
            .color
            .0
            .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
        Some(TextItem {
            key,
            left: pos.0,
            top: pos.1,
            color: Color::rgba(r, g, b, a),
            bounds: TextBounds {
                left: clip[0].floor() as i32,
                top: clip[1].floor() as i32,
                right: clip[2].ceil() as i32,
                bottom: clip[3].ceil() as i32,
            },
        })
    }

    fn shape(&mut self, run: &TextRun, size: f32, max_w: Option<f32>, id: Id) -> Entry {
        let family = match (run.mono, self.mono.as_str()) {
            (false, _) => Family::Name("Inter"),
            (true, m) if m.eq_ignore_ascii_case("monospace") => Family::Monospace,
            (true, m) => Family::Name(m),
        };
        let attrs = Attrs::new().family(family).weight(ui_weight(run.weight));
        let fs = &mut self.font_system;
        let mut buffer = Buffer::new(fs, Metrics::new(size, (size * 1.2).ceil()));
        buffer.set_size(None, None);
        let mut set = |b: &mut Buffer, text: &str| {
            b.set_text(text, &attrs, Shaping::Advanced, None);
            b.shape_until_scroll(fs, false);
            b.layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
        };
        let mut w = set(&mut buffer, &run.text);
        if let Some(max) = max_w.filter(|&m| w > m) {
            // the longest char prefix that fits with the ellipsis
            let ends: Vec<usize> = run.text.char_indices().map(|(i, _)| i).collect();
            let with_dots = |k: usize| format!("{}…", run.text[..ends[k]].trim_end());
            let k = fit_prefix(ends.len(), |k| set(&mut buffer, &with_dots(k)) <= max);
            w = set(&mut buffer, &with_dots(k));
        }
        let h = buffer.layout_runs().count() as f32 * buffer.metrics().line_height;
        Entry {
            id,
            buffer,
            w,
            h,
            used: 0,
        }
    }

    /// Prepares one renderer per batch. Call before the render pass begins. Returns false
    /// when every item matches the last prepared frame, which is then reused as is.
    pub(crate) fn prepare(
        &mut self,
        gpu: &Gpu,
        size_px: (u32, u32),
        batches: &[Vec<TextItem>],
    ) -> bool {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (size_px, batches.len()).hash(&mut h);
        for items in batches {
            items.len().hash(&mut h);
            for it in items {
                let b = it.bounds;
                (it.key, it.left.to_bits(), it.top.to_bits(), it.color.0).hash(&mut h);
                (b.left, b.top, b.right, b.bottom).hash(&mut h);
            }
        }
        let sig = h.finish();
        if self.last_sig == Some(sig) {
            return false;
        }
        // all batches, never a subset: they share the atlas, which may evict a skipped batch's glyphs
        self.last_sig = Some(sig);
        self.trim_pending = true;
        self.viewport.update(
            &gpu.queue,
            Resolution {
                width: size_px.0,
                height: size_px.1,
            },
        );
        while self.renderers.len() < batches.len() {
            let r = TextRenderer::new(
                &mut self.atlas,
                &gpu.device,
                wgpu::MultisampleState::default(),
                None,
            );
            self.renderers.push(r);
        }
        for (renderer, items) in self.renderers.iter_mut().zip(batches) {
            let areas = items.iter().map(|it| TextArea {
                buffer: &self.buffers[&it.key].buffer,
                left: it.left,
                top: it.top,
                scale: 1.0,
                bounds: it.bounds,
                default_color: it.color,
                custom_glyphs: &[],
            });
            if let Err(e) = renderer.prepare(
                &gpu.device,
                &gpu.queue,
                &mut self.font_system,
                &mut self.atlas,
                &self.viewport,
                areas,
                &mut self.swash,
            ) {
                log::warn!("text prepare failed: {e}");
            }
        }
        true
    }

    pub(crate) fn render(&self, batch: usize, pass: &mut wgpu::RenderPass<'_>) {
        if let Err(e) = self.renderers[batch].render(&self.atlas, &self.viewport, pass) {
            log::warn!("text render failed: {e}");
        }
    }

    /// After submit: trim the glyph atlas and drop stale buffers.
    pub(crate) fn end_frame(&mut self) {
        if std::mem::take(&mut self.trim_pending) {
            self.atlas.trim();
        }
        let frame = self.frame;
        self.buffers
            .retain(|_, e| frame.saturating_sub(e.used) <= KEEP_FRAMES);
        self.frame += 1;
    }
}

/// Resolves a family name or alias ("monospace") the way fontconfig does, once at startup:
/// cosmic-text's own generic monospace is "Noto Sans Mono" and falls back to an arbitrary
/// (even italic) face when that isn't installed. Returns the input if `fc-match` fails.
/// Warns once per run when the font isn't the one asked for.
pub(crate) fn resolve_family(name: &str) -> String {
    static WARNED: std::sync::Once = std::sync::Once::new();
    let got = std::process::Command::new("fc-match")
        .args(["-f", "%{family[0]}", name])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(note) = fallback_note(name, got.as_deref()) {
        WARNED.call_once(|| log::warn!("{note}"));
    }
    got.unwrap_or_else(|| name.to_string())
}

/// The warning for `wanted` resolving to `got` (None: `fc-match` missing or failed); None
/// when it is the same family, or a generic alias that fontconfig resolved.
fn fallback_note(wanted: &str, got: Option<&str>) -> Option<String> {
    const GENERIC: [&str; 5] = ["monospace", "mono", "sans-serif", "sans", "serif"];
    let generic = GENERIC
        .iter()
        .any(|g| g.eq_ignore_ascii_case(wanted.trim()));
    match got {
        Some(g) if generic || g.eq_ignore_ascii_case(wanted.trim()) => None,
        _ => Some(format!("font: wanted {wanted:?}, using {got:?}")),
    }
}

/// The bundled Inter faces: 400, 500 and 600.
fn ui_weight(w: u16) -> Weight {
    match w {
        550.. => Weight::SEMIBOLD,
        450.. => Weight::MEDIUM,
        _ => Weight::NORMAL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_ui_weight_finds_its_own_inter_face() {
        use glyphon::fontdb::{Database, Family, Query};
        let f = crate::Fonts::bundled("monospace");
        let mut db = Database::new();
        for data in [f.ui_regular, f.ui_medium, f.ui_semibold] {
            db.load_font_data(data.to_vec());
        }
        for (w, want) in [(400, 400), (500, 500), (600, 600), (700, 600)] {
            let q = Query {
                families: &[Family::Name("Inter")],
                weight: glyphon::fontdb::Weight(ui_weight(w).0),
                ..Query::default()
            };
            let id = db.query(&q).expect("an Inter face");
            assert_eq!(db.face(id).unwrap().weight.0, want, "weight {w}");
        }
    }

    #[test]
    fn fit_prefix_edges() {
        assert_eq!(fit_prefix(1, |_| true), 0); // 1 char: only "…" possible
        assert_eq!(fit_prefix(2, |k| k <= 1), 1); // the reported panic case ("a…" fits)
        assert_eq!(fit_prefix(5, |k| k <= 4), 4); // n-1 fits
        assert_eq!(fit_prefix(5, |_| false), 0);
        assert_eq!(fit_prefix(10, |k| k <= 3), 3);
    }

    #[test]
    fn nearby_sizes_share_a_cache_key() {
        assert_eq!(size_key(14.0), size_key(14.2));
        assert_ne!(size_key(14.0), size_key(16.0));
    }

    fn layer() -> Option<(Gpu, TextLayer)> {
        let gpu = crate::test_gpu_or_skip()?;
        let fonts = Fonts::bundled("monospace");
        let t = TextLayer::new(&gpu, crate::OFFSCREEN_FORMAT, &fonts);
        Some((gpu, t))
    }

    fn run(text: &str, alpha: f32) -> TextRun {
        TextRun {
            pos: tc_types::Vec2::new(0.0, 0.0),
            text: text.into(),
            size: 14.0,
            weight: 400,
            color: tc_types::Rgba([1.0, 1.0, 1.0, alpha]),
            max_w: None,
            mono: false,
        }
    }

    fn batch(t: &mut TextLayer, alpha: f32, dx: f32) -> Vec<TextItem> {
        let clip = [0.0, 0.0, 400.0, 400.0];
        ["alpha", "beta"]
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                t.item(
                    &run(s, alpha),
                    (10.0 + dx, 20.0 * i as f32),
                    14.0,
                    None,
                    clip,
                )
            })
            .collect()
    }

    /// The shaped (maybe ellipsized) text of `s` at `px` with room `max_w`, and its width.
    fn shaped(
        t: &mut TextLayer,
        s: &str,
        px: f32,
        weight: u16,
        max_w: Option<f32>,
    ) -> (String, f32) {
        let mut r = run(s, 1.0);
        (r.size, r.weight) = (px, weight);
        let clip = [0.0, 0.0, 4000.0, 400.0];
        let it = t.item(&r, (0.0, 0.0), px, max_w, clip).unwrap();
        let e = &t.buffers[&it.key];
        let text = e
            .buffer
            .layout_runs()
            .flat_map(|l| l.glyphs.iter().map(|g| &l.text[g.start..g.end]))
            .collect();
        (text, e.w)
    }

    #[test]
    fn text_that_fits_its_room_is_never_ellipsized() {
        let Some((_gpu, mut t)) = layer() else { return };
        for (s, px, weight) in [
            ("perm", 13.0, 600),
            ("needs a password or 2FA", 13.0, 400),
            ("New session on localhost", 13.0, 400),
            ("Connect", 13.0, 500),
            ("fakebox", 14.0, 600),
        ] {
            // Its own width at the requested size, plus a hair.
            let (_, w) = shaped(&mut t, s, px, weight, None);
            let room = w * px / from_key(size_key(px)) + 0.5;
            let (got, _) = shaped(&mut t, s, px, weight, Some(room));
            assert_eq!(got, s, "{s} at {px}px in {room}");
        }
        // Too little room still ellipsizes.
        let (got, _) = shaped(&mut t, "needs a password or 2FA", 13.0, 400, Some(80.0));
        assert!(got.ends_with('…'), "{got}");
    }

    #[test]
    fn prepare_skips_an_unchanged_frame() {
        let Some((gpu, mut t)) = layer() else { return };
        let b = batch(&mut t, 1.0, 0.0);
        assert!(t.prepare(&gpu, (400, 400), std::slice::from_ref(&b)));
        t.end_frame();
        let b = batch(&mut t, 1.0, 0.0);
        assert!(!t.prepare(&gpu, (400, 400), std::slice::from_ref(&b)));
    }

    #[test]
    fn prepare_reruns_when_any_item_changes() {
        let Some((gpu, mut t)) = layer() else { return };
        let b = batch(&mut t, 1.0, 0.0);
        assert!(t.prepare(&gpu, (400, 400), std::slice::from_ref(&b)));
        let b = batch(&mut t, 0.5, 0.0);
        assert!(
            t.prepare(&gpu, (400, 400), std::slice::from_ref(&b)),
            "colour"
        );
        let b = batch(&mut t, 0.5, 1.0);
        assert!(
            t.prepare(&gpu, (400, 400), std::slice::from_ref(&b)),
            "position"
        );
    }

    #[test]
    fn prepare_reruns_when_batches_change() {
        let Some((gpu, mut t)) = layer() else { return };
        let b = batch(&mut t, 1.0, 0.0);
        assert!(t.prepare(&gpu, (400, 400), &[b]));
        let b = batch(&mut t, 1.0, 0.0);
        assert!(t.prepare(&gpu, (400, 400), &[b, vec![]]), "batch count");
        let b = batch(&mut t, 1.0, 0.0);
        assert!(!t.prepare(&gpu, (400, 400), &[b, vec![]]), "unchanged");
        let b = batch(&mut t, 1.0, 0.0);
        assert!(t.prepare(&gpu, (500, 400), &[b, vec![]]), "size");
    }

    #[test]
    fn fallback_warning_message() {
        assert_eq!(fallback_note("Iosevka", Some("iosevka")), None);
        let n = fallback_note("Iosevka", Some("DejaVu Sans Mono")).expect("differs");
        assert!(
            n.contains("Iosevka") && n.contains("DejaVu Sans Mono"),
            "{n}"
        );
        assert!(fallback_note("Iosevka", None).is_some(), "fc-match missing");
        assert_eq!(fallback_note("monospace", Some("DejaVu Sans Mono")), None);
        assert!(fallback_note("monospace", None).is_some());
    }
}
