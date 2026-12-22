//! Sound levels of what this computer is playing, from a hidden `cava`, which listens to the
//! default output (not the microphone).

use std::io::{ErrorKind, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use crossbeam_channel::{Receiver, bounded};
use tc_types::BARS;

/// Levels 0..1, lowest pitch first.
pub type Frame = [f32; BARS];

/// Frames held for the app; more are dropped (nobody reads while the window is hidden).
const QUEUE: usize = 8;

/// cava's own smoothing blurs beats together, so it is off. Never set `sleep_timer`: cava ends
/// with the app only because its next write fails, and asleep it doesn't write.
const CONFIG: &str = "\
[general]
bars = 40
framerate = 30
[output]
method = raw
raw_target = /dev/stdout
data_format = binary
bit_format = 8bit
channels = mono
[smoothing]
noise_reduction = 0
";

pub struct Audio {
    /// 30 per second, silent ones too; disconnects when cava ends.
    pub frames: Receiver<Frame>,
    child: Child,
}

impl Audio {
    /// Calls `wake` when sound starts after silence and when cava ends.
    pub fn start(wake: Arc<dyn Fn() + Send + Sync>) -> Result<Audio, String> {
        let mut cmd = Command::new("cava");
        cmd.args(["-p", "/dev/stdin"]);
        Audio::spawn(cmd, wake)
    }

    pub(crate) fn spawn(
        mut cmd: Command,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Audio, String> {
        let name = cmd.get_program().to_string_lossy().into_owned();
        let child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let mut child = child.map_err(|e| match e.kind() {
            ErrorKind::NotFound => {
                format!("{name} isn't installed, so the background won't react to sound")
            }
            _ => format!("Can't start {name}, so the background won't react to sound: {e}"),
        })?;
        if let Some(mut stdin) = child.stdin.take() {
            // It fails only if the child is already gone, which `frames` disconnecting reports.
            let _ = stdin.write_all(CONFIG.as_bytes());
        }
        let mut out = child.stdout.take().expect("piped");
        let (tx, frames) = bounded(QUEUE);
        std::thread::spawn(move || {
            let mut buf = [0u8; BARS];
            let mut sounding = false;
            while out.read_exact(&mut buf).is_ok() {
                let _ = tx.try_send(buf.map(|b| f32::from(b) / 255.0));
                let sound = buf.iter().any(|&b| b > 0);
                if sound && !sounding {
                    wake();
                }
                sounding = sound;
            }
            drop(tx);
            wake();
        });
        Ok(Audio { frames, child })
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        // Both fail only when it is already gone.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::{RecvTimeoutError, unbounded};
    use std::time::Duration;

    const SOON: Duration = Duration::from_secs(5);
    /// Shell helpers: one loud frame, one silent frame.
    const SH: &str =
        "loud() { head -c 40 /dev/zero | tr '\\0' '\\377'; }; quiet() { head -c 40 /dev/zero; }; ";

    /// Runs `script` in place of cava; the receiver gets a message per wake.
    fn run(script: &str) -> (Audio, Receiver<()>) {
        let (tx, wakes) = unbounded();
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(format!("{SH}{script}"));
        let wake = Arc::new(move || {
            let _ = tx.send(());
        });
        (Audio::spawn(cmd, wake).unwrap(), wakes)
    }

    #[test]
    fn frames_are_split_and_scaled() {
        let (a, _w) = run("loud; quiet; sleep 60");
        assert_eq!(a.frames.recv_timeout(SOON), Ok([1.0; BARS]));
        assert_eq!(a.frames.recv_timeout(SOON), Ok([0.0; BARS]));
    }

    #[test]
    fn a_missing_program_is_an_error_with_its_name() {
        let e = Audio::spawn(Command::new("tc-no-such-program"), Arc::new(|| {}));
        let e = e.err().expect("must fail");
        assert!(e.contains("tc-no-such-program isn't installed"), "{e}");
    }

    #[test]
    fn wakes_once_per_silence_to_sound() {
        let (a, wakes) = run("quiet; loud; loud; quiet; quiet; loud; sleep 60");
        for _ in 0..6 {
            a.frames.recv_timeout(SOON).unwrap();
        }
        // The wake follows its frame into the queue.
        wakes.recv_timeout(SOON).unwrap();
        wakes.recv_timeout(SOON).unwrap();
        assert!(wakes.try_recv().is_err());
    }

    #[test]
    fn a_full_queue_drops_frames_without_blocking() {
        // Nobody reads, as while the window is hidden: the reader still reaches the end.
        let (a, wakes) = run("for i in 1 2 3 4 5; do loud; loud; loud; loud; done");
        wakes.recv_timeout(SOON).unwrap(); // sound
        wakes.recv_timeout(SOON).unwrap(); // the end
        assert_eq!(a.frames.iter().count(), QUEUE);
    }

    #[test]
    fn the_stream_ending_disconnects() {
        let (a, _w) = run("exit 1");
        let end = a.frames.recv_timeout(SOON);
        assert_eq!(end, Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn dropping_it_ends_the_child() {
        let (a, _w) = run("exec sleep 60");
        let proc = format!("/proc/{}", a.child.id());
        assert!(std::path::Path::new(&proc).exists());
        drop(a);
        assert!(!std::path::Path::new(&proc).exists());
    }
}
