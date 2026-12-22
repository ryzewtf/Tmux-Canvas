//! Which sessions have messaged each other, and the messages in flight (Task 9).
//! A received message's `from` ("uds:<socket>") is paired with the pane that owns that socket.
//! Same host only: uds paths are host-local, and cross-host `from` values wait for the spike.

use std::collections::{BTreeSet, HashMap, HashSet};

use tc_types::{HostId, HostView, SessionKey};
use tc_ui::input::Flight;
use tc_ui::links::FLIGHT_SECS;

#[derive(Debug, Default)]
pub(super) struct Peers {
    /// Sorted pairs.
    links: BTreeSet<(SessionKey, SessionKey)>,
    /// Per receiver, the `"{from} {rest}"` values already paired; only those still in its recv.
    seen: HashMap<SessionKey, HashSet<String>>,
    /// (from, to, seen at).
    flights: Vec<(SessionKey, SessionKey, f64)>,
}

impl Peers {
    /// After host `h`'s view was applied. `first` = its first snapshot since connecting: its
    /// links are rebuilt from what its panes show now (a restarted tmux server can reuse session
    /// ids), and no flights start. `animate` = false queues no flights (reduced motion).
    pub fn on_host(&mut self, hosts: &[HostView], h: HostId, first: bool, animate: bool, now: f64) {
        if first {
            self.links.retain(|(a, b)| a.host != h && b.host != h);
            self.seen.retain(|k, _| k.host != h);
        }
        if let Some(v) = hosts.iter().find(|x| x.id == h) {
            let owner: HashMap<&str, &SessionKey> = v
                .sessions
                .iter()
                .flat_map(|s| s.peer_socks.iter().map(move |p| (p.as_str(), &s.key)))
                .collect();
            for r in &v.sessions {
                let ids: Vec<String> = r.recv.iter().map(|(f, x)| format!("{f} {x}")).collect();
                let seen = self.seen.entry(r.key.clone()).or_default();
                seen.retain(|id| ids.contains(id));
                for ((from, _), id) in r.recv.iter().zip(ids) {
                    if seen.contains(&id) {
                        continue;
                    }
                    // Not marked seen until its sender is known: the sender's socket may
                    // reach a later poll than the message.
                    let Some(&s) = from.strip_prefix("uds:").and_then(|p| owner.get(p)) else {
                        continue;
                    };
                    seen.insert(id);
                    if *s == r.key {
                        continue;
                    }
                    let pair = if *s < r.key {
                        (s.clone(), r.key.clone())
                    } else {
                        (r.key.clone(), s.clone())
                    };
                    self.links.insert(pair);
                    if !first && animate {
                        self.flights.push((s.clone(), r.key.clone(), now));
                    }
                }
            }
        }
        let find = |k: &SessionKey| {
            hosts
                .iter()
                .find(|x| x.id == k.host)
                .and_then(|x| x.sessions.iter().find(|s| s.key == *k))
        };
        let live = |k: &SessionKey| find(k).is_some_and(|s| !s.peer_socks.is_empty());
        // shortcut: a link lives while both sessions own any socket, so it outlives its own pane
        // when the session runs a second Claude; keep the sender socket per link if that shows.
        self.links.retain(|(a, b)| live(a) && live(b));
        self.seen.retain(|k, _| find(k).is_some());
    }

    /// Drops finished flights; true while any remain.
    pub fn step(&mut self, now: f64) -> bool {
        self.flights.retain(|f| now - f.2 < FLIGHT_SECS as f64);
        !self.flights.is_empty()
    }

    pub fn links(&self) -> Vec<(SessionKey, SessionKey)> {
        self.links.iter().cloned().collect()
    }

    pub fn flights(&self, now: f64) -> Vec<Flight> {
        self.flights
            .iter()
            .map(|(from, to, at)| Flight {
                from: from.clone(),
                to: to.clone(),
                age: (now - at) as f32,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_util::{key, session};
    use tc_types::{AgentStatus, HostState, SessionInfo};

    /// Session `i` on host `h`, owning `sock` (if any) and having received `recv`.
    fn sess(h: HostId, i: usize, sock: &str, recv: &[(&str, &str)]) -> SessionInfo {
        let mut s = session(h, i, &format!("s{i}"), AgentStatus::None);
        s.peer_socks = (!sock.is_empty())
            .then(|| sock.to_string())
            .into_iter()
            .collect();
        s.recv = recv
            .iter()
            .map(|(f, r)| (f.to_string(), r.to_string()))
            .collect();
        s
    }

    fn host(h: HostId, sessions: Vec<SessionInfo>) -> HostView {
        HostView {
            id: h,
            name: format!("h{h}"),
            state: HostState::Online,
            sessions,
            usage: Vec::new(),
        }
    }

    /// S = $0 owns /s/1, R = $1 owns /s/2; R received `recv`.
    fn pair(recv: &[(&str, &str)]) -> Vec<HostView> {
        vec![host(
            0,
            vec![sess(0, 0, "/s/1", &[]), sess(0, 1, "/s/2", recv)],
        )]
    }

    #[test]
    fn pairs_recv_with_sender_by_socket() {
        let mut p = Peers::default();
        p.on_host(&pair(&[]), 0, true, true, 0.0);
        p.on_host(&pair(&[("uds:/s/1", "5 p")]), 0, false, true, 1.0);
        assert_eq!(p.links(), vec![(key(0, 0), key(0, 1))]);
        let f = p.flights(1.5);
        assert_eq!(f.len(), 1);
        assert_eq!((&f[0].from, &f[0].to), (&key(0, 0), &key(0, 1)));
        assert!((f[0].age - 0.5).abs() < 1e-6);
    }

    #[test]
    fn same_socket_on_other_host_is_not_paired() {
        let mut p = Peers::default();
        let hosts = vec![
            host(0, vec![sess(0, 0, "/s/1", &[])]),
            host(1, vec![sess(1, 1, "/s/2", &[("uds:/s/1", "5 p")])]),
        ];
        p.on_host(&hosts, 0, false, true, 0.0);
        p.on_host(&hosts, 1, false, true, 0.0);
        assert!(p.links().is_empty());
        assert!(p.flights(0.0).is_empty());
    }

    #[test]
    fn first_snapshot_links_without_flight() {
        let mut p = Peers::default();
        p.on_host(&pair(&[("uds:/s/1", "5 p")]), 0, true, true, 0.0);
        assert_eq!(p.links().len(), 1);
        assert!(p.flights(0.0).is_empty());
    }

    #[test]
    fn repeated_value_fires_once() {
        let mut p = Peers::default();
        p.on_host(&pair(&[]), 0, true, true, 0.0);
        let h = pair(&[("uds:/s/1", "5 p")]);
        p.on_host(&h, 0, false, true, 1.0);
        p.on_host(&h, 0, false, true, 2.0);
        assert_eq!(p.flights(2.0).len(), 1);
        p.on_host(&pair(&[("uds:/s/1", "6 q")]), 0, false, true, 3.0);
        assert_eq!(p.flights(3.0).len(), 2);
    }

    #[test]
    fn recv_from_unknown_socket_is_ignored() {
        let mut p = Peers::default();
        p.on_host(&pair(&[]), 0, true, true, 0.0);
        for from in ["uds:/s/9", "bridge:abc", "", "uds:"] {
            p.on_host(&pair(&[(from, "5 p")]), 0, false, true, 1.0);
        }
        assert!(p.links().is_empty());
        assert!(p.flights(1.0).is_empty());
    }

    #[test]
    fn unknown_sender_pairs_once_its_socket_appears() {
        let mut p = Peers::default();
        let r = ("uds:/s/1", "5 p");
        // The sender's @agent_sock hasn't been polled yet.
        let early = vec![host(0, vec![sess(0, 0, "", &[]), sess(0, 1, "/s/2", &[r])])];
        p.on_host(&early, 0, false, true, 1.0);
        assert!(p.links().is_empty());
        p.on_host(&pair(&[r]), 0, false, true, 2.0);
        assert_eq!(p.links().len(), 1);
        assert_eq!(p.flights(2.0).len(), 1);
    }

    #[test]
    fn seen_keeps_only_current_values() {
        let mut p = Peers::default();
        p.on_host(&pair(&[]), 0, true, true, 0.0);
        for n in 0..50 {
            let rest = format!("{n} p");
            p.on_host(&pair(&[("uds:/s/1", &rest)]), 0, false, true, n as f64);
        }
        assert_eq!(p.seen.values().map(|s| s.len()).sum::<usize>(), 1);
    }

    #[test]
    fn reduce_motion_links_without_flights() {
        let mut c = crate::core::test_util::core();
        c.cfg.reduce_motion = true;
        c.inject(tc_types::TmuxEvent::Host(pair(&[]).remove(0)));
        c.inject(tc_types::TmuxEvent::Host(
            pair(&[("uds:/s/1", "5 p")]).remove(0),
        ));
        assert_eq!(c.peers.links().len(), 1);
        assert!(c.peers.flights(c.now()).is_empty());
    }

    #[test]
    fn first_snapshot_rebuilds_the_hosts_links() {
        // A restarted tmux server can reuse $0/$1 for unrelated sessions.
        let mut p = Peers::default();
        p.on_host(&pair(&[("uds:/s/1", "5 p")]), 0, true, true, 0.0);
        assert_eq!(p.links().len(), 1);
        p.on_host(&pair(&[]), 0, true, true, 1.0);
        assert!(p.links().is_empty());
    }

    #[test]
    fn self_message_ignored() {
        let mut p = Peers::default();
        p.on_host(&pair(&[]), 0, true, true, 0.0);
        p.on_host(&pair(&[("uds:/s/2", "5 p")]), 0, false, true, 1.0);
        assert!(p.links().is_empty());
        assert!(p.flights(1.0).is_empty());
    }

    #[test]
    fn link_drops_when_session_ends() {
        let mut p = Peers::default();
        p.on_host(&pair(&[("uds:/s/1", "5 p")]), 0, true, true, 0.0);
        assert_eq!(p.links().len(), 1);
        let ended = vec![host(
            0,
            vec![
                sess(0, 0, "", &[]),
                sess(0, 1, "/s/2", &[("uds:/s/1", "5 p")]),
            ],
        )];
        p.on_host(&ended, 0, false, true, 1.0);
        assert!(p.links().is_empty());
    }

    #[test]
    fn flights_expire() {
        let mut p = Peers::default();
        p.on_host(&pair(&[]), 0, true, true, 0.0);
        p.on_host(&pair(&[("uds:/s/1", "5 p")]), 0, false, true, 10.0);
        assert!(p.step(10.0 + 1.0));
        assert!(!p.step(10.0 + FLIGHT_SECS as f64 + 0.1));
        assert!(p.flights(20.0).is_empty());
    }
}
