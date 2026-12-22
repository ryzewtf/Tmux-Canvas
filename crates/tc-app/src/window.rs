//! winit + wgpu shell around `AppCore` (spec §5.1, §5.5, §5.7 pacing, §8 Wayland/Hyprland).

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use tc_app::core::{AppCore, CoreOpts, CursorKind, Effect, KeyInput, PointerInput};
use tc_render::{Fonts, Gpu, Renderer};
use tc_term::scroll::ScrollInput;
use tc_types::{Button, Mods, Theme, Vec2};
use wgpu::CurrentSurfaceTexture;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, KeyLocation, PhysicalKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, Window, WindowId};

use crate::clipboard::{self, Clip};
use crate::gestures::Pinch;
use crate::pacing::{Pacer, Wake};

enum Wakeup {
    /// PTY output or a tmux event arrived (sent by `AppCore`'s wake closure).
    Tick,
    /// The clipboard thread read a paste.
    Paste(String),
    /// A clipboard failure for the user.
    PasteFailed(String),
}

struct Gfx {
    renderer: Renderer,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    window: Arc<Window>,
}

struct App {
    /// Dropped in `exiting`, while the event loop's display connection is still alive.
    /// `None`: no clipboard on this system.
    clip: Option<Clip>,
    /// "Clipboard unavailable" was shown (once per run).
    clip_reported: bool,
    proxy: EventLoopProxy<Wakeup>,
    /// Wayland touchpad pinch; dropped in `exiting` like `clip`.
    pinch: Option<Pinch>,
    wake: Arc<dyn Fn() + Send + Sync>,
    core: AppCore,
    theme: Theme,
    terminal_font: String,
    gpu_power: wgpu::PowerPreference,
    pacer: Pacer,
    /// A `Wakeup::Tick` is queued and not yet handled; coalesces PTY wakes.
    pending: Arc<AtomicBool>,
    gfx: Option<Gfx>,
    error: Option<anyhow::Error>,
    mods: Mods,
    /// The IME is composing (non-empty preedit): typed text will arrive as `Ime::Commit`.
    ime_preedit: bool,
    /// The IME cursor area last given to the window; set only on change.
    ime_area: Option<tc_types::Rect>,
    /// Consecutive frames whose lost surface couldn't be recreated.
    surface_failures: u32,
    cursor: Vec2,
    start: Instant,
    last_frame: Instant,
}

pub fn run(opts: CoreOpts) -> anyhow::Result<()> {
    let theme = opts.config.theme.clone();
    let terminal_font = opts.config.terminal_font.clone();
    let gpu_power = if opts.config.gpu_high_performance {
        wgpu::PowerPreference::HighPerformance
    } else {
        wgpu::PowerPreference::LowPower
    };
    let event_loop = EventLoop::<Wakeup>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let app_proxy = proxy.clone();
    let pending = Arc::new(AtomicBool::new(false));
    let flag = pending.clone();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if !flag.swap(true, Ordering::AcqRel) {
            let _ = proxy.send_event(Wakeup::Tick);
        }
    });
    let now = Instant::now();
    let mut app = App {
        clip: None,
        clip_reported: false,
        proxy: app_proxy,
        pinch: None,
        wake: wake.clone(),
        core: AppCore::new(opts, wake),
        theme,
        terminal_font,
        gpu_power,
        pacer: Pacer::new(now),
        pending,
        gfx: None,
        error: None,
        mods: Mods::default(),
        ime_preedit: false,
        ime_area: None,
        surface_failures: 0,
        cursor: Vec2::default(),
        start: now,
        last_frame: now,
    };
    app.core.start_audio();
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

impl App {
    fn init(&mut self, el: &ActiveEventLoop) -> anyhow::Result<()> {
        let attrs = Window::default_attributes().with_title("tmuxcanvas");
        // app_id / WM_CLASS "tmuxcanvas", so Hyprland window rules can target it.
        let attrs = winit::platform::wayland::WindowAttributesExtWayland::with_name(
            attrs,
            "tmuxcanvas",
            "tmuxcanvas",
        );
        let attrs = winit::platform::x11::WindowAttributesExtX11::with_name(
            attrs,
            "tmuxcanvas",
            "tmuxcanvas",
        );
        let window = Arc::new(el.create_window(attrs)?);
        window.set_ime_allowed(true);
        self.gfx = Some(self.build_gfx(el, window.clone())?);
        let display = el.display_handle()?.as_raw();
        let proxy = self.proxy.clone();
        self.clip = Clip::new(display, move |r| {
            let _ = proxy.send_event(match r {
                Ok(text) => Wakeup::Paste(text),
                Err(e) => Wakeup::PasteFailed(e),
            });
        });
        let no_pinch =
            std::env::var("TMUXCANVAS_NO_PINCH").is_ok_and(|v| !v.is_empty() && v != "0");
        self.pinch = match (display, window.window_handle()?.as_raw()) {
            _ if no_pinch => {
                log::info!("pinch: disabled by TMUXCANVAS_NO_PINCH");
                None
            }
            // Safety: winit's display outlives `pinch`, which `exiting` drops first.
            (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(w)) => unsafe {
                Pinch::new(d.display.as_ptr(), w.surface.as_ptr(), self.wake.clone())
            },
            _ => {
                log::info!("pinch: touchpad pinch is only wired up on Wayland");
                None
            }
        };
        self.resize();
        Ok(())
    }

    /// Instance, device, surface, config and renderer for `window` (startup and device loss).
    fn build_gfx(&self, el: &ActiveEventLoop, window: Arc<Window>) -> anyhow::Result<Gfx> {
        let mut surface = None;
        let gpu = tc_render::gpu::first_backend(|backends| {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends,
                ..wgpu::InstanceDescriptor::new_with_display_handle(Box::new(
                    el.owned_display_handle(),
                ))
            });
            // A surface belongs to its instance; with no Vulkan loader this fails, so it's a
            // failed attempt, not the end.
            let s = instance
                .create_surface(window.clone())
                .map_err(|e| format!("no {backends:?} surface: {e}"))?;
            let g = Gpu::for_surface(instance, &s, self.gpu_power)
                .ok_or_else(|| format!("no {backends:?} adapter"))?;
            surface = Some(s);
            Ok(g)
        })
        .map_err(|e| anyhow::anyhow!("No GPU adapter for this window: {e}"))?;
        let surface = surface.expect("set with the gpu");
        let size = window.inner_size();
        let caps = surface.get_capabilities(&gpu.adapter);
        let mut config = surface
            .get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| anyhow::anyhow!("The GPU can't present to this window"))?;
        config.format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(config.format);
        // Vsync: Mailbox renders frames nobody sees. One frame in flight keeps typing latency low.
        config.present_mode = wgpu::PresentMode::Fifo;
        config.desired_maximum_frame_latency = 1;
        log::info!(
            "surface {:?} {:?} on {}",
            config.format,
            config.present_mode,
            gpu.adapter.get_info().name
        );
        let renderer = Renderer::new(&gpu, config.format, Fonts::bundled(&self.terminal_font));
        Ok(Gfx {
            renderer,
            surface,
            config,
            gpu,
            window,
        })
    }

    /// After a device loss, with the old `Gfx` already dropped (one surface per window).
    /// Three tries 0.5 s apart, then the loop exits with an error. True: drawing can go on.
    fn rebuild_gfx(&mut self, el: &ActiveEventLoop, window: Arc<Window>) -> bool {
        for attempt in 1..=3 {
            match self.build_gfx(el, window.clone()) {
                Ok(g) => {
                    self.gfx = Some(g);
                    self.resize();
                    return true;
                }
                Err(e) if attempt < 3 => {
                    log::warn!("GPU rebuild attempt {attempt} failed: {e:#}");
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(e) => self.fail(el, format!("GPU device lost and can't be rebuilt: {e:#}")),
            }
        }
        false
    }

    /// Logs, then ends the event loop; `run` returns the error and `main` prints it to stderr.
    fn fail(&mut self, el: &ActiveEventLoop, msg: String) {
        log::error!("{msg}");
        self.error = Some(anyhow::anyhow!(msg));
        el.exit();
    }

    /// Reconfigures the surface to the window's size (skipped at 0×0) and updates the viewport.
    fn resize(&mut self) {
        let Some(g) = &mut self.gfx else { return };
        let size = g.window.inner_size();
        let scale = g.window.scale_factor();
        g.config.width = size.width;
        g.config.height = size.height;
        if size.width > 0 && size.height > 0 {
            g.surface.configure(&g.gpu.device, &g.config);
        }
        let logical = size.to_logical::<f32>(scale);
        self.core
            .set_viewport(Vec2::new(logical.width, logical.height));
        g.window.request_redraw();
    }

    fn redraw_soon(&self) {
        if let Some(g) = &self.gfx {
            g.window.request_redraw();
        }
    }

    fn scale(&self) -> f64 {
        self.gfx.as_ref().map_or(1.0, |g| g.window.scale_factor())
    }

    fn clip_unavailable(&mut self) {
        if !std::mem::replace(&mut self.clip_reported, true) {
            self.core.report_error(clipboard::UNAVAILABLE.to_string());
        }
    }

    fn apply(&mut self, effects: Vec<Effect>) {
        for e in effects {
            match e {
                Effect::Copy(s) => match &self.clip {
                    Some(c) => c.set(s),
                    None => self.clip_unavailable(),
                },
                Effect::RequestPaste => match &self.clip {
                    Some(c) => c.request_paste(),
                    None => self.clip_unavailable(),
                },
                Effect::OpenUrl(u) => {
                    if let Err(e) = open_url(&u) {
                        self.core.report_error(format!("Couldn't open {u}: {e}"));
                    }
                }
                Effect::Cursor(c) => {
                    if let Some(g) = &self.gfx {
                        g.window.set_cursor(cursor_icon(c));
                    }
                }
            }
        }
    }

    fn redraw(&mut self, el: &ActiveEventLoop) {
        if let Some(old) = self.gfx.take_if(|g| g.gpu.is_lost()) {
            log::warn!("GPU device lost; rebuilding");
            let window = old.window.clone();
            drop(old);
            if !self.rebuild_gfx(el, window) {
                return;
            }
        }
        let fx = self.core.pump();
        self.apply(fx);
        // This frame shows every change so far; a wake must not draw another one for them.
        self.core.take_changed();
        let now = Instant::now();
        // Clamped so the first frame after idling doesn't jump a fresh animation to its end.
        let dt = (now - self.last_frame).as_secs_f32().min(1.0 / 30.0);
        self.last_frame = now;
        let animating = self.core.tick(dt);
        let time = shader_time(now - self.start);
        let Some(g) = &mut self.gfx else { return };
        if g.config.width == 0 || g.config.height == 0 {
            // Minimized (X11 reports 0×0): nothing to draw; `Resized` restarts drawing.
            return el.set_control_flow(ControlFlow::Wait);
        }
        let mut dirty = false;
        let mut fatal = None;
        let acquired = match g.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(f) => Some((f, false)),
            CurrentSurfaceTexture::Suboptimal(f) => Some((f, true)),
            CurrentSurfaceTexture::Outdated => {
                g.surface.configure(&g.gpu.device, &g.config);
                dirty = true;
                None
            }
            CurrentSurfaceTexture::Lost => {
                match g.gpu.instance.create_surface(g.window.clone()) {
                    Ok(s) => {
                        g.surface = s;
                        g.surface.configure(&g.gpu.device, &g.config);
                    }
                    Err(e) => {
                        self.surface_failures += 1;
                        log::warn!("surface lost and can't be recreated: {e}");
                        if self.surface_failures >= 3 {
                            fatal = Some(format!("Window surface lost for good: {e}"));
                        }
                    }
                }
                // Draw again now: the next frame retries, a 3rd failure in a row ends the run.
                dirty = true;
                None
            }
            CurrentSurfaceTexture::Occluded => {
                self.pacer.surface_occluded();
                None
            }
            CurrentSurfaceTexture::Timeout => None,
            CurrentSurfaceTexture::Validation => {
                log::warn!("surface validation error");
                None
            }
        };
        if let Some(msg) = fatal {
            return self.fail(el, msg);
        }
        if let Some((frame, suboptimal)) = acquired {
            self.surface_failures = 0;
            self.pacer.set_occluded(false);
            let scale = g.window.scale_factor() as f32;
            // First: it updates `cell_aspect`, which the scene's layout depends on.
            self.core.prepare_render(&mut g.renderer, &g.gpu, scale);
            let scene = self.core.scene();
            let view = frame.texture.create_view(&Default::default());
            let size = (g.config.width, g.config.height);
            g.renderer
                .render(&g.gpu, &view, size, scale, &scene, &self.theme, time);
            g.window.pre_present_notify();
            g.gpu.queue.present(frame);
            if suboptimal {
                g.surface.configure(&g.gpu.device, &g.config);
            }
        }
        let ime_area = self.core.ime_cursor_rect();
        if let Some(r) = ime_area.filter(|_| ime_area != self.ime_area) {
            g.window.set_ime_cursor_area(
                // The core works in logical pixels.
                LogicalPosition::new(r.x as f64, r.y as f64),
                LogicalSize::new(r.w as f64, r.h as f64),
            );
        }
        self.ime_area = ime_area;
        let background = self.core.background_period();
        // Read after the frame: it includes the tiles whose redraw `prepare_render` held back.
        let deadline = self.core.next_deadline();
        match self
            .pacer
            .next(Instant::now(), animating, dirty, background, deadline)
        {
            Wake::Now => {
                el.set_control_flow(ControlFlow::Wait);
                g.window.request_redraw();
            }
            Wake::At(t) => el.set_control_flow(ControlFlow::WaitUntil(t)),
            Wake::Idle => el.set_control_flow(ControlFlow::Wait),
        }
    }

    fn pointer(&mut self, p: PointerInput) {
        let fx = self.core.on_pointer(p);
        self.apply(fx);
    }
}

impl ApplicationHandler<Wakeup> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        if let Err(e) = self.init(el) {
            self.error = Some(e);
            el.exit();
        }
    }

    fn new_events(&mut self, el: &ActiveEventLoop, cause: StartCause) {
        // The background tick or a core deadline: `WaitUntil` only wakes the loop, it doesn't
        // redraw.
        if let StartCause::ResumeTimeReached { .. } = cause {
            // Disarm the past deadline: hidden on Wayland, the redraw may never come and the
            // loop would spin. The next frame re-arms it.
            el.set_control_flow(ControlFlow::Wait);
            self.redraw_soon();
        }
    }

    fn about_to_wait(&mut self, _el: &ActiveEventLoop) {
        let Some(p) = &mut self.pinch else { return };
        let deltas = p.drain();
        if deltas.is_empty() {
            return;
        }
        for d in deltas {
            self.core.on_pinch(self.cursor, d);
        }
        self.redraw_soon();
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, ev: Wakeup) {
        match ev {
            Wakeup::Tick => {
                self.pending.store(false, Ordering::Release);
                // Pump here too, so OSC 52 copies land even while the window is hidden and not
                // drawing.
                let fx = self.core.pump();
                // An identical host poll changes nothing on screen: don't draw a frame for it.
                let draw = !fx.is_empty() || self.core.take_changed();
                self.apply(fx);
                if !draw {
                    return;
                }
            }
            Wakeup::Paste(text) => self.core.on_paste(text),
            Wakeup::PasteFailed(e) => self.core.report_error(e),
        }
        self.redraw_soon();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let scale = self.scale() as f32;
        match event {
            WindowEvent::RedrawRequested => return self.redraw(el),
            WindowEvent::CloseRequested => return el.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.resize(),
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                self.mods = Mods {
                    ctrl: s.control_key(),
                    alt: s.alt_key(),
                    shift: s.shift_key(),
                    logo: s.super_key(),
                };
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                // Synthetic presses replay held keys on focus gain; they must not reach a terminal.
                if is_synthetic {
                    return;
                }
                let shortcut = self.mods.ctrl || self.mods.alt || self.mods.logo;
                if ime_swallows(
                    self.ime_preedit,
                    shortcut,
                    event.text.is_some(),
                    matches!(event.logical_key, Key::Character(_)),
                ) {
                    return;
                }
                let base = base_of(event.physical_key, &event.key_without_modifiers());
                let fx = self.core.on_key(KeyInput {
                    key: event.logical_key,
                    base,
                    numpad: event.location == KeyLocation::Numpad,
                    text: event.text.map(|t| t.to_string()),
                    mods: self.mods,
                    pressed: event.state == ElementState::Pressed,
                });
                self.apply(fx);
            }
            WindowEvent::Ime(Ime::Preedit(s, _)) => self.ime_preedit = !s.is_empty(),
            WindowEvent::Ime(Ime::Disabled) => self.ime_preedit = false,
            WindowEvent::Ime(Ime::Commit(s)) => {
                self.ime_preedit = false;
                // Text, not a chord: the modifiers held while composing don't apply.
                let fx = self.core.on_key(KeyInput {
                    key: Key::Character(s.as_str().into()),
                    base: None,
                    numpad: false,
                    text: Some(s),
                    mods: Mods::default(),
                    pressed: true,
                });
                self.apply(fx);
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = Vec2::new(position.x as f32 / scale, position.y as f32 / scale);
                self.pointer(PointerInput::Move {
                    pos: self.cursor,
                    mods: self.mods,
                });
            }
            WindowEvent::CursorLeft { .. } => self.pointer(PointerInput::Leave),
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Middle => Button::Middle,
                    MouseButton::Right => Button::Right,
                    _ => return,
                };
                let (pos, mods) = (self.cursor, self.mods);
                self.pointer(match state {
                    ElementState::Pressed => PointerInput::Down { pos, button, mods },
                    ElementState::Released => PointerInput::Up { pos, button, mods },
                });
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // winit's sign, unchanged: +dy = wheel up / content moves down.
                let input = match delta {
                    MouseScrollDelta::LineDelta(dx, dy) => ScrollInput::Lines { dx, dy },
                    MouseScrollDelta::PixelDelta(p) => ScrollInput::Pixels {
                        dx: p.x as f32 / scale,
                        dy: p.y as f32 / scale,
                    },
                };
                let fx = self.core.on_scroll(self.cursor, input, self.mods);
                self.apply(fx);
            }
            WindowEvent::PinchGesture { delta, .. } => {
                self.core.on_pinch(self.cursor, delta as f32)
            }
            WindowEvent::Focused(f) => {
                if f {
                    self.pacer.set_occluded(false);
                }
                self.core.on_window_focus(f)
            }
            WindowEvent::Occluded(o) => self.pacer.set_occluded(o),
            _ => return,
        }
        self.redraw_soon();
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        self.core.shutdown();
        self.pinch = None;
        self.clip = None;
    }
}

/// Physical letter keys in order; Ctrl+C must work on layouts whose letters aren't Latin.
const LETTER_KEYS: [KeyCode; 26] = [
    KeyCode::KeyA,
    KeyCode::KeyB,
    KeyCode::KeyC,
    KeyCode::KeyD,
    KeyCode::KeyE,
    KeyCode::KeyF,
    KeyCode::KeyG,
    KeyCode::KeyH,
    KeyCode::KeyI,
    KeyCode::KeyJ,
    KeyCode::KeyK,
    KeyCode::KeyL,
    KeyCode::KeyM,
    KeyCode::KeyN,
    KeyCode::KeyO,
    KeyCode::KeyP,
    KeyCode::KeyQ,
    KeyCode::KeyR,
    KeyCode::KeyS,
    KeyCode::KeyT,
    KeyCode::KeyU,
    KeyCode::KeyV,
    KeyCode::KeyW,
    KeyCode::KeyX,
    KeyCode::KeyY,
    KeyCode::KeyZ,
];

/// `KeyInput.base`: the unmodified key's single char (ASCII lowercased). A non-ASCII char on a
/// physical letter key (Cyrillic `с` on C) gives that Latin letter; an ASCII char wins over the
/// physical key, so AZERTY/Dvorak shortcuts follow the printed letter.
fn base_of(physical: PhysicalKey, unmodified: &Key) -> Option<char> {
    let c = match unmodified {
        Key::Character(s) if s.chars().count() == 1 => s.chars().next()?,
        _ => return None,
    };
    if c.is_ascii() {
        return Some(c.to_ascii_lowercase());
    }
    let letter = match physical {
        PhysicalKey::Code(code) => LETTER_KEYS.iter().position(|k| *k == code),
        PhysicalKey::Unidentified(_) => None,
    };
    Some(letter.map_or(c, |i| (b'a' + i as u8) as char))
}

/// The shader clock, wrapped hourly: an f32 of seconds loses millisecond precision after hours.
fn shader_time(elapsed: Duration) -> f32 {
    (elapsed.as_secs_f64() % 3600.0) as f32
}

fn cursor_icon(c: CursorKind) -> CursorIcon {
    match c {
        CursorKind::Default => CursorIcon::Default,
        CursorKind::Text => CursorIcon::Text,
        CursorKind::Pointer => CursorIcon::Pointer,
        CursorKind::Grab => CursorIcon::Grab,
        CursorKind::Grabbing => CursorIcon::Grabbing,
        CursorKind::Resize => CursorIcon::NwseResize,
    }
}

/// Detached `xdg-open`, no shell, null stdio; a thread reaps it so it never lingers as a zombie.
fn open_url(url: &str) -> std::io::Result<()> {
    let mut child = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// A key event's text is dropped only while the IME composes: its commit carries the text.
/// With the IME on but idle (Latin mode), keys come through as plain key events.
/// Shortcuts (Ctrl/Alt/Super) and named keys always pass.
fn ime_swallows(preedit: bool, shortcut: bool, has_text: bool, is_char: bool) -> bool {
    preedit && !shortcut && has_text && is_char
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::{NamedKey, NativeKeyCode};

    #[test]
    fn base_char_from_unmodified_key() {
        let none = PhysicalKey::Unidentified(NativeKeyCode::Unidentified);
        let ch = |s: &str| Key::Character(s.into());
        let code = PhysicalKey::Code;
        assert_eq!(base_of(none, &ch("C")), Some('c'));
        assert_eq!(base_of(none, &ch("с")), Some('с'));
        assert_eq!(base_of(none, &Key::Named(NamedKey::Enter)), None);
        assert_eq!(base_of(none, &ch("ab")), None);
        // Cyrillic layout: the physical C key gives Latin c.
        assert_eq!(base_of(code(KeyCode::KeyC), &ch("с")), Some('c'));
        assert_eq!(base_of(code(KeyCode::KeyZ), &ch("я")), Some('z'));
        // AZERTY: the printed letter wins over the physical position.
        assert_eq!(base_of(code(KeyCode::KeyQ), &ch("a")), Some('a'));
        // A non-letter key keeps its own char.
        assert_eq!(base_of(code(KeyCode::Digit2), &ch("é")), Some('é'));
    }

    #[test]
    fn ime_only_swallows_keys_while_composing() {
        // IME on but not composing (fcitx5/ibus in Latin mode): typing must reach the terminal.
        assert!(!ime_swallows(false, false, true, true));
        // Composing: the commit will carry the text.
        assert!(ime_swallows(true, false, true, true));
        // Shortcuts and named keys always pass.
        assert!(!ime_swallows(true, true, true, true));
        assert!(!ime_swallows(true, false, false, false));
    }

    #[test]
    fn shader_clock_wraps_hourly() {
        let t = shader_time(Duration::from_secs_f64(3600.5));
        assert!((t - 0.5).abs() < 1e-3, "{t}");
        let t = shader_time(Duration::from_secs(36_000) + Duration::from_millis(1250));
        assert!((t - 1.25).abs() < 1e-3, "{t}");
    }
}
