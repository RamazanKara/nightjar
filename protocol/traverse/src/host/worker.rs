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
                thread::sleep(Duration::from_millis(100));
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
        // over IPv6. Only an IPv6 (dual-stack) socket can be punched at them.
        if let Some(local) = local
            && local.is_ipv6()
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
        let window = record::window(unix_now());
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
                .spawn(move || polling.poll_device(&device, &keys, unix_now()));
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
            let unix = unix_now();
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
            let [bucketed, legacy] = record.items(&keys, window, crate::crypto::random());
            let confirmed = self.shared.node.put(&bucketed);
            // Dual-publish compat: a device that has not upgraded looks up only the legacy
            // static name, so the same record goes out under it too. Best effort: it is
            // attempted whether or not the bucketed put landed, and its failure neither
            // fails nor retries this publish, whose result the bucketed put alone decides.
            // (This crate keeps no logger; the bucketed result is what `dht_error` reports.)
            let _ = self.shared.node.put(&legacy);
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

    fn poll_device(&self, id: &str, keys: &Keys, unix: u64) {
        let window = record::window(unix);
        let get = |window: u64| {
            let (item, _) = self.shared.node.get(
                &keys.bucket_public(Role::Client, window),
                &keys.salt(Role::Client, window),
            );
            item.and_then(|item| Record::from_item(keys, Role::Client, window, &item))
        };
        let get_legacy = |window: u64| {
            let (item, _) = self
                .shared
                .node
                .get(&keys.public(Role::Client), &keys.salt(Role::Client, window));
            item.and_then(|item| Record::from_item(keys, Role::Client, window, &item))
        };
        // A record of the previous window is older than the seconds this window has run, so it
        // can be fresh only in this window's first CLIENT_FRESH_SECONDS; then both windows are
        // asked at once, so the look takes one lookup's time.
        let fresh_previous = unix % record::WINDOW_SECONDS <= record::CLIENT_FRESH_SECONDS;
        let previous = window.saturating_sub(1);
        let found = if fresh_previous {
            thread::scope(|scope| {
                let earlier = thread::Builder::new()
                    .name("internet play poll".into())
                    .spawn_scoped(scope, || get(previous));
                let current = get(window);
                match earlier {
                    Ok(earlier) => current.or_else(|| earlier.join().ok().flatten()),
                    Err(_) => current.or_else(|| get(previous)),
                }
            })
        } else {
            get(window)
        };
        // Legacy fallback, only when no bucketed record answered: a device not yet upgraded
        // still publishes under its static key. Without it the bucketed look above is the poll.
        let found = found.or_else(|| get_legacy(window)).or_else(|| {
            if fresh_previous {
                get_legacy(previous)
            } else {
                None
            }
        });
        let now = self.shared.node.now();
        let mut devices = self.shared.devices.lock().unwrap();
        let Some(state) = devices.iter_mut().find(|state| state.device.id == id) else {
            return;
        };
        state.polling = false;
        let Some(record) = found else { return };
        let fresh = unix.abs_diff(record.time) <= record::CLIENT_FRESH_SECONDS;
        if !fresh || record.peer_session != self.shared.session {
            return;
        }
        state.heard = Some(now);
        if state.answered == Some(record.session) {
            return;
        }
        let peer = Peer::of(state);
        drop(devices);
        // A punch may be starting this very path: one start per device session, so no two
        // tunnels ever seal under the same keys.
        let claim = (peer.tag, record.session);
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
