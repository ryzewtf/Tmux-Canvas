//! Touchpad pinch on Wayland via `zwp_pointer_gestures_v1`: winit 0.30 only reports
//! `PinchGesture` on macOS/iOS, so we listen on winit's own `wl_display` with our own queue.

use std::ffi::c_void;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::thread::JoinHandle;

use rustix::event::{PollFd, PollFlags, poll};
use wayland_backend::client::{Backend, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_pinch_v1::{
    self as pinch, ZwpPointerGesturePinchV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Per-event zoom factor minus one. `scale` is cumulative since Begin; `prev` is the last one.
/// Non-positive scales are ignored (and leave `prev` alone).
fn step(prev: &mut f64, scale: f64) -> Option<f32> {
    if scale <= 0.0 || scale.is_nan() {
        return None;
    }
    let d = scale / *prev - 1.0;
    *prev = scale;
    Some(d as f32)
}

#[derive(Default)]
struct State {
    /// Our window's `wl_surface` pointer.
    surface: usize,
    has_pointer: bool,
    /// A pinch that began on our surface is in progress.
    active: bool,
    prev: f64,
    pending: Vec<f32>,
}

pub struct Pinch {
    queue: EventQueue<State>,
    state: State,
    /// Shut down to stop the reader thread.
    stop: UnixStream,
    reader: Option<JoinHandle<()>>,
    _objects: (
        wl_seat::WlSeat,
        wl_pointer::WlPointer,
        ZwpPointerGesturePinchV1,
    ),
}

impl Pinch {
    /// `None` (logged) when the compositor has no pointer-gestures global or pointer.
    ///
    /// # Safety
    /// `display` must be winit's live `wl_display`, and the returned `Pinch` must be dropped
    /// before winit closes it. `surface` is only compared, never dereferenced.
    pub unsafe fn new(display: *mut c_void, surface: *mut c_void, wake: Wake) -> Option<Pinch> {
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, mut queue) = registry_queue_init::<State>(&conn)
            .map_err(|e| log::warn!("pinch: no Wayland registry: {e}"))
            .ok()?;
        let qh = queue.handle();
        let gestures: ZwpPointerGesturesV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|e| log::info!("pinch: compositor lacks zwp_pointer_gestures_v1: {e}"))
            .ok()?;
        let seat: wl_seat::WlSeat = globals
            .bind(&qh, 1..=5, ())
            .map_err(|e| log::info!("pinch: no wl_seat: {e}"))
            .ok()?;
        let mut state = State {
            surface: surface as usize,
            prev: 1.0,
            ..State::default()
        };
        // Wait for the seat's capabilities: get_pointer on a pointerless seat is a protocol
        // error, and that would kill winit's connection too.
        queue.roundtrip(&mut state).ok()?;
        if !state.has_pointer {
            log::info!("pinch: the seat has no pointer");
            return None;
        }
        // shortcut: a pointer that appears later (hotplug) isn't picked up; fine for a laptop touchpad.
        let pointer = seat.get_pointer(&qh, ());
        let pinch = gestures.get_pinch_gesture(&pointer, &qh, ());
        conn.flush().ok()?;
        let (stop, stop_rx) = UnixStream::pair().ok()?;
        let reader = std::thread::Builder::new()
            .name("wl-pinch".into())
            .spawn(move || read_loop(conn, stop_rx, wake))
            .ok()?;
        log::info!("pinch: listening on zwp_pointer_gestures_v1");
        Some(Pinch {
            queue,
            state,
            stop,
            reader: Some(reader),
            _objects: (seat, pointer, pinch),
        })
    }

    /// Pinch deltas since the last call (each one is a zoom factor minus one).
    pub fn drain(&mut self) -> Vec<f32> {
        if let Err(e) = self.queue.dispatch_pending(&mut self.state) {
            log::warn!("pinch: dispatch failed: {e}");
        }
        std::mem::take(&mut self.state.pending)
    }
}

impl Drop for Pinch {
    fn drop(&mut self) {
        let _ = self.stop.shutdown(std::net::Shutdown::Both);
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

/// winit's loop drops wakeups that dispatched nothing to *its* queue (its "spurious wake-up"
/// filter), so a pinch alone would sit in our queue until the next unrelated event. This thread
/// joins libwayland's multi-reader protocol on the shared socket and fires the app's wake (an
/// `EventLoopProxy` user event, which winit does honor) when events land in our queue.
fn read_loop(conn: Connection, stop: UnixStream, wake: Wake) {
    loop {
        let Some(guard) = conn.prepare_read() else {
            // Another reader (winit) already queued events for us in libwayland.
            match conn.backend().dispatch_inner_queue() {
                Ok(n) if n > 0 => wake(),
                Ok(_) => {}
                Err(e) => return log::warn!("pinch: reader stopped: {e}"),
            }
            continue;
        };
        let fd = guard.connection_fd();
        let mut fds = [
            PollFd::new(&fd, PollFlags::IN),
            PollFd::new(&stop, PollFlags::IN),
        ];
        match poll(&mut fds, None) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return log::warn!("pinch: reader stopped: {e}"),
        }
        if !fds[1].revents().is_empty() {
            return; // Dropping the guard cancels our read intent.
        }
        if fds[0].revents().is_empty() {
            continue;
        }
        match guard.read() {
            Ok(n) if n > 0 => wake(),
            Ok(_) => {}
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return log::warn!("pinch: reader stopped: {e}"),
        }
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for State {
    fn event(
        s: &mut State,
        _: &ZwpPointerGesturePinchV1,
        event: pinch::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            pinch::Event::Begin {
                surface, fingers, ..
            } => {
                // Two fingers only, like winit: 3/4-finger pinches belong to the compositor.
                s.active = fingers == 2 && surface.id().as_ptr() as usize == s.surface;
                s.prev = 1.0;
            }
            pinch::Event::Update { scale, .. } if s.active => {
                s.pending.extend(step(&mut s.prev, scale));
            }
            pinch::Event::End { .. } => {
                s.active = false;
                s.prev = 1.0;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        s: &mut State,
        _: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = event
        {
            s.has_pointer = c.contains(wl_seat::Capability::Pointer);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

delegate_noop!(State: ZwpPointerGesturesV1);
delegate_noop!(State: ignore wl_pointer::WlPointer);

#[cfg(test)]
mod tests {
    use super::*;

    fn deltas(scales: &[f64]) -> Vec<f32> {
        let mut prev = 1.0;
        scales.iter().filter_map(|&s| step(&mut prev, s)).collect()
    }

    #[test]
    fn pinch_deltas_compose_to_the_cumulative_scale() {
        let d = deltas(&[1.1, 1.21, 0.0, 1.21 * 0.5]);
        assert_eq!(d.len(), 3, "the non-positive scale is skipped");
        for (got, want) in d.iter().zip([0.1, 0.1, -0.5]) {
            assert!((got - want).abs() < 1e-6, "{d:?}");
        }
        let product: f32 = d.iter().map(|x| 1.0 + x).product();
        assert!((product - 0.605).abs() < 1e-6);
    }
}
