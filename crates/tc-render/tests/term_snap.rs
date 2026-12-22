//! T9 GPU tests: rasterize an alacritty `Term` into its cached texture, composite it, probe pixels.

use alacritty_terminal::Term;
use alacritty_terminal::event::VoidListener;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use tc_render::snapshot::save_png;
use tc_render::{Fonts, Gpu, OFFSCREEN_FORMAT, Renderer};
use tc_term::text::{feed, test_term};
use tc_types::{Camera, DrawCmd, Rect, Rgba, Scene, SessionKey, Theme, Vec2};

// 20x5 terminal drawn 1:1 into 400x200: cells are 20x40 px.
const W: u32 = 400;
const H: u32 = 200;
const CW: u32 = W / 20;
const CH: u32 = H / 5;

fn key() -> SessionKey {
    SessionKey {
        host: 1,
        id: "$1".into(),
    }
}

macro_rules! gpu {
    () => {{
        let Some(g) = tc_render::test_gpu_or_skip() else {
            return;
        };
        let info = g.adapter.get_info();
        eprintln!("adapter: {} ({:?})", info.name, info.backend);
        g
    }};
}

fn renderer(gpu: &Gpu) -> Renderer {
    Renderer::new(gpu, OFFSCREEN_FORMAT, Fonts::bundled("monospace"))
}

/// Updates the term's texture and composites it at (0, 0, W, H).
fn draw(gpu: &Gpu, term: &mut Term<VoidListener>, cursor: bool, name: &str) -> image::RgbaImage {
    let mut r = renderer(gpu);
    assert!(
        r.terms
            .update(gpu, &key(), term, (W, H), true, cursor, &Theme::default())
    );
    snap(gpu, &mut r, name)
}

/// Composites the cached texture at (0, 0, W, H) and saves it.
fn snap(gpu: &Gpu, r: &mut Renderer, name: &str) -> image::RgbaImage {
    let t = Theme::default();
    let scene = Scene {
        camera: Camera::default(),
        viewport: Vec2::new(W as f32, H as f32),
        world: vec![],
        screen: vec![DrawCmd::Terminal {
            key: key(),
            rect: Rect::new(0., 0., W as f32, H as f32),
            alpha: 1.0,
        }],
    };
    let img = r.render_to_image(gpu, (W, H), 1.0, &scene, &t, 0.0);
    let path = save_png(&img, name);
    eprintln!("snapshot: {}", path.display());
    img
}

fn bright(a: [u8; 4]) -> u8 {
    a[0].max(a[1]).max(a[2])
}

fn near(a: [u8; 4], b: [u8; 3], tol: u8) -> bool {
    (0..3).all(|i| a[i].abs_diff(b[i]) <= tol)
}

fn rgb(c: Rgba) -> [u8; 3] {
    [0, 1, 2].map(|i| (c.0[i] * 255.0).round() as u8)
}

/// Pixel near the top-left corner of a cell: background, never ink.
fn bg_at(img: &image::RgbaImage, col: u32, row: u32) -> [u8; 4] {
    img.get_pixel(col * CW + 2, row * CH + 2).0
}

fn cell_pixels(img: &image::RgbaImage, col: u32, row: u32) -> Vec<[u8; 4]> {
    let mut v = Vec::new();
    for y in row * CH..(row + 1) * CH {
        for x in col * CW..(col + 1) * CW {
            v.push(img.get_pixel(x, y).0);
        }
    }
    v
}

fn max_bright(img: &image::RgbaImage, col: u32, row: u32) -> u8 {
    cell_pixels(img, col, row)
        .into_iter()
        .map(bright)
        .max()
        .unwrap()
}

#[test]
fn text_draws_on_term_bg() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut term = test_term(20, 5);
    feed(&mut term, b"hello");
    let img = draw(&gpu, &mut term, false, "term_text_draws_on_term_bg");
    let bg = rgb(t.term_bg);
    let ink = max_bright(&img, 0, 0);
    assert!(
        ink > bg.into_iter().max().unwrap() + 60,
        "no ink in cell (0,0): {ink}"
    );
    assert!(
        cell_pixels(&img, 10, 3).iter().all(|p| near(*p, bg, 3)),
        "cell (10,3) is not plain term_bg"
    );
}

#[test]
fn ansi_and_truecolor_backgrounds() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut term = test_term(20, 5);
    feed(&mut term, b"\x1b[41m  \x1b[0m\x1b[48;2;10;200;30m  ");
    let img = draw(
        &gpu,
        &mut term,
        false,
        "term_ansi_and_truecolor_backgrounds",
    );
    assert!(
        near(bg_at(&img, 0, 0), rgb(t.ansi[1]), 3),
        "{:?}",
        bg_at(&img, 0, 0)
    );
    assert!(
        near(bg_at(&img, 2, 0), [10, 200, 30], 3),
        "{:?}",
        bg_at(&img, 2, 0)
    );
}

#[test]
fn indexed_256_colors() {
    let gpu = gpu!();
    let mut term = test_term(20, 5);
    feed(&mut term, b"\x1b[48;5;196m \x1b[0m\x1b[48;5;244m \x1b[0m");
    let img = draw(&gpu, &mut term, false, "term_indexed_256_colors");
    assert!(
        near(bg_at(&img, 0, 0), [255, 0, 0], 3),
        "{:?}",
        bg_at(&img, 0, 0)
    );
    assert!(
        near(bg_at(&img, 1, 0), [128, 128, 128], 3),
        "{:?}",
        bg_at(&img, 1, 0)
    );
}

#[test]
fn inverse_and_cursor_block() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut term = test_term(20, 5);
    feed(&mut term, b"\x1b[7mX\x1b[0m");
    let img = draw(&gpu, &mut term, true, "term_inverse_and_cursor_block");
    let fg = rgb(t.term_fg);
    assert!(near(bg_at(&img, 0, 0), fg, 3), "{:?}", bg_at(&img, 0, 0));
    assert!(
        near(bg_at(&img, 1, 0), fg, 3),
        "cursor {:?}",
        bg_at(&img, 1, 0)
    );
    assert!(near(bg_at(&img, 2, 0), rgb(t.term_bg), 3));
}

#[test]
fn wide_char_spans_two_cells() {
    let covered = std::process::Command::new("fc-list")
        .arg(":charset=754c")
        .output()
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(false);
    if !covered {
        eprintln!("SKIP: no font covers U+754C");
        return;
    }
    let gpu = gpu!();
    let t = Theme::default();
    let mut term = test_term(20, 5);
    feed(&mut term, "界".as_bytes());
    let img = draw(&gpu, &mut term, false, "term_wide_char_spans_two_cells");
    let bg = rgb(t.term_bg).into_iter().max().unwrap();
    assert!(max_bright(&img, 0, 0) > bg + 60, "no ink in column 0");
    assert!(max_bright(&img, 1, 0) > bg + 60, "no ink in column 1");
}

#[test]
fn rerender_only_when_needed() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut r = renderer(&gpu);
    let mut term = test_term(20, 5);
    let k = key();
    assert!(r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
    assert!(r.terms.texture(&k).is_some());
    assert!(!r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
    feed(&mut term, b"x");
    assert!(r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
    assert!(
        !r.terms
            .update(&gpu, &k, &mut term, (300, 150), false, false, &t)
    );
    assert!(
        r.terms
            .update(&gpu, &k, &mut term, (300, 150), true, false, &t)
    );
    assert!(
        r.terms
            .update(&gpu, &k, &mut term, (300, 150), true, true, &t)
    );
    assert!(
        !r.terms
            .update(&gpu, &k, &mut term, (300, 150), true, true, &t)
    );
    r.terms.remove(&k);
    assert!(r.terms.texture(&k).is_none());
}

#[test]
fn cell_aspect_is_sane() {
    let gpu = gpu!();
    let r = renderer(&gpu);
    let a = r.terms.cell_aspect();
    eprintln!("cell_aspect: {a}");
    assert!(0.35 < a && a < 0.75, "cell_aspect {a}");
}

#[test]
fn selection_highlights_and_rerenders() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut r = renderer(&gpu);
    let mut term = test_term(20, 5);
    let k = key();
    feed(&mut term, b"hello");
    assert!(r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
    assert!(!r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
    let mut sel = Selection::new(
        SelectionType::Simple,
        Point::new(Line(0), Column(0)),
        Side::Left,
    );
    sel.update(Point::new(Line(0), Column(2)), Side::Right);
    term.selection = Some(sel);
    assert!(r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
    let img = snap(&gpu, &mut r, "term_selection_on");
    assert!(
        near(bg_at(&img, 1, 0), rgb(t.term_fg), 3),
        "selected {:?}",
        bg_at(&img, 1, 0)
    );
    term.selection = None;
    assert!(r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
    let img = snap(&gpu, &mut r, "term_selection_off");
    assert!(
        near(bg_at(&img, 1, 0), rgb(t.term_bg), 3),
        "cleared {:?}",
        bg_at(&img, 1, 0)
    );
    assert!(!r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
}

/// Composites the cached texture into `rect` on a canvas twice the size.
fn composite_at(gpu: &Gpu, r: &mut Renderer, rect: Rect, name: &str) -> image::RgbaImage {
    let scene = Scene {
        camera: Camera::default(),
        viewport: Vec2::new((W * 2) as f32, (H * 2) as f32),
        world: vec![],
        screen: vec![DrawCmd::Terminal {
            key: key(),
            rect,
            alpha: 1.0,
        }],
    };
    let img = r.render_to_image(gpu, (W * 2, H * 2), 1.0, &scene, &Theme::default(), 0.0);
    eprintln!("snapshot: {}", save_png(&img, name).display());
    img
}

#[test]
fn fractional_tile_rect_draws_text_unblurred() {
    let gpu = gpu!();
    let mut term = test_term(20, 5);
    feed(&mut term, b"MWMWMWMW il|il|il|\r\n#@#@#@ ____ ====");
    let mut r = renderer(&gpu);
    assert!(r.terms.update(
        &gpu,
        &key(),
        &mut term,
        (W, H),
        true,
        false,
        &Theme::default()
    ));
    let sharp = composite_at(
        &gpu,
        &mut r,
        Rect::new(50., 50., W as f32, H as f32),
        "frac_sharp",
    );
    // A tile rect off by half a pixel in origin and size, as camera zoom gives.
    let frac = Rect::new(49.5, 50.4, W as f32 + 0.6, H as f32 - 0.7);
    let got = composite_at(&gpu, &mut r, frac, "frac_snapped");
    // Snapped to (50, 50) 1:1: identical pixels. Resampled: glyph edges smear.
    let mut worst = 0;
    for y in 50..50 + H {
        for x in 50..50 + W {
            let (a, b) = (sharp.get_pixel(x, y).0, got.get_pixel(x, y).0);
            worst = worst.max((0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap());
        }
    }
    assert!(worst <= 2, "text resampled: max channel diff {worst}");
}

#[test]
fn term_texture_never_exceeds_twice_the_window() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut r = renderer(&gpu);
    let mut term = test_term(20, 5);
    let k = key();
    r.terms.set_limit((800, 600));
    assert!(
        r.terms
            .update(&gpu, &k, &mut term, (4000, 3000), true, false, &t)
    );
    let (_, px) = r.terms.texture(&k).expect("texture");
    assert_eq!(px, (1600, 1200), "clamped to twice the window, aspect kept");
    // a wide tile keeps its aspect too
    assert!(
        r.terms
            .update(&gpu, &k, &mut term, (4000, 1000), true, false, &t)
    );
    assert_eq!(r.terms.texture(&k).expect("texture").1, (1600, 400));
}

#[test]
fn undrawn_terminal_textures_are_freed() {
    let gpu = gpu!();
    let t = Theme::default();
    let mut r = renderer(&gpu);
    let mut term = test_term(20, 5);
    let k = key();
    assert!(r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
    for _ in 0..120 {
        r.terms.end_frame();
    }
    assert!(r.terms.texture(&k).is_some(), "kept for 120 frames");
    r.terms.end_frame();
    assert!(r.terms.texture(&k).is_none(), "freed after 120 idle frames");
    // no damage, but the texture is gone: rebuild it
    assert!(r.terms.update(&gpu, &k, &mut term, (W, H), true, false, &t));
    assert!(r.terms.texture(&k).is_some());
}

#[test]
fn zoomed_tile_keeps_sharp_text_up_to_twice_the_window() {
    // A tile zoomed past the window shows part of itself at full scale: no downscale there.
    let gpu = gpu!();
    let t = Theme::default();
    let mut r = renderer(&gpu);
    let mut term = test_term(20, 5);
    let k = key();
    r.terms.set_limit((800, 600));
    assert!(
        r.terms
            .update(&gpu, &k, &mut term, (1500, 1100), true, false, &t)
    );
    assert_eq!(r.terms.texture(&k).expect("texture").1, (1500, 1100));
}
