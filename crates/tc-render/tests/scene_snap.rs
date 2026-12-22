//! T6 GPU snapshot tests: render a Scene offscreen, save a PNG, probe pixels.

use tc_render::snapshot::save_png;
use tc_render::{Fonts, Gpu, OFFSCREEN_FORMAT, Renderer};
use tc_types::{
    BARS, Camera, DrawCmd, FallingStar, Light, Rect, Rgba, Scene, SessionKey, Shape, ShapeKind,
    Side, Sky, TextRun, Theme, TrailPoint, Vec2,
};

const W: u32 = 400;
const H: u32 = 300;

fn px(img: &image::RgbaImage, x: u32, y: u32) -> [u8; 4] {
    img.get_pixel(x, y).0
}

fn near(a: [u8; 4], b: Rgba, tol: u8) -> bool {
    (0..3).all(|i| a[i].abs_diff((b.0[i] * 255.0).round() as u8) <= tol)
}

fn bright(a: [u8; 4]) -> u8 {
    a[0].max(a[1]).max(a[2])
}

fn scene(camera: Camera, world: Vec<DrawCmd>, screen: Vec<DrawCmd>) -> Scene {
    Scene {
        camera,
        viewport: Vec2::new(W as f32, H as f32),
        world,
        screen,
    }
}

fn render(gpu: &Gpu, s: &Scene, name: &str) -> image::RgbaImage {
    let mut r = Renderer::new(gpu, OFFSCREEN_FORMAT, Fonts::bundled("monospace"));
    let img = r.render_to_image(gpu, (W, H), 1.0, s, &Theme::default(), 1.0);
    let path = save_png(&img, name);
    eprintln!("snapshot: {}", path.display());
    img
}

fn shape(rect: Rect, kind: ShapeKind) -> Shape {
    let t = Theme::default();
    Shape {
        rect,
        radius: 0.0,
        fill: t.surface,
        border: t.line,
        border_w: 0.0,
        light: None,
        kind,
    }
}

macro_rules! gpu {
    () => {{
        let Some(g) = tc_render::test_gpu_or_skip() else {
            return;
        };
        g
    }};
}

fn render_at(gpu: &Gpu, s: &Scene, name: &str, time: f32) -> image::RgbaImage {
    let mut r = Renderer::new(gpu, OFFSCREEN_FORMAT, Fonts::bundled("monospace"));
    let img = r.render_to_image(gpu, (W, H), 1.0, s, &Theme::default(), time);
    save_png(&img, name);
    img
}

fn background(camera: Camera, trail: Vec<TrailPoint>, sky: Sky) -> Scene {
    scene(camera, vec![DrawCmd::Background { trail, sky }], vec![])
}

/// Every bar at `level`.
fn sound(level: f32, bass: f32) -> Sky {
    Sky {
        bars: [level; BARS],
        bass,
        falling: vec![],
    }
}

/// The app's stroke width while the cursor moves slowly (tc-app backdrop TRAIL_WIDTH).
const WIDTH: f32 = 160.0;

/// A straight stroke at y from x0 to x1, a point every 10 px, lives from `life0` (oldest, at
/// x0) to `life1` (newest, at x1).
fn stroke_aged(x0: f32, x1: f32, y: f32, life0: f32, life1: f32) -> Vec<TrailPoint> {
    let mut v = vec![];
    let mut x = x0;
    while x <= x1 {
        let f = (x - x0) / (x1 - x0).max(1.0);
        v.push(TrailPoint {
            pos: Vec2::new(x, y),
            life: life0 + (life1 - life0) * f,
            width: WIDTH,
            start: x == x0,
        });
        x += 10.0;
    }
    v
}

fn stroke(x0: f32, x1: f32, y: f32, life: f32) -> Vec<TrailPoint> {
    stroke_aged(x0, x1, y, life, life)
}

/// Saturated pixels in [x0, x1) × [y0, y1).
fn colourful(img: &image::RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            n += (sat(px(img, x, y)) > 60) as usize;
        }
    }
    n
}

/// Saturation of a pixel: max - min channel.
fn sat(a: [u8; 4]) -> u8 {
    bright(a) - a[0].min(a[1]).min(a[2])
}

/// Background grid pitch in logical px (background.wgsl PITCH); cells are PITCH - 1 wide.
const PITCH: u32 = 6;

/// The pixel at the middle of cell (c, r) at scale 1.
fn cell_px(img: &image::RgbaImage, c: u32, r: u32) -> [u8; 4] {
    px(img, c * PITCH + 2, r * PITCH + 2)
}

/// Every pixel of cell (c, r) has the colour of its middle.
fn cell_is_solid(img: &image::RgbaImage, c: u32, r: u32) -> bool {
    let m = cell_px(img, c, r);
    (0..PITCH - 1).all(|dy| (0..PITCH - 1).all(|dx| px(img, c * PITCH + dx, r * PITCH + dy) == m))
}

/// Cells whose centre is in x0..x1: (column, row, distance of the cell centre from y = 150,
/// lit by the trail).
fn trail_cells(img: &image::RgbaImage, x0: u32, x1: u32) -> Vec<(u32, u32, f32, bool)> {
    let mut v = vec![];
    for r in 0..H / PITCH {
        for c in x0 / PITCH..x1 / PITCH {
            let d = ((r * PITCH) as f32 + PITCH as f32 / 2.0 - 150.0).abs();
            v.push((c, r, d, sat(cell_px(img, c, r)) > 20));
        }
    }
    v
}

/// Cells that are anything but plain grid.
fn lit_cells(img: &image::RgbaImage) -> Vec<(u32, u32)> {
    let grid = Theme::default().grid;
    (0..H / PITCH)
        .flat_map(|r| (0..W / PITCH).map(move |c| (c, r)))
        .filter(|&(c, r)| !near(cell_px(img, c, r), grid, 3))
        .collect()
}

/// The 1 px gaps between cells are the void, and every cell is one colour.
fn assert_on_the_grid(img: &image::RgbaImage) {
    let void = Theme::default().void;
    for y in 0..H {
        for x in 0..W {
            if x % PITCH == PITCH - 1 || y % PITCH == PITCH - 1 {
                assert!(near(px(img, x, y), void, 0), "gap pixel {x},{y}");
            }
        }
    }
    for r in 0..H / PITCH {
        for c in 0..W / PITCH {
            assert!(cell_is_solid(img, c, r), "cell {c},{r} is not one colour");
        }
    }
}

fn render_trail(gpu: &Gpu, trail: Vec<TrailPoint>, name: &str) -> image::RgbaImage {
    let s = background(Camera::default(), trail, Sky::default());
    render(gpu, &s, name)
}

#[test]
fn silence_is_a_plain_grid() {
    let gpu = gpu!();
    let info = gpu.adapter.get_info();
    eprintln!("adapter: {} ({:?})", info.name, info.backend);
    let s = background(Camera::default(), vec![], Sky::default());
    let a = render_at(&gpu, &s, "background_silence_a", 1.0);
    let b = render_at(&gpu, &s, "background_silence_b", 4.0);
    assert!(a == b, "silence changed over time");
    assert_eq!(lit_cells(&a), vec![]);
    assert_on_the_grid(&a);
}

#[test]
fn sound_lights_single_cells() {
    let gpu = gpu!();
    let s = background(Camera::default(), vec![], sound(1.0, 0.0));
    let img = render(&gpu, &s, "background_sound");
    let lit = lit_cells(&img).len();
    let cells = ((W / PITCH) * (H / PITCH)) as usize;
    assert!(
        (cells / 100..=cells / 25).contains(&lit),
        "{lit} stars of {cells} cells"
    );
    assert_on_the_grid(&img);
    // Each star follows one bar: the lowest alone lights only its own.
    let mut low = Sky::default();
    low.bars[0] = 1.0;
    let s = background(Camera::default(), vec![], low);
    let one = lit_cells(&render(&gpu, &s, "background_sound_low")).len();
    assert!(one * 10 < lit, "{one} of {lit} stars on the lowest bar");
}

#[test]
fn bass_brightens_the_lit_stars() {
    let gpu = gpu!();
    let total = |bass: f32, name: &str| -> u32 {
        let s = background(Camera::default(), vec![], sound(0.5, bass));
        let img = render(&gpu, &s, name);
        lit_cells(&img)
            .iter()
            .map(|&(c, r)| bright(cell_px(&img, c, r)) as u32)
            .sum()
    };
    let (off, on) = (
        total(0.0, "background_bass_off"),
        total(1.0, "background_bass_on"),
    );
    assert!(
        off > 0 && on as f32 > off as f32 * 1.2,
        "off {off}, on {on}"
    );
}

#[test]
fn grid_is_screen_locked() {
    let gpu = gpu!();
    let moved = Camera {
        center: Vec2::new(7.3, -4.1),
        zoom: 1.7,
    };
    let a = render(
        &gpu,
        &background(Camera::default(), vec![], sound(1.0, 0.0)),
        "background_locked_a",
    );
    let b = render(
        &gpu,
        &background(moved, vec![], sound(1.0, 0.0)),
        "background_locked_b",
    );
    assert!(a == b, "the grid moved with the camera");
}

#[test]
fn the_trail_lights_whole_cells_near_its_path() {
    let gpu = gpu!();
    let img = render_trail(
        &gpu,
        stroke(40.0, 360.0, 150.0, 1.0),
        "background_trail_cells",
    );
    let lit: Vec<(u32, u32)> = trail_cells(&img, 60, 340)
        .into_iter()
        .filter(|&(c, r, d, _)| {
            d < 40.0 && {
                let p = cell_px(&img, c, r);
                sat(p) > 60 && bright(p) > 100
            }
        })
        .map(|(c, r, _, _)| (c, r))
        .collect();
    assert!(
        lit.len() > 20,
        "bright saturated cells near the path: {}",
        lit.len()
    );
    for &(c, r) in &lit {
        assert!(cell_is_solid(&img, c, r), "cell {c},{r} is not one colour");
    }
    assert_eq!(colourful(&img, 60, 0, 340, 60), 0, "nothing 90+ px away");
    // A gradient along the stroke: its two ends differ in colour.
    let avg = |x0: u32| {
        let mut c = [0.0f32; 3];
        let mut n = 0.0;
        for y in 140..160 {
            for x in x0..x0 + 40 {
                let p = px(&img, x, y);
                if sat(p) > 32 {
                    for k in 0..3 {
                        c[k] += p[k] as f32;
                    }
                    n += 1.0;
                }
            }
        }
        c.map(|v| v / f32::max(n, 1.0))
    };
    let (l, r) = (avg(60), avg(300));
    let d: f32 = (0..3).map(|k| (l[k] - r[k]).abs()).sum();
    assert!(d > 60.0, "colour changes along the stroke: {l:?} vs {r:?}");
}

#[test]
fn the_trail_dissolves_towards_its_edge() {
    let gpu = gpu!();
    let img = render_trail(
        &gpu,
        stroke(40.0, 360.0, 150.0, 1.0),
        "background_trail_edge",
    );
    let cells = trail_cells(&img, 60, 340);
    let share = |d0: f32, d1: f32| {
        let band: Vec<_> = cells.iter().filter(|c| c.2 > d0 && c.2 < d1).collect();
        band.iter().filter(|c| c.3).count() as f32 / band.len().max(1) as f32
    };
    let (core, rim) = (share(-1.0, 20.0), share(60.0, 80.0));
    assert!(core > 0.6, "most cells near the path are lit: {core}");
    assert!(rim > 0.0, "the rim still has a few lit cells");
    assert!(rim * 2.0 < core, "core {core}, rim {rim}");
    assert_eq!(cells.iter().filter(|c| c.2 > 90.0 && c.3).count(), 0);
}

#[test]
fn the_tail_narrows_and_fades() {
    let gpu = gpu!();
    let img = render_trail(
        &gpu,
        stroke_aged(40.0, 360.0, 150.0, 0.15, 1.0),
        "background_trail_tail",
    );
    // Lit rows at the old end vs the new end.
    let rows = |x0: u32| {
        (40..260)
            .filter(|&y| (x0..x0 + 40).any(|x| sat(px(&img, x, y)) > 60))
            .count()
    };
    let (tail, head) = (rows(60), rows(300));
    assert!(tail * 2 < head, "tail {tail} rows, head {head} rows");
    assert!(colourful(&img, 60, 100, 100, 200) * 2 < colourful(&img, 300, 100, 340, 200));
}

#[test]
fn a_new_stroke_is_not_joined_to_the_last() {
    let gpu = gpu!();
    let mut t = stroke(20.0, 80.0, 150.0, 1.0);
    t.extend(stroke(320.0, 380.0, 150.0, 1.0));
    let img = render_trail(&gpu, t, "background_trail_two_strokes");
    assert!(colourful(&img, 30, 140, 70, 160) > 20);
    assert!(colourful(&img, 330, 140, 370, 160) > 20);
    let gap = colourful(&img, 175, 120, 225, 180);
    assert!(gap <= 3, "no band across the gap: {gap}");
}

#[test]
fn an_old_trail_fades() {
    let gpu = gpu!();
    let at = |life: f32, name: &str| {
        let img = render_trail(&gpu, stroke(40.0, 360.0, 150.0, life), name);
        trail_cells(&img, 60, 340).iter().filter(|c| c.3).count()
    };
    let (fresh, old) = (
        at(1.0, "background_trail_fresh"),
        at(0.15, "background_trail_old"),
    );
    assert!(fresh > 50, "a fresh trail lights cells: {fresh}");
    assert!(
        (old as f32) < fresh as f32 * 0.4,
        "fresh {fresh}, old {old}"
    );
}

#[test]
fn the_trails_colours_drift_over_time() {
    let gpu = gpu!();
    let t = stroke(40.0, 360.0, 150.0, 1.0);
    let s = background(Camera::default(), t, Sky::default());
    let a = render_at(&gpu, &s, "background_trail_drift_a", 1.0);
    let b = render_at(&gpu, &s, "background_trail_drift_b", 4.0);
    assert!(a != b);
}

/// Hue in degrees of a saturated pixel.
fn hue(p: [u8; 4]) -> f32 {
    let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let d = (mx - mn).max(1.0);
    let h = if mx == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h * 60.0
}

/// One star with its head in cell (16, 33), falling down-left at 35°, and its lit cells.
fn falling(gpu: &Gpu, color: Option<Rgba>, name: &str) -> (image::RgbaImage, Vec<(u32, u32)>) {
    let (sin, cos) = 35f32.to_radians().sin_cos();
    let sky = Sky {
        falling: vec![FallingStar {
            head: Vec2::new(99.0, 201.0),
            dir: Vec2::new(-cos, sin),
            tail: 100.0,
            alpha: 1.0,
            color,
        }],
        ..Sky::default()
    };
    let img = render(gpu, &background(Camera::default(), vec![], sky), name);
    let lit = lit_cells(&img);
    (img, lit)
}

#[test]
fn falling_star_streaks_up_right_from_its_head() {
    let gpu = gpu!();
    let color = Rgba::hex(0xFF8040);
    let (img, lit) = falling(&gpu, Some(color), "background_falling_star");
    assert_on_the_grid(&img);
    assert!(near(cell_px(&img, 16, 33), color, 2), "a solid head");
    // Nothing left of or below the one-cell head, and about 100 px of tail.
    assert!(lit.iter().all(|&(c, r)| c >= 16 && r <= 33), "{lit:?}");
    let right = lit.iter().map(|c| c.0).max().unwrap();
    assert!((27..=31).contains(&right), "tail ends in column {right}");
    let end = cell_px(&img, right, lit.iter().map(|c| c.1).min().unwrap());
    assert!(bright(end) < 90, "the tail fades: {end:?}");
}

#[test]
fn rainbow_star_trails_six_stripes() {
    let gpu = gpu!();
    let (img, lit) = falling(&gpu, None, "background_falling_rainbow");
    assert_on_the_grid(&img);
    assert!(
        near(cell_px(&img, 16, 33), Rgba::hex(0xFFFFFF), 2),
        "a white head"
    );
    let mut hues: Vec<i32> = lit
        .iter()
        .map(|&(c, r)| cell_px(&img, c, r))
        .filter(|&p| sat(p) > 100)
        .map(|p| (hue(p) / 5.0).round() as i32)
        .collect();
    hues.sort();
    hues.dedup_by(|a, b| *a - *b <= 1);
    assert_eq!(hues.len(), 6, "{hues:?}");
}

#[test]
fn a_faded_out_star_is_not_drawn() {
    let gpu = gpu!();
    let star = FallingStar {
        head: Vec2::new(99.0, 201.0),
        dir: Vec2::new(-0.8, 0.6),
        tail: 100.0,
        alpha: 0.0,
        color: None,
    };
    let sky = Sky {
        falling: vec![star],
        ..Sky::default()
    };
    let s = background(Camera::default(), vec![], sky);
    assert_eq!(
        lit_cells(&render(&gpu, &s, "background_faded_star")),
        vec![]
    );
}

#[test]
fn rounded_rect_fill_border_and_corner() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut sh = shape(Rect::new(100., 100., 200., 100.), ShapeKind::RoundRect);
    sh.radius = 8.0;
    sh.border = t.asking;
    sh.border_w = 2.0;
    let img = render(
        &gpu,
        &scene(Camera::default(), vec![], vec![DrawCmd::Shape(sh)]),
        "rounded_rect_fill_border_and_corner",
    );
    assert!(near(px(&img, 200, 150), t.surface, 2));
    assert!(near(px(&img, 101, 150), t.asking, 2));
    assert!(near(px(&img, 100, 100), t.void, 2));
}

#[test]
fn focus_light_is_a_translucent_rainbow_all_around() {
    let gpu = gpu!();
    let t = Theme::default();
    let at = |phase: f32| {
        let mut sh = shape(Rect::new(100., 100., 200., 100.), ShapeKind::RoundRect);
        sh.radius = 8.0;
        sh.border_w = 1.5;
        sh.light = Some(Light {
            phase,
            color: t.text.alpha(0.6),
            width: 2.0,
        });
        let name = format!("focus_light_rainbow_{phase}");
        let img = render(
            &gpu,
            &scene(Camera::default(), vec![], vec![DrawCmd::Shape(sh)]),
            &name,
        );
        // Just inside the top, right, bottom and left edges.
        [(200, 101), (298, 150), (200, 198), (101, 150)].map(|(x, y)| px(&img, x, y))
    };
    let ring = at(0.0);
    for p in ring {
        assert!(sat(p) > 30, "lit and coloured all around: {p:?}");
        assert!(bright(p) < 215, "translucent, not a solid line: {p:?}");
    }
    let hues = ring.map(hue);
    let spread = hues.iter().cloned().fold(f32::MIN, f32::max)
        - hues.iter().cloned().fold(f32::MAX, f32::min);
    assert!(spread > 150.0, "a rainbow around the tile: {hues:?}");
    // It turns with the phase.
    let turned = hue(at(0.25)[0]);
    let d = (turned - hues[0]).abs();
    assert!(
        d.min(360.0 - d) > 40.0,
        "phase moves the colours: {} -> {turned}",
        hues[0]
    );
}

#[test]
fn check_draws_by_progress() {
    let gpu = gpu!();
    let t = Theme::default();
    let r = Rect::new(100., 100., 60., 60.);
    let knee = ((r.x + 0.42 * r.w) as u32, (r.y + 0.74 * r.h) as u32);
    let at = |progress: f32| {
        let mut sh = shape(
            r,
            ShapeKind::Check {
                progress,
                boxed: false,
            },
        );
        sh.border = t.done;
        sh.border_w = 1.0;
        let name = format!("check_draws_by_progress_{progress}");
        let img = render(
            &gpu,
            &scene(Camera::default(), vec![], vec![DrawCmd::Shape(sh)]),
            &name,
        );
        px(&img, knee.0, knee.1)
    };
    assert!(near(at(0.0), t.void, 2));
    assert!(near(at(1.0), t.done, 2));
}

#[test]
fn text_renders_inside_its_box() {
    let gpu = gpu!();
    let t = Theme::default();
    let run = TextRun {
        pos: Vec2::new(20., 20.),
        text: "Hello".into(),
        size: 14.0,
        weight: 400,
        color: t.text,
        max_w: None,
        mono: false,
    };
    let img = render(
        &gpu,
        &scene(Camera::default(), vec![], vec![DrawCmd::Text(run)]),
        "text_renders_inside_its_box",
    );
    let mut inside = 0;
    for y in 20..40 {
        for x in 20..70 {
            inside += (bright(px(&img, x, y)) > 150) as usize;
        }
    }
    assert!(inside >= 10, "only {inside} ink pixels");
    for y in 60..H {
        for x in 0..W {
            assert!(bright(px(&img, x, y)) <= 150, "ink at ({x},{y})");
        }
    }
}

#[test]
fn world_space_follows_camera_zoom() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut sh = shape(Rect::new(0., 0., 50., 50.), ShapeKind::RoundRect);
    sh.fill = t.text;
    let cam = Camera {
        center: Vec2::new(0., 0.),
        zoom: 2.0,
    };
    let img = render(
        &gpu,
        &scene(cam, vec![DrawCmd::Shape(sh)], vec![]),
        "world_space_follows_camera_zoom",
    );
    assert!(near(px(&img, 290, 150), t.text, 2));
    assert!(near(px(&img, 310, 150), t.void, 2));
}

#[test]
fn clip_limits_drawing() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut sh = shape(Rect::new(0., 0., 400., 300.), ShapeKind::RoundRect);
    sh.fill = t.text;
    let img = render(
        &gpu,
        &scene(
            Camera::default(),
            vec![],
            vec![
                DrawCmd::ClipPush(Rect::new(0., 0., 100., 100.)),
                DrawCmd::Shape(sh),
                DrawCmd::ClipPop,
            ],
        ),
        "clip_limits_drawing",
    );
    assert!(near(px(&img, 50, 50), t.text, 2));
    assert!(near(px(&img, 150, 150), t.void, 2));
}

#[test]
fn diamond_fills_center_not_corners() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut sh = shape(Rect::new(100., 100., 20., 20.), ShapeKind::Diamond);
    sh.fill = t.text;
    let img = render(
        &gpu,
        &scene(Camera::default(), vec![], vec![DrawCmd::Shape(sh)]),
        "diamond_fills_center_not_corners",
    );
    assert!(near(px(&img, 110, 110), t.text, 2));
    assert!(near(px(&img, 101, 101), t.void, 2));
}

#[test]
fn missing_terminal_texture_draws_term_bg() {
    let gpu = gpu!();
    let t = Theme::default();
    let cmd = DrawCmd::Terminal {
        key: SessionKey {
            host: 7,
            id: "$99".into(),
        },
        rect: Rect::new(10., 10., 100., 50.),
        alpha: 1.0,
    };
    let img = render(
        &gpu,
        &scene(Camera::default(), vec![], vec![cmd]),
        "missing_terminal_texture_draws_term_bg",
    );
    assert!(near(px(&img, 50, 30), t.term_bg, 2));
}

#[test]
fn capsule_and_sweep_draw() {
    let gpu = gpu!();
    let mut cap = shape(
        Rect::new(10., 10., 100., 20.),
        ShapeKind::Capsule {
            a: Vec2::new(0.1, 0.5),
            b: Vec2::new(0.9, 0.5),
        },
    );
    cap.radius = 4.0;
    cap.fill = Rgba::hex(0xFF5FC8);
    let mut sw = shape(
        Rect::new(150., 100., 100., 60.),
        ShapeKind::Sweep {
            from: Side::Left,
            t: 0.5,
        },
    );
    sw.radius = 8.0;
    sw.border = Rgba::hex(0xFF5FC8);
    sw.border_w = 2.0;
    let img = render(
        &gpu,
        &scene(
            Camera::default(),
            vec![],
            vec![DrawCmd::Shape(cap.clone()), DrawCmd::Shape(sw)],
        ),
        "capsule_and_sweep_draw",
    );
    assert!(near(px(&img, 60, 20), cap.fill, 3));
    assert!(!near(px(&img, 11, 11), cap.fill, 30));
    // top border row of the sweep: lit at the middle, dark near the left end
    assert!(bright(px(&img, 200, 100)) > 100);
    assert!(bright(px(&img, 155, 100)) < 40);
}
