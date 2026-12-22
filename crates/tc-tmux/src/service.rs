//! Per-host tmux service: routes `TmuxCmd`s to host threads and returns `TmuxEvent`s.

use std::os::unix::fs::DirBuilderExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use tc_types::{TmuxCmd, TmuxEvent};

use crate::hostloop::run_host;
use crate::{HostSpec, SshOpts};

/// Dropping it (or sending `Shutdown`) stops every host thread and its control client.
pub struct TmuxService {
    pub cmds: Sender<TmuxCmd>,
    pub events: Receiver<TmuxEvent>,
}

pub fn start(
    hosts: Vec<HostSpec>,
    opts: SshOpts,
    new_size: (u16, u16),
    wake: Arc<dyn Fn() + Send + Sync>,
) -> TmuxService {
    if let Err(e) = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&opts.control_dir)
    {
        log::warn!("can't create {}: {e}", opts.control_dir.display());
    }
    let (cmds, cmd_rx) = unbounded::<TmuxCmd>();
    let (ev_tx, events) = unbounded();
    let routes: Vec<_> = hosts
        .into_iter()
        .map(|spec| {
            let (tx, rx) = unbounded();
            let (id, opts, ev_tx, wake) = (spec.id, opts.clone(), ev_tx.clone(), wake.clone());
            spawn_host(spec, opts, new_size, rx, ev_tx, wake, run_host);
            (id, tx)
        })
        .collect();
    thread::spawn(move || {
        for cmd in cmd_rx {
            let host = match &cmd {
                TmuxCmd::NewSession { host, .. }
                | TmuxCmd::Retry(host)
                | TmuxCmd::PrepareHook(host)
                | TmuxCmd::InstallHook { host, .. } => *host,
                TmuxCmd::Kill(k)
                | TmuxCmd::Rename(k, _)
                | TmuxCmd::SelectWindow(k, _)
                | TmuxCmd::SelectPane(k, _)
                | TmuxCmd::Scroll { key: k, .. }
                | TmuxCmd::Answer { key: k, .. }
                | TmuxCmd::ClearStatus { key: k, .. } => k.host,
                TmuxCmd::Shutdown => break,
            };
            if let Some((_, tx)) = routes.iter().find(|(id, _)| *id == host) {
                let _ = tx.send(cmd);
            }
        }
        for (_, tx) in &routes {
            let _ = tx.send(TmuxCmd::Shutdown);
        }
    });
    TmuxService { cmds, events }
}

type Runner = fn(
    HostSpec,
    SshOpts,
    (u16, u16),
    Receiver<TmuxCmd>,
    Sender<TmuxEvent>,
    Arc<dyn Fn() + Send + Sync>,
);

const RESTART_AFTER: Duration = if cfg!(test) {
    Duration::ZERO
} else {
    Duration::from_secs(5)
};
/// Restarts per host per hour before giving up.
const MAX_RESTARTS: usize = 3;

/// Runs `runner` on the host's thread; a panic becomes a `Failed` toast and a restart.
fn spawn_host(
    spec: HostSpec,
    opts: SshOpts,
    new_size: (u16, u16),
    rx: Receiver<TmuxCmd>,
    tx: Sender<TmuxEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    runner: Runner,
) {
    let id = spec.id;
    let body = move || {
        let fail = |message: String| {
            let _ = tx.send(TmuxEvent::Failed { host: id, message });
            wake();
        };
        let mut restarts: Vec<Instant> = Vec::new();
        loop {
            let (s, o, r) = (spec.clone(), opts.clone(), rx.clone());
            let (t, w) = (tx.clone(), wake.clone());
            let ran = catch_unwind(AssertUnwindSafe(|| runner(s, o, new_size, r, t, w)));
            let Err(payload) = ran else { return };
            let what = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".into());
            fail(format!("host worker crashed: {what}"));
            restarts.retain(|t| t.elapsed() < Duration::from_secs(3600));
            if restarts.len() >= MAX_RESTARTS {
                return fail(format!(
                    "{}: the host worker keeps crashing; restart tmuxcanvas to reconnect",
                    spec.name
                ));
            }
            restarts.push(Instant::now());
            thread::sleep(RESTART_AFTER);
        }
    };
    thread::Builder::new()
        .name(format!("tc-host-{id}"))
        .spawn(body)
        .expect("spawn host thread");
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn panics_once(
        spec: HostSpec,
        _: SshOpts,
        _: (u16, u16),
        _: Receiver<TmuxCmd>,
        tx: Sender<TmuxEvent>,
        _: Arc<dyn Fn() + Send + Sync>,
    ) {
        if CALLS.fetch_add(1, Ordering::SeqCst) == 0 {
            panic!("boom");
        }
        let _ = tx.send(TmuxEvent::ClipboardOff(spec.id));
    }

    #[test]
    fn panicking_host_reports_and_restarts() {
        let (_cmds, rx) = unbounded();
        let (tx, events) = unbounded();
        let opts = SshOpts {
            control_dir: "/nonexistent".into(),
            connect_timeout: 1,
            local_env: vec![],
        };
        let spec = crate::host_list(&[]).remove(0);
        spawn_host(spec, opts, (80, 24), rx, tx, Arc::new(|| {}), panics_once);
        let next = || events.recv_timeout(Duration::from_secs(5)).unwrap();
        let failed = TmuxEvent::Failed {
            host: 0,
            message: "host worker crashed: boom".into(),
        };
        assert_eq!(next(), failed);
        assert_eq!(next(), TmuxEvent::ClipboardOff(0));
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);
    }
}
