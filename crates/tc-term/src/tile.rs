//! One terminal tile: an alacritty `Term` driven by a PTY child on its own thread.

use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, State};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Osc52, Term};
use alacritty_terminal::tty::{self, Pty, Shell};
use tc_types::Spawn;

pub type TermHandle = Arc<FairMutex<Term<Proxy>>>;

#[derive(Clone, Debug, PartialEq)]
pub enum TileEvent {
    Wakeup,
    Clipboard(String),
    Exited,
    Title(String),
    /// BEL from the terminal.
    Bell,
}

/// Event listener shared by the `Term` and the PTY loop. The sender cell is shared
/// between clones because both are built before the loop's sender exists.
#[derive(Clone)]
pub struct Proxy {
    sender: Arc<OnceLock<EventLoopSender>>,
    on_event: Arc<dyn Fn(TileEvent) + Send + Sync>,
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let ev = match event {
            Event::PtyWrite(s) => {
                // Device-attribute and other replies must reach the PTY.
                if let Some(tx) = self.sender.get() {
                    let _ = tx.send(Msg::Input(s.into_bytes().into()));
                }
                return;
            }
            Event::ClipboardStore(_, s) => TileEvent::Clipboard(s),
            Event::Wakeup => TileEvent::Wakeup,
            Event::Title(t) => TileEvent::Title(t),
            Event::Bell => TileEvent::Bell,
            Event::ChildExit(_) | Event::Exit => TileEvent::Exited,
            _ => return,
        };
        (self.on_event)(ev);
    }
}

pub struct Tile {
    pub term: TermHandle,
    sender: EventLoopSender,
    join: JoinHandle<(EventLoop<Pty, Proxy>, State)>,
    size: (u16, u16),
}

impl Tile {
    pub fn spawn(
        sp: &Spawn,
        cols: u16,
        rows: u16,
        on_event: Arc<dyn Fn(TileEvent) + Send + Sync>,
    ) -> std::io::Result<Tile> {
        let opts = tty::Options {
            shell: Some(Shell::new(sp.program.clone(), sp.args.clone())),
            env: sp.env.iter().cloned().collect(),
            // Without draining, the loop can see the child exit before its last output and drop
            // it (e.g. an attach that prints an error and exits).
            drain_on_exit: true,
            working_directory: None,
        };
        let pty = tty::new(&opts, window_size(cols, rows), 0)?;
        let proxy = Proxy {
            sender: Arc::default(),
            on_event,
        };
        let term = Arc::new(FairMutex::new(Term::new(
            term_config(),
            &TermSize { cols, rows },
            proxy.clone(),
        )));
        let event_loop =
            EventLoop::new(term.clone(), proxy.clone(), pty, opts.drain_on_exit, false)?;
        let sender = event_loop.channel();
        let _ = proxy.sender.set(sender.clone());
        let join = event_loop.spawn();
        Ok(Tile {
            term,
            sender,
            join,
            size: (cols, rows),
        })
    }

    pub fn write(&self, bytes: Vec<u8>) {
        let _ = self.sender.send(Msg::Input(bytes.into()));
    }

    /// PTY (`Msg::Resize`) + `term.resize`.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.size = (cols, rows);
        let _ = self.sender.send(Msg::Resize(window_size(cols, rows)));
        self.term.lock().resize(TermSize { cols, rows });
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Asks the PTY thread to end without waiting; repeating it is harmless.
    pub fn stop(&self) {
        let _ = self.sender.send(Msg::Shutdown);
    }

    /// `stop`, then join the PTY thread.
    pub fn shutdown(self) {
        self.stop();
        let _ = self.join.join();
    }
}

/// osc52 = OnlyCopy, scrolling_history = 0 (tmux owns history), kitty_keyboard = false.
pub fn term_config() -> Config {
    Config {
        scrolling_history: 0,
        osc52: Osc52::OnlyCopy,
        kitty_keyboard: false,
        ..Default::default()
    }
}

#[derive(Clone, Copy)]
pub struct TermSize {
    pub cols: u16,
    pub rows: u16,
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

fn window_size(cols: u16, rows: u16) -> WindowSize {
    WindowSize {
        num_cols: cols,
        num_lines: rows,
        cell_width: 8,
        cell_height: 16,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::text::feed;

    #[test]
    fn bell_reaches_the_tile_events() {
        let (tx, rx) = mpsc::channel();
        let proxy = Proxy {
            sender: Arc::default(),
            on_event: Arc::new(move |ev: TileEvent| tx.send(ev).unwrap()),
        };
        let mut term = Term::new(term_config(), &TermSize { cols: 10, rows: 2 }, proxy);
        feed(&mut term, b"\x07");
        assert!(rx.try_iter().any(|ev| ev == TileEvent::Bell));
    }
}
