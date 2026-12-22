//! `--snapshot`: run the app headless for a while and render one frame to a PNG.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tc_render::{Fonts, Gpu, OFFSCREEN_FORMAT, Renderer};
use tc_types::Vec2;

use super::{AppCore, CoreOpts, PointerInput};

pub fn run_snapshot(
    o: CoreOpts,
    out: &Path,
    size: (u32, u32),
    wait: Duration,
) -> anyhow::Result<()> {
    let gpu = Gpu::offscreen().ok_or_else(|| anyhow::anyhow!("No GPU adapter for --snapshot"))?;
    let fonts = Fonts::bundled(&o.config.terminal_font);
    let theme = o.config.theme.clone();
    let mut core = AppCore::new(
        CoreOpts {
            spawn_tiles: true,
            ..o
        },
        Arc::new(|| {}),
    );
    if let Some(p) = &mut core.persist {
        p.writable = false;
    }
    core.set_viewport(Vec2::new(size.0 as f32, size.1 as f32));
    let start = Instant::now();
    while start.elapsed() < wait {
        core.pump();
        core.tick(0.016);
        std::thread::sleep(Duration::from_millis(16));
    }
    core.fit_all_now();
    settle_for_snapshot(&mut core);
    let mut r = Renderer::new(&gpu, OFFSCREEN_FORMAT, fonts);
    core.prepare_render(&mut r, &gpu, 1.0);
    let scene = core.scene();
    let time = core.now() as f32;
    let img = r.render_to_image(&gpu, size, 1.0, &scene, &theme, time);
    core.shutdown();
    img.save(out)?;
    Ok(())
}

/// Parks the pointer in the bottom-right corner, clear of the toasts and on the edge that holds
/// the docks open, then ticks until nothing animates (crossfades, springs, the trail) or 200 ticks. Returns the ticks used.
pub(super) fn settle_for_snapshot(core: &mut AppCore) -> usize {
    core.on_pointer(PointerInput::Move {
        pos: core.viewport - Vec2::new(1.0, 1.0),
        mods: Default::default(),
    });
    let mut n = 0;
    while n < 200 {
        n += 1;
        if !core.tick(0.05) {
            break;
        }
    }
    n
}

impl AppCore {
    /// Fit everything with no flight and every spring settled.
    pub(super) fn fit_all_now(&mut self) {
        for _ in 0..200 {
            if !self.tick(0.05) {
                break;
            }
        }
        if let Some(b) = self.m.bounds_all() {
            self.camera = self.fit_cam_max(b, 48.0, 1.0);
            self.fly = None;
        }
        self.tick(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;
    use tc_render::snapshot::save_png;
    use tc_types::{AgentStatus, Camera, DrawCmd, Rect, Rgba, Theme, TmuxEvent};

    const W: u32 = 1600;
    const H: u32 = 1000;

    fn render(c: &mut AppCore, gpu: &Gpu, name: &str) -> image::RgbaImage {
        let mut r = Renderer::new(gpu, OFFSCREEN_FORMAT, Fonts::bundled("monospace"));
        c.prepare_render(&mut r, gpu, 1.0);
        let scene = c.scene();
        let img = r.render_to_image(gpu, (W, H), 1.0, &scene, &c.cfg.theme, 1.0);
        eprintln!("snapshot: {}", save_png(&img, name).display());
        img
    }

    fn dist(p: [u8; 4], c: [f32; 3]) -> f32 {
        (0..3)
            .map(|i| (p[i] as f32 - c[i] * 255.0).abs())
            .fold(0.0, f32::max)
    }

    fn rgb(c: Rgba) -> [f32; 3] {
        [c.0[0], c.0[1], c.0[2]]
    }

    /// `top` at `a` over `under`, in sRGB or linear space (whichever the renderer blends in).
    fn over(top: Rgba, under: Rgba, linear: bool) -> [f32; 3] {
        let a = top.0[3];
        let lin = |v: f32| v.powf(2.2);
        let enc = |v: f32| v.powf(1.0 / 2.2);
        std::array::from_fn(|i| {
            if linear {
                enc(lin(top.0[i]) * a + lin(under.0[i]) * (1.0 - a))
            } else {
                top.0[i] * a + under.0[i] * (1.0 - a)
            }
        })
    }

    /// Smallest distance to `c` over the screen rect `r`.
    fn best(img: &image::RgbaImage, r: Rect, c: [f32; 3]) -> f32 {
        let mut d = f32::MAX;
        for y in r.y.max(0.0) as u32..(r.bottom() as u32).min(img.height()) {
            for x in r.x.max(0.0) as u32..(r.right() as u32).min(img.width()) {
                d = d.min(dist(img.get_pixel(x, y).0, c));
            }
        }
        d
    }

    fn bright_count(img: &image::RgbaImage, r: Rect, min: u8) -> usize {
        let mut n = 0;
        for y in r.y.max(0.0) as u32..(r.bottom() as u32).min(img.height()) {
            for x in r.x.max(0.0) as u32..(r.right() as u32).min(img.width()) {
                let p = img.get_pixel(x, y).0;
                n += (p[0].max(p[1]).max(p[2]) >= min) as usize;
            }
        }
        n
    }

    const ALL: [AgentStatus; 6] = [
        AgentStatus::None,
        AgentStatus::Done,
        AgentStatus::Working,
        AgentStatus::Running,
        AgentStatus::Exited,
        AgentStatus::Asking,
    ];

    fn statuses(c: &mut AppCore) {
        c.inject(plain(0, 6));
        c.inject(host(
            0,
            ALL.iter()
                .enumerate()
                .map(|(i, s)| session(0, i, &format!("s{i}"), *s))
                .collect(),
        ));
    }

    fn snapshot_core() -> AppCore {
        let mut c = core();
        c.set_viewport(Vec2::new(W as f32, H as f32));
        c.inject(plain(0, 2));
        c
    }

    #[test]
    fn snapshot_waits_until_settled() {
        let mut c = snapshot_core();
        c.fit_all_now();
        let n = settle_for_snapshot(&mut c);
        assert!(n < 200, "ticks {n}");
        assert!(!c.tick(0.05));
    }

    #[test]
    fn docks_shown_in_snapshot() {
        let mut c = snapshot_core();
        c.fit_all_now();
        c.dock.close(); // a long wait hid them
        settle_for_snapshot(&mut c);
        assert_eq!(c.overlays.dock_open, 1.0);
        assert!(c.with_ui(tc_ui::dock::dock_rect).is_some());
    }

    #[test]
    fn widget_snapshots_render() {
        let Some(gpu) = tc_render::test_gpu_or_skip() else {
            return;
        };
        let t = Theme::default();

        // 1. One tile per status, plus the toasts their transitions raise.
        let mut c = core();
        c.set_viewport(Vec2::new(W as f32, H as f32));
        statuses(&mut c);
        settle(&mut c);
        let img = render(&mut c, &gpu, "core_statuses");
        for (i, st) in ALL.iter().enumerate() {
            let k = key(0, i);
            let world_r = c.m.tiles_now[&k];
            let r = c.camera.rect_to_screen(world_r, c.viewport);
            // The title bar's left padding, before the lamp.
            let strip = Rect::new(r.x + 2.0, r.y + 10.0, 3.0, 8.0);
            // chrome's rule: the bar is solid exactly when the card shows (alpha > 0.5).
            let solid =
                tc_layout::tile_card_alpha(world_r, c.camera.zoom, c.cell_aspect, c.default_cols())
                    > 0.5;
            let want = if solid { t.solid_bar(*st).0 } else { t.surface };
            let d = best(&img, strip, over(want, t.surface, false)).min(best(
                &img,
                strip,
                over(want, t.surface, true),
            ));
            assert!(d <= 32.0, "{st:?} title bar off by {d}");
        }
        let n = c
            .toasts_for_test()
            .iter()
            .position(|t| t.kind == AgentStatus::Asking)
            .expect("asking toast");
        let y = 16.0 + n as f32 * 56.0;
        let icon = Rect::new(W as f32 - 16.0 - 360.0 + 16.0, y + 14.0, 16.0, 16.0);
        assert!(best(&img, icon, rgb(t.asking)) <= 30.0, "amber toast icon");

        // 2. Zoomed out to cards, docks open (the camera moves).
        c.m.focus = Some(key(0, 2));
        c.camera = Camera {
            center: c.m.tiles_now[&key(0, 4)].center(),
            zoom: 0.25,
        };
        c.overlays.toasts.clear();
        for _ in 0..100 {
            c.tick(0.05);
        }
        assert_eq!(c.overlays.dock_open, 1.0);
        let img = render(&mut c, &gpu, "core_cards_dock");
        let tr = c.m.tiles_now[&key(0, 4)];
        let ch = tr.h - tc_layout::TITLE_H;
        // The status row is the card's headline (Task 1.16), drawn in the status colour.
        let head = Rect::new(
            tr.x + 0.06 * ch,
            tr.y + tc_layout::TITLE_H + 0.06 * ch,
            0.5 * tr.w,
            0.11 * ch,
        );
        let head = c.camera.rect_to_screen(head, c.viewport);
        assert!(bright_count(&img, head, 150) > 20, "card status ink");
        // 3. Empty state.
        let mut e = core();
        e.inject(TmuxEvent::Host(tc_types::HostView {
            id: 0,
            name: "localhost".into(),
            state: tc_types::HostState::Idle,
            sessions: vec![],
            usage: Vec::new(),
        }));
        settle(&mut e);
        let img = render(&mut e, &gpu, "core_empty");
        let band = Rect::new(W as f32 * 0.3, H as f32 / 2.0 - 12.0, W as f32 * 0.4, 24.0);
        assert!(
            best(&img, band, rgb(t.muted)) <= 40.0,
            "muted empty-state text"
        );
        assert!(bright_count(&img, band, 100) > 50);

        // Rename field vs the title's name: report the text start offset at two zooms.
        for z in [1.0, 0.5] {
            let k = key(0, 0);
            c.camera = Camera {
                center: c.m.tiles_now[&k].center(),
                zoom: z,
            };
            c.start_rename(&k);
            let s = c.scene();
            // The title's name: the topmost "s0" (the card below it shows the name too).
            let name_x = s
                .world
                .iter()
                .filter_map(|d| match d {
                    DrawCmd::Text(t) if t.text == "s0" => Some(t.pos),
                    _ => None,
                })
                .min_by(|a, b| a.y.total_cmp(&b.y))
                .map(|p| p.x);
            let field_x = s.screen.iter().find_map(|d| match d {
                DrawCmd::Text(t) if t.text == "s0" && t.size == 12.0 => Some(t.pos.x),
                _ => None,
            });
            let name_sx = c
                .camera
                .to_screen(Vec2::new(name_x.unwrap(), 0.0), c.viewport)
                .x;
            let off = field_x.unwrap() - name_sx;
            eprintln!("rename text offset at zoom {z}: {off:+.1} px");
            assert!(off.abs() <= 8.0);
            c.overlays.rename = None;
        }
    }
}
