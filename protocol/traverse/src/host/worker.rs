//! Background rendezvous worker loop: STUN discovery, record publishing, and device polling.

use super::*;
use crate::stun;

const STUN_RETRY_MIN: Millis = 5_000;
const PUBLISH_RETRY_MIN: Millis = 5_000;
const PUBLISH_RETRY_MAX: Millis = 60_000;

pub(super) fn stun_retry_delay(ok: bool, failures: u32) -> (Millis, u32) {
    if ok {
        (STUN_EVERY, 0)
    } else {
        let delay = STUN_RETRY_MIN
            .saturating_mul(1 << failures.min(6))
            .min(STUN_EVERY);
        (delay, failures.saturating_add(1))
    }
}

impl HostService {
    /// Drops the paths that closed. The map is write-locked only when one did, which is rare:
    /// a write lock every second made the receive thread's next datagram wait for it (and for
    /// every datagram in flight before it). The dropped paths go after the lock does.
    pub(super) fn prune_closed(&self) {
        let now_unix = unix_now();
        self.shared
            .ended
            .lock()
            .unwrap()
            .retain(|_, until| now_unix < *until);
        let any = self
            .shared
            .tunnels
            .read()
            .unwrap()
            .values()
            .any(|(_, tunnel)| tunnel.is_closed());
        if !any {
            return;
        }
        let closed: Vec<_> = {
            let mut tunnels = self.shared.tunnels.write().unwrap();
            let tags: Vec<[u8; 8]> = tunnels
                .iter()
                .filter(|(_, (_, tunnel))| tunnel.is_closed())
                .map(|(tag, _)| *tag)
                .collect();
            let closed: Vec<_> = tags
                .iter()
                .filter_map(|tag| tunnels.remove(tag).map(|entry| (*tag, entry)))
                .collect();
            if !closed.is_empty() {
                self.shared.tunnels_version.fetch_add(1, Ordering::Release);
                self.refresh_outer_routes(&tunnels);
            }
            closed
        };
        for (tag, (session, tunnel)) in &closed {
            self.mark_ended(*tag, *session, tunnel.epoch());
        }
        if !closed.is_empty() {
            self.clear_receive_cache();
        }
        drop(closed);
    }

    pub(super) fn run(&self) {
        let mut next_stun: Millis = 0;
        let mut stun_failures = 0;
        while !self.stopped() {
            let now = self.shared.node.now();
            if now >= next_stun {
                let ok = self.discover() || self.shared.config.stun_servers.is_empty();
                let (delay, next_failures) = stun_retry_delay(ok, stun_failures);
                stun_failures = next_failures;
                next_stun = now + delay;
            }
            self.serve_devices();
            self.prune_closed();
            let now = self.shared.node.now();
            self.shared
                .path_errors
                .lock()
                .unwrap()
                .retain(|_, (_, _, at)| now.saturating_sub(*at) < PATH_ERROR_FOR);
            for _ in 0..10 {
                if self.stopped() {
                    return;
                }
                thread::sleep(self.shared.node.wait(100));
            }
        }
    }

    fn discover(&self) -> bool {
        let answers = self.shared.node.stun(&self.shared.config.stun_servers);
        let local = self.shared.node.local_addr().ok();
        let mut public: Vec<SocketAddr> = Vec::new();
        for answer in &answers {
            if !public.contains(answer) {
                public.push(*answer);
            }
        }
        // This PC's own global IPv6 addresses, at the socket's port: a peer on an
        // IPv6-only network reaches them directly, even when no STUN server answered
        // over IPv6. Only a genuinely native IPv6 socket can be punched at them; an
        // IPv4-mapped IPv6 bind (like `[::ffff:127.0.0.1]`) is an IPv4 socket.
        if let Some(local) = local
            && crate::node::unmap_ipv4(local).is_ipv6()
        {
            for ip in &self.shared.config.local_ipv6 {
                let candidate = SocketAddr::new(IpAddr::V6(*ip), local.port());
                if !public.contains(&candidate) {
                    public.push(candidate);
                }
            }
        }
        let ok = !public.is_empty();
        let nat = local.map_or(Nat::Unknown, |local| {
            Nat::from_mapping(stun::mapping(local, &answers))
        });
        let changed = {
            let mut status = self.shared.status.lock().unwrap();
            status.stun_error = answers.is_empty().then(|| {
                "no STUN server answered: the PC may have no internet connection, or a firewall blocks UDP".to_owned()
            });
            let changed = status.public != public;
            status.public = public;
            status.nat = nat;
            changed
        };
        // A changed address is republished right away.
        if changed {
            for state in self.shared.devices.lock().unwrap().iter_mut() {
                state.published = None;
                state.publish_retry_at = None;
                state.publish_failures = 0;
            }
        }
        ok
    }

    /// Starts the publications and the looks for devices' records that are due; both run on
    /// threads of their own, so a slow DHT never holds this loop or another device back.
    pub(super) fn serve_devices(&self) {
        let (public, nat) = {
            let status = self.shared.status.lock().unwrap();
            (status.public.clone(), status.nat)
        };
        let window = record::window(self.shared.node.unix());
        let (open, healthy): (Vec<[u8; 8]>, Vec<[u8; 8]>) = {
            let tunnels = self.shared.tunnels.read().unwrap();
            let open = tunnels
                .iter()
                .filter(|(_, (_, tunnel))| !tunnel.is_closed())
                .map(|(tag, _)| *tag)
                .collect();
            let healthy = tunnels
                .iter()
                .filter(|(_, (_, tunnel))| tunnel.healthy())
                .map(|(tag, _)| *tag)
                .collect();
            (open, healthy)
        };
        let now = self.shared.node.now();
        let mut devices = self.shared.devices.lock().unwrap();
        let publish: Vec<(String, Keys)> = devices
            .iter()
            .filter(|state| {
                !public.is_empty()
                    && state.publish_retry_at.is_none_or(|at| now >= at)
                    && match &state.published {
                        None => true,
                        Some((at_window, at, endpoints)) => {
                            // Saturating: a publication that ended after `now` was taken.
                            *at_window != window
                                || now.saturating_sub(*at) > PUBLISH_EVERY
                                || *endpoints != public
                        }
                    }
            })
            .map(|state| (state.device.id.clone(), state.keys.clone()))
            .collect();
        // The longest waiting first, while threads are free.
        let mut due: Vec<usize> = (0..devices.len())
            .filter(|&index| {
                let state = &devices[index];
                !state.polling
                    && poll_interval(state, &open, &healthy, now).is_some_and(|every| {
                        state
                            .last_poll
                            .is_none_or(|at| now.saturating_sub(at) >= every)
                    })
            })
            .collect();
        due.sort_by_key(|&index| devices[index].last_poll);
        let free = MAX_POLLS.saturating_sub(devices.iter().filter(|state| state.polling).count());
        let mut poll = Vec::new();
        for index in due.into_iter().take(free) {
            // The interval counts from the poll's start, so a slow lookup does not stretch it.
            devices[index].last_poll = Some(now);
            devices[index].polling = true;
            poll.push((
                devices[index].device.id.clone(),
                devices[index].keys.clone(),
            ));
        }
        let published = devices
            .iter()
            .filter(|state| state.published.is_some())
            .count();
        drop(devices);
        self.shared.status.lock().unwrap().published = published;

        for (id, keys) in poll {
            let polling = self.clone();
            let device = id.clone();
            let spawned = thread::Builder::new()
                .name("internet play poll".into())
                .spawn(move || {
                    let unix = polling.shared.node.unix();
                    polling.poll_device(&device, &keys, unix);
                });
            if spawned.is_err() {
                let mut devices = self.shared.devices.lock().unwrap();
                if let Some(state) = devices.iter_mut().find(|state| state.device.id == id) {
                    state.polling = false;
                }
            }
        }
        if !publish.is_empty() && !self.shared.publishing.swap(true, Ordering::AcqRel) {
            let publishing = self.clone();
            let spawned = thread::Builder::new()
                .name("internet play publish".into())
                .spawn(move || {
                    publishing.publish(publish, public, nat);
                    publishing.shared.publishing.store(false, Ordering::Release);
                });
            if spawned.is_err() {
                self.shared.publishing.store(false, Ordering::Release);
            }
        }
    }

    /// Publishes the host's record for each device in `due`, one after another.
    fn publish(&self, due: Vec<(String, Keys)>, public: Vec<SocketAddr>, nat: Nat) {
        for (id, keys) in due {
            if self.stopped() {
                return;
            }
            let unix = self.shared.node.unix();
            let window = record::window(unix);
            let now = self.shared.node.now();
            let record = Record {
                role: Role::Host,
                time: unix,
                session: self.shared.session,
                peer_session: [0; 16],
                nat,
                endpoints: public.clone(),
                ports: Some(self.shared.config.ports),
            };
            let target = keys.target(Role::Host, window);
            let value = record.stored_value(&keys, crate::crypto::random());
            let confirmed = self.shared.node.put(&target, &value);
            let mut devices = self.shared.devices.lock().unwrap();
            if let Some(state) = devices.iter_mut().find(|state| state.device.id == id) {
                if confirmed > 0 {
                    state.published = Some((window, now, public.clone()));
                    state.publish_retry_at = None;
                    state.publish_failures = 0;
                } else {
                    let delay = PUBLISH_RETRY_MIN
                        .saturating_mul(1 << state.publish_failures.min(4))
                        .min(PUBLISH_RETRY_MAX);
                    state.publish_failures = state.publish_failures.saturating_add(1);
                    state.publish_retry_at = Some(now + delay);
                }
            }
            drop(devices);
            self.shared.status.lock().unwrap().dht_error = (confirmed == 0).then(|| {
                "no DHT node stored the PC's record: UDP to the internet may be blocked".to_owned()
            });
        }
    }

    pub(super) fn poll_device(&self, id: &str, keys: &Keys, unix: u64) {
        // Current window (plus the previous window during its freshness overlap) runs
        // concurrently so an idle poll never exceeds one LOOKUP_DEADLINE, and any fresh record
        // for this session cancels the sibling lookup immediately.
        let queries = keys.lookup_targets(Role::Client, unix, true);
        let targets: Vec<crate::dht::Id> = queries.iter().map(|&(_, target)| target).collect();
        let is_fresh_match = |record: &Record| {
            unix.abs_diff(record.time) <= record::CLIENT_FRESH_SECONDS
                && record.peer_session == self.shared.session
        };
        let records: Vec<Record> = self
            .shared
            .node
            .get_concurrent(
                &targets,
                None,
                |index, values| {
                    let expected_window = queries[index].0;
                    let mut parsed: Vec<Record> = values
                        .iter()
                        .filter_map(|v| Record::from_value(keys, Role::Client, expected_window, v))
                        .collect();
                    // Prefer the freshest matching session record if present; otherwise keep
                    // any record for this host session so clock-skew detection still triggers.
                    if let Some(best) = parsed
                        .iter()
                        .filter(|r| is_fresh_match(r))
                        .max_by_key(|r| r.time)
                        .cloned()
                    {
                        return Some(best);
                    }
                    parsed
                        .drain(..)
                        .filter(|r| r.peer_session == self.shared.session)
                        .max_by_key(|r| r.time)
                },
                |_, record| is_fresh_match(record),
            )
            .into_iter()
            .flatten()
            .collect();
        let found = records
            .iter()
            .filter(|record| is_fresh_match(record))
            .max_by_key(|record| record.time);
        let now = self.shared.node.now();
        let mut devices = self.shared.devices.lock().unwrap();
        let Some(state) = devices.iter_mut().find(|state| state.device.id == id) else {
            return;
        };
        state.polling = false;
        let Some(record) = found else {
            // A record from the future means the clocks differ. An old one says nothing: it may be
            // of an earlier try, which nodes still keep.
            let ahead = records.iter().find(|record| {
                record.peer_session == self.shared.session
                    && record.time > unix + record::CLIENT_FRESH_SECONDS
            });
            if let Some(record) = ahead
                && state.from_future.replace(record.session) != Some(record.session)
            {
                self.clock_differs(&Peer::of(state), unix, record.time);
            }
            return;
        };
        state.heard = Some(now);
        if state.answered == Some(record.session) {
            return;
        }
        let peer = Peer::of(state);
        drop(devices);
        // A punch may be starting a path for this device: one concurrent start per device tag.
        let claim = peer.tag;
        if !self.shared.starting.lock().unwrap().insert(claim) {
            return;
        }
        let candidates = punch::candidates(&record.endpoints, record.nat);
        let opened = self.open(&peer, record.session, record.time, candidates);
        self.shared.starting.lock().unwrap().remove(&claim);
        if opened.is_some() || self.is_ended(peer.tag, record.session) {
            let mut devices = self.shared.devices.lock().unwrap();
            if let Some(state) = devices.iter_mut().find(|state| state.device.id == id) {
                state.answered = Some(record.session);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A socket bound to an IPv4-mapped IPv6 address is an IPv4 socket: publishing the PC's
    /// native IPv6 addresses at its port would advertise endpoints it cannot be punched at.
    #[test]
    fn mapped_ipv6_bind_does_not_advertise_native_ipv6_candidates() {
        let candidate: Ipv6Addr = "2001:db8::5".parse().unwrap();
        let config = HostConfig {
            ports: Ports::default(),
            service: "127.0.0.1".parse().unwrap(),
            per_device_source: false,
            bind: "[::ffff:127.0.0.1]:0".parse().unwrap(),
            local_ipv6: vec![candidate],
            stun_servers: Vec::new(),
            bootstrap: Vec::new(),
        };
        let Ok(host) = HostService::start(config) else {
            return;
        };
        let local = host.local_addr().unwrap();
        if !local.is_ipv6() {
            host.stop();
            return;
        }
        assert!(
            crate::node::unmap_ipv4(local).is_ipv4(),
            "a mapped bind canonicalizes to IPv4: {local}"
        );
        let _ = host.discover();
        let public = host.status().public;
        assert!(
            !public
                .iter()
                .any(|address| address.ip() == IpAddr::V6(candidate)),
            "a mapped IPv6 bind must not advertise native IPv6 candidates: {public:?}"
        );
        host.stop();
    }
}
