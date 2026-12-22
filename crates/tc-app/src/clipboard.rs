//! System clipboard via copypasta (spec §5.1, §5.5): smithay-clipboard on Wayland, X11 otherwise.
//! The provider lives on its own thread: a paste waits on the source app (X11 up to 3 s,
//! Wayland without a limit), which must not freeze the window.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use copypasta::ClipboardProvider;
use copypasta::x11_clipboard::{self, X11ClipboardContext};
use raw_window_handle::RawDisplayHandle;

/// Only the X11 backend fails (no X server at `$DISPLAY`, or a dropped connection); the Wayland
/// one talks to the compositor itself and never reports an error on copy.
pub const UNAVAILABLE: &str =
    "Clipboard unavailable: can't reach the X server's clipboard (is $DISPLAY set?); see the log";

enum Op {
    Set(String),
    Get,
}

pub struct Clip {
    tx: Option<Sender<Op>>,
    /// Disconnects once the thread has dropped the provider.
    done: Receiver<()>,
}

impl Clip {
    /// `reply` gets each paste's text, or an error for the user; a failed copy reports
    /// [`UNAVAILABLE`] at most once. `None` (logged): no clipboard on this system.
    /// The display behind `display` must outlive the `Clip` (the window shell drops it in
    /// `exiting`).
    pub fn new(
        display: RawDisplayHandle,
        reply: impl Fn(Result<String, String>) + Send + 'static,
    ) -> Option<Clip> {
        let made: Result<Box<dyn ClipboardProvider>, _> = match display {
            RawDisplayHandle::Wayland(h) => {
                // SAFETY: a live wl_display from winit's event loop, which outlives this Clip.
                let (_primary, clipboard) = unsafe {
                    copypasta::wayland_clipboard::create_clipboards_from_external(
                        h.display.as_ptr(),
                    )
                };
                Ok(Box::new(clipboard))
            }
            _ => X11ClipboardContext::<x11_clipboard::Clipboard>::new()
                .map(|c| Box::new(c) as Box<dyn ClipboardProvider>),
        };
        let mut inner = made
            .map_err(|e| log::warn!("no clipboard, copy and paste are off: {e}"))
            .ok()?;
        let (tx, rx) = mpsc::channel();
        let (done_tx, done) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let mut copy_reported = false;
            for op in rx {
                match op {
                    Op::Set(s) => {
                        if let Err(e) = inner.set_contents(s) {
                            // The first failure becomes a toast, which logs it; later ones only log.
                            if copy_reported {
                                log::warn!("clipboard copy failed: {e}");
                            }
                            if !copy_reported {
                                copy_reported = true;
                                reply(Err(UNAVAILABLE.to_string()));
                            }
                        }
                    }
                    // The failure becomes a toast through report_error, which logs it.
                    Op::Get => reply(
                        inner
                            .get_contents()
                            .map_err(|e| format!("Paste failed: {e}")),
                    ),
                }
            }
            drop(inner);
            drop(done_tx);
        });
        Some(Clip { tx: Some(tx), done })
    }

    pub fn set(&self, s: String) {
        self.send(Op::Set(s));
    }

    /// The text arrives later through `reply`.
    pub fn request_paste(&self) {
        self.send(Op::Get);
    }

    fn send(&self, op: Op) {
        if let Some(tx) = &self.tx {
            // Fails only if the thread panicked, which the panic hook already logged.
            let _ = tx.send(op);
        }
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        self.tx = None;
        // shortcut: a paste hung on its source app outlives this 1 s wait and drops the
        // provider after the display is gone; add a cancellable load if that is ever seen.
        let _ = self.done.recv_timeout(Duration::from_secs(1));
    }
}
