//! The relay's DHT work: publishing its record for each listed device, and looking for the
//! records of devices that want a wake. Both run on threads of their own, so a slow DHT never
//! holds the relay's loop.

use super::*;
use crate::directory::SPARE;

/// A connected wake path silent for longer than this is treated as unhealthy (requesters send
/// keepalives every 10 s), allowing DHT polling and record replacement without waiting for
/// the full `PATH_IDLE` timeout.
const PATH_HEALTHY_FOR: Millis = 25_000;

fn path_is_healthy(path: &Path, now: Millis) -> bool {
    matches!(path.puncher.state(), punch::State::Connected(_))
        && now.saturating_sub(path.heard) <= PATH_HEALTHY_FOR
}

impl WakeRelayPeer {
    pub(super) fn serve_devices(&self) {
        let public = self.shared.status.lock().unwrap().public.clone();
        let now = self.shared.node.now();
        let unix = self.shared.node.unix();
        let window = record::window(unix);
        let connected: Vec<[u8; 8]> = self
            .shared
            .paths
            .lock()
            .unwrap()
            .active
            .iter()
            .filter(|(_, path)| path_is_healthy(path, now))
            .map(|(tag, _)| *tag)
            .collect();
        let mut devices = self.shared.devices.lock().unwrap();
        // A device looks in this window and the last one. Without a record there it cannot find
        // this relay, so that comes before any look for a device; a renewal can wait for those.
        let first = devices.iter().any(|state| {
            let published = state.published.as_ref();
            published.is_none_or(|(at_window, ..)| at_window + 1 < window)
        });
        let publish: Vec<([u8; 8], Keys)> = devices
            .iter()
            .filter(|state| {
                !public.is_empty()
                    && state.publish_retry_at.is_none_or(|at| now >= at)
                    && state
                        .published
                        .as_ref()
                        .is_none_or(|(at_window, at, endpoints)| {
                            *at_window != window
                                || now.saturating_sub(*at) > PUBLISH_EVERY
                                || *endpoints != public
                        })
            })
            .map(|state| (state.tag, state.keys.clone()))
            .collect();
        let busy = devices.iter().filter(|state| state.polling).count();
        // A request names this relay's session, which the device learns from the relay's
        // record: that one goes out first.
        let mut due: Vec<usize> = (0..devices.len())
            .filter(|&index| {
                let state = &devices[index];
                !state.polling
                    && (public.is_empty()
                        || state.published.is_some()
                        || state.publish_retry_at.is_some()
                        || state.last_poll.is_some())
                    && !connected.contains(&state.tag)
                    && state
                        .last_poll
                        .is_none_or(|at| now.saturating_sub(at) >= POLL_EVERY)
            })
            .collect();
        due.sort_by_key(|&index| devices[index].last_poll);
        let mut poll = Vec::new();
        for index in due {
            if poll.len() + busy >= MAX_POLLS {
                break;
            }
            let queries = self.lookups_allowed(&devices[index].keys, unix, first);
            if queries.is_empty() {
                continue;
            }
            devices[index].last_poll = Some(now);
            devices[index].polling = true;
            poll.push((devices[index].tag, devices[index].keys.clone(), queries));
        }
        let published = devices
            .iter()
            .filter(|state| state.published.is_some())
            .count();
        drop(devices);
        self.shared.status.lock().unwrap().published = published;
        // Without a bootstrap there is no DHT: a relay on a test's loopback answers punches only.
        if self.shared.config.bootstrap.is_empty() {
            for (tag, ..) in poll {
                self.done_polling(tag);
            }
            return;
        }
        for (tag, keys, queries) in poll {
            let polling = self.clone();
            let spawned = thread::Builder::new()
                .name("wake relay poll".into())
                .spawn(move || polling.poll_device(tag, &keys, unix, &queries));
            if spawned.is_err() {
                self.done_polling(tag);
            }
        }
        if !publish.is_empty() && !self.shared.publishing.swap(true, Ordering::AcqRel) {
            let publishing = self.clone();
            let spawned = thread::Builder::new()
                .name("wake relay publish".into())
                .spawn(move || {
                    publishing.publish(publish, first);
                    publishing.shared.publishing.store(false, Ordering::Release);
                });
            if spawned.is_err() {
                self.shared.publishing.store(false, Ordering::Release);
            }
        }
    }

    fn done_polling(&self, tag: [u8; 8]) {
        let mut devices = self.shared.devices.lock().unwrap();
        if let Some(state) = devices.iter_mut().find(|state| state.tag == tag) {
            state.polling = false;
        }
    }

    /// Where a device's request may be now, as far as the DHT may be asked for it: the current
    /// window, and the previous one while a request in it is still fresh.
    fn lookups_allowed(&self, keys: &Keys, unix: u64, first: bool) -> Vec<(u64, crate::dht::Id)> {
        let mut queries = keys.lookup_targets(Role::WakeRequester, unix, true);
        let targets: Vec<crate::dht::Id> = queries.iter().map(|&(_, target)| target).collect();
        let spare = if first { SPARE } else { 0 };
        if !self.shared.node.may_ask(&targets, spare) {
            queries.retain(|&(_, target)| self.shared.node.may_ask(&[target], spare));
        }
        queries
    }

    fn publish(&self, due: Vec<([u8; 8], Keys)>, first: bool) {
        let spare = if first { 0 } else { SPARE };
        let mut failed = false;
        for (tag, keys) in due {
            let node = &self.shared.node;
            let target = |unix| keys.target(Role::WakeRelay, record::window(unix));
            while !self.stopped() && !node.may_ask(&[target(node.unix())], spare) {
                thread::sleep(node.wait(200));
            }
            let (public, nat) = {
                let status = self.shared.status.lock().unwrap();
                (status.public.clone(), status.nat)
            };
            if self.stopped() || public.is_empty() {
                return;
            }
            let devices = self.shared.devices.lock().unwrap();
            if !devices.iter().any(|state| state.tag == tag) {
                continue;
            }
            drop(devices);
            let unix = node.unix();
            let window = record::window(unix);
            let record = Record {
                role: Role::WakeRelay,
                time: unix,
                session: self.shared.session,
                peer_session: [0; 16],
                nat,
                endpoints: public.clone(),
                ports: None,
            };
            let value = record.stored_value(&keys, crate::crypto::random());
            let confirmed = node.put(&target(unix), &value);
            let now = node.now();
            let mut devices = self.shared.devices.lock().unwrap();
            if let Some(state) = devices.iter_mut().find(|state| state.tag == tag) {
                if confirmed > 0 {
                    state.published = Some((window, now, public.clone()));
                    state.publish_retry_at = None;
                } else {
                    state.publish_retry_at = Some(now + PUBLISH_RETRY);
                    failed = true;
                }
            }
        }
        self.shared.status.lock().unwrap().dht_error = failed.then(|| {
            "no DHT node stored the relay's record: UDP to the internet may be blocked".to_owned()
        });
    }

    /// Looks for a device's request record; a fresh one naming this relay's session starts
    /// punching toward the device.
    fn poll_device(&self, tag: [u8; 8], keys: &Keys, unix: u64, queries: &[(u64, crate::dht::Id)]) {
        let targets: Vec<crate::dht::Id> = queries.iter().map(|&(_, target)| target).collect();
        let is_fresh_match = |record: &Record| {
            unix.abs_diff(record.time) <= record::CLIENT_FRESH_SECONDS
                && record.peer_session == self.shared.session
        };
        let found = self
            .shared
            .node
            .get_concurrent(
                &targets,
                None,
                |index, values| {
                    let expected_window = queries[index].0;
                    values
                        .iter()
                        .filter_map(|v| {
                            Record::from_value(keys, Role::WakeRequester, expected_window, v)
                        })
                        .filter(is_fresh_match)
                        .max_by_key(|record| record.time)
                },
                |_, record| is_fresh_match(record),
            )
            .into_iter()
            .flatten()
            .max_by_key(|record| record.time);
        self.done_polling(tag);
        let Some(record) = found else { return };
        self.apply_polled_record(tag, &record);
    }

    pub(super) fn apply_polled_record(&self, tag: [u8; 8], record: &Record) {
        self.apply_polled_record_at(tag, record, self.shared.node.now());
    }

    pub(super) fn apply_polled_record_at(&self, tag: [u8; 8], record: &Record, now: Millis) {
        let candidates = punch::candidates(&record.endpoints, record.nat);
        let mut paths = self.shared.paths.lock().unwrap();
        if paths.is_ended(tag, record.session, now) {
            return;
        }
        let mut devices = self.shared.devices.lock().unwrap();
        let Some(state) = devices.iter_mut().find(|state| state.tag == tag) else {
            return;
        };
        if state.answered == Some(record.session) {
            return;
        }
        match paths.active.get_mut(&tag) {
            Some(path) if path.session == record.session => {
                state.answered = Some(record.session);
                path.puncher.add(&candidates);
            }
            Some(path) if path_is_healthy(path, now) || record.time < path.time => {}
            _ => {
                state.answered = Some(record.session);
                let keys = state.keys.path(&self.shared.session, &record.session);
                let first = self.first_seq();
                let mut path = Path::new(state, keys, record.session, record.time, first, now);
                path.puncher = Puncher::new(candidates, now);
                paths.replace(tag, path, now);
            }
        }
    }
}
