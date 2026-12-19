//! Host addition, invite reconciliation, removal, address pinning, certificate clearing,
//! renaming, network-change reset, and unit tests for [`super::manager::HostManager`].

use std::io;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use nightjar_policy::hosts::{
    CandidateSlot, EndpointSlot, HostReachState, filter_probe_plan_for_vpn, has_non_wan_candidate,
    is_wan_candidate, probe_plan_with_extras, punches_now,
};

use crate::http::{ServerInfo, certificate_sha256_der, pem_decode_certificate};
use crate::internet;

use super::manager::{HostManager, HostSnapshot, LinkAddOutcome, ManagedTuple};
use super::poll::{
    PollIpSuccess, compute_internet_path, is_site_local_host, parallel_poll_direct_cancellable,
    parse_internet_reply, poll_over_the_internet_cancellable,
};
use super::store::HostEntry;

/// Outcome of an ephemeral [`HostManager::poll_details`] check (Android `@VisibleForTesting pollComputer`).
#[derive(Clone, Debug)]
pub struct EphemeralPollOutcome {
    pub ok: bool,
    pub snapshot: HostSnapshot,
    pub should_clear_cert: bool,
}

pub(super) struct PollCommitOutcome {
    pub(super) winner: Option<PollIpSuccess>,
    pub(super) resolved_stun_remote: Option<EndpointSlot>,
    pub(super) needs_vpn_stun: bool,
    pub(super) internet_play_update: Option<Option<String>>,
    pub(super) another_certificate: bool,
    pub(super) unreachable_msg: Option<String>,
}

impl HostManager {
    pub(super) fn get_tuple(&self, uuid: &str) -> Option<Arc<Mutex<ManagedTuple>>> {
        self.inner
            .tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(uuid)
            .cloned()
    }

    /// The key a freshly answered host is stored under.
    ///
    /// Normally the server's own `<uniqueid>`. But two streaming hosts on one
    /// PC (Sunshine plus Rubylight, same address, different ports) can answer
    /// the same `<uniqueid>`, and keying by that alone merges them into one
    /// PC whose port and certificate flip between the two. When a known host
    /// already owns this `<uniqueid>` at one of the candidate's addresses on
    /// a different port, the newcomer is a sibling, not the same host, and is
    /// keyed `<uniqueid>#<port>` so list, pairing, app list and launch stay
    /// separate per host. A known host at a different address, or on the same
    /// port, is the same host rediscovered and keeps the plain key, so
    /// existing records and pinned certificates are untouched.
    fn host_key(&self, candidate: &HostEntry, win: &PollIpSuccess) -> String {
        let server_id = &win.info.unique_id;
        let port = win.candidate.port;
        let synthetic = format!("{server_id}#{port}");
        if self.get_snapshot(&synthetic).is_some()
            || self.inner.store.get_by_uuid(&synthetic).is_some()
        {
            return synthetic;
        }
        // The same PC can be spelled more than one way across the saved
        // record, the pin and a fresh discovery answer (`localhost` versus
        // `127.0.0.1`, a bracketed or zoned IPv6 literal, hostname case).
        // Compare spellings, not raw strings, or the collision below is
        // missed and the pinned guard in `finish_adding` hands back the
        // stale saved snapshot instead of the live host.
        fn same_address(a: &str, b: &str) -> bool {
            fn normalize(addr: &str) -> String {
                let addr = addr.trim().trim_start_matches('[').trim_end_matches(']');
                let addr = addr.split('%').next().unwrap_or(addr);
                let lower = addr.to_ascii_lowercase();
                let loopback = lower == "localhost"
                    || lower
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback());
                if loopback {
                    "localhost".to_owned()
                } else {
                    lower
                }
            }
            !a.is_empty() && normalize(a) == normalize(b)
        }
        let candidate_slots = candidate.slots();
        let mut addresses = vec![
            win.candidate.address.clone(),
            candidate.shared.address.clone(),
        ];
        addresses.extend(candidate.shared.other_addresses.iter().cloned());
        addresses.extend(
            [
                candidate_slots.local,
                candidate_slots.manual,
                candidate_slots.ipv6,
                candidate_slots.pinned,
            ]
            .into_iter()
            .flatten()
            .map(|ep| ep.address),
        );
        let at_candidate_address = |addr: &str| addresses.iter().any(|a| same_address(a, addr));
        // Known hosts live in two places: the in-memory tuples behind
        // `snapshots()` and the saved records in the store. A saved host that
        // has no tuple yet (fresh start, discovery before the first poll)
        // still owns its `<uniqueid>` at its saved address and port, and a
        // live answer on another port at that address is a sibling, not a
        // rediscovery. Checking only the tuples let the stale saved record
        // shadow the live host: the plain key was reused and the pinned
        // guard in `finish_adding` handed back the saved snapshot. When a
        // tuple does exist it is authoritative, so its store record is not
        // consulted again: a stale duplicate must not invent a collision
        // the live tuple no longer has. The snapshot's pinned endpoint is
        // part of the known host too: the pin can live in the meta store
        // without ever reaching `entry.pinned_endpoint`, and it is exactly
        // what the `finish_adding` guard compares against.
        let snapshots = self.snapshots();
        let tuple_ids: Vec<String> = snapshots
            .iter()
            .map(|snap| snap.entry.shared.unique_id.clone())
            .collect();
        // A tuple that is not online yet is a host being rediscovered, not
        // a second host: the same PC answering on a new port while its old
        // port is dead or its poll is still in flight must keep the plain
        // key and supersede the stale endpoint. Only a host known online
        // on another port, or a saved record with no tuple at all, proves
        // a second live host owns the plain key at that address.
        let known_entries = snapshots
            .into_iter()
            .filter(|snap| snap.state == HostReachState::Online)
            .map(|snap| (snap.entry, snap.active_endpoint, snap.pinned_endpoint))
            .chain(
                self.inner
                    .store
                    .all()
                    .into_iter()
                    .filter(|entry| !tuple_ids.contains(&entry.shared.unique_id))
                    .map(|entry| (entry, None, None)),
            );
        let collision = known_entries.into_iter().any(|(entry, active, pinned)| {
            if entry.shared.unique_id != *server_id {
                return false;
            }
            let slots = entry.slots();
            let known_at_other_port = [
                slots.local,
                slots.manual,
                slots.ipv6,
                slots.pinned,
                active,
                pinned,
            ]
            .into_iter()
            .flatten()
            .any(|ep| ep.port != port && at_candidate_address(&ep.address));
            let shared_at_other_port = entry.shared.http_port != 0
                && entry.shared.http_port != port
                && (at_candidate_address(&entry.shared.address)
                    || entry
                        .shared
                        .other_addresses
                        .iter()
                        .any(|addr| at_candidate_address(addr))
                    || entry
                        .shared
                        .pinned_address
                        .as_deref()
                        .is_some_and(&at_candidate_address));
            known_at_other_port || shared_at_other_port
        });
        if collision {
            synthetic
        } else {
            server_id.clone()
        }
    }

    /// Probes a user-entered/discovered candidate entry, verifies it, persists it, and begins polling.
    pub fn add_computer_blocking(&self, mut candidate: HostEntry) -> Option<HostSnapshot> {
        if !candidate.has_android_slots() {
            candidate.sync_slots_from_shared();
        }
        let slots = candidate.slots();
        let probes = probe_plan_with_extras(
            &slots,
            &candidate.shared.other_addresses,
            candidate.shared.http_port,
            true,
            None,
            0,
        );
        let direct = parallel_poll_direct_cancellable(
            &self.inner.pool,
            &probes,
            None,
            None,
            true,
            Some(&self.inner.shutdown_cancel),
        );
        let win = direct.winner?;
        let uuid = win.info.unique_id.clone();
        let key = self.host_key(&candidate, &win);

        let existing_cert = self
            .get_snapshot(&key)
            .and_then(|s| s.entry.server_certificate_der());
        if existing_cert.is_some() {
            let mut updated_cand = win.candidate.clone();
            updated_cand.https_port = win.info.https_port;
            let pinned_direct = parallel_poll_direct_cancellable(
                &self.inner.pool,
                &[updated_cand],
                Some(&uuid),
                existing_cert.as_deref(),
                true,
                Some(&self.inner.shutdown_cancel),
            );
            let pwin = pinned_direct.winner?;
            return Some(self.finish_adding(candidate, key, existing_cert, pwin));
        }
        Some(self.finish_adding(candidate, key, existing_cert, win))
    }

    /// Adds a PC for a pairing link, refusing if the responder claims a known UUID pinned to
    /// another certificate, while preserving an existing matching certificate and returning the snapshot.
    pub fn add_computer_for_link(
        &self,
        mut candidate: HostEntry,
        link_cert_sha256: [u8; 32],
    ) -> (LinkAddOutcome, Option<HostSnapshot>) {
        if !candidate.has_android_slots() {
            candidate.sync_slots_from_shared();
        }
        let slots = candidate.slots();
        let probes = probe_plan_with_extras(
            &slots,
            &candidate.shared.other_addresses,
            candidate.shared.http_port,
            true,
            None,
            0,
        );
        let direct = parallel_poll_direct_cancellable(
            &self.inner.pool,
            &probes,
            None,
            None,
            true,
            Some(&self.inner.shutdown_cancel),
        );
        let Some(win) = direct.winner else {
            return (LinkAddOutcome::Unreachable, None);
        };
        let uuid = win.info.unique_id.clone();
        let key = self.host_key(&candidate, &win);
        let existing_cert = self
            .get_snapshot(&key)
            .and_then(|s| s.entry.server_certificate_der());
        if let Some(ref pinned_der) = existing_cert
            && certificate_sha256_der(pinned_der) != link_cert_sha256
        {
            return (LinkAddOutcome::CertificateMismatch, None);
        }
        let final_win = if existing_cert.is_some() {
            let mut updated_cand = win.candidate.clone();
            updated_cand.https_port = win.info.https_port;
            let pinned_direct = parallel_poll_direct_cancellable(
                &self.inner.pool,
                &[updated_cand],
                Some(&uuid),
                existing_cert.as_deref(),
                true,
                Some(&self.inner.shutdown_cancel),
            );
            let Some(pwin) = pinned_direct.winner else {
                let outcome = if pinned_direct.another_certificate {
                    LinkAddOutcome::CertificateMismatch
                } else {
                    LinkAddOutcome::Unreachable
                };
                return (outcome, None);
            };
            pwin
        } else {
            win
        };
        let snap = self.finish_adding(candidate, key, existing_cert, final_win);
        (LinkAddOutcome::Added, Some(snap))
    }

    fn finish_adding(
        &self,
        mut candidate: HostEntry,
        key: String,
        existing_cert: Option<Vec<u8>>,
        win: PollIpSuccess,
    ) -> HostSnapshot {
        candidate.shared.unique_id = key.clone();
        candidate.set_server_certificate_der(existing_cert.as_deref());
        if win.should_clear_cert {
            candidate.shared.server_certificate = None;
            candidate.shared.internet_play = None;
        }
        let mut needs_vpn_stun = false;
        // Legacy STUN (direct here, or the VPN re-ask it flags) only while Play over the
        // internet is on, as in the poll path.
        if crate::internet::enabled()
            && candidate.remote_endpoint.is_none()
            && win.info.external_ip.is_none()
            && is_site_local_host(&win.candidate.address)
        {
            if self.inner.vpn_active.load(Ordering::Acquire) {
                needs_vpn_stun = true;
            } else if let Some(remote) = self.resolve_external_ipv4(win.info.external_port, None) {
                candidate.remote_endpoint = Some(remote);
            }
        }
        candidate.sync_shared_from_slots();
        let uuid = key;
        let mut taken_tunnel = None;
        let mut superseded = None;
        let snap = {
            let _rem_guard = self
                .inner
                .removal_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // A discovery can identify a pinned PC by another adapter. That response
            // says nothing about reachability at the address the user selected.
            if let Some(saved) = self.get_snapshot(&uuid)
                && saved.pinned_endpoint.as_ref().is_some_and(|pin| {
                    pin.address != win.candidate.address || pin.port != win.candidate.port
                })
            {
                return saved;
            }
            let mut snap = self.upsert_tuple(candidate);
            if let Some(arc) = self.get_tuple(&uuid) {
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                if t.removal_tombstone {
                    return snap;
                }
                // Invalidate a poll of the old address before publishing the new
                // snapshot. Cancel its sockets after dropping the tuple locks.
                superseded = t.active_cancel.take();
                t.poll_state.record_poll_success(self.now_ms());
                apply_server_info(
                    &mut t.snapshot,
                    &win.info,
                    win.candidate.port,
                    &win.candidate,
                    self.inner.vpn_active.load(Ordering::Acquire),
                );
                t.snapshot.state = HostReachState::Online;
                t.snapshot.another_certificate = false;
                t.snapshot.unreachable = None;
                t.snapshot.needs_vpn_stun =
                    needs_vpn_stun && t.snapshot.entry.remote_endpoint.is_none();
                if win.should_clear_cert {
                    t.snapshot.entry.shared.server_certificate = None;
                    t.snapshot.entry.shared.internet_play = None;
                    t.snapshot.paired = false;
                    taken_tunnel = internet::take(&uuid);
                } else {
                    t.snapshot.paired = win.info.paired;
                }
                if let Some(caps_json) = win.info.capabilities.to_versioned_json() {
                    let _ = self.inner.meta.save_capabilities(&uuid, &caps_json);
                    t.snapshot.capabilities_json = Some(caps_json);
                }
                let reply = parse_internet_reply(t.snapshot.entry.shared.internet_play.as_deref());
                t.snapshot.internet_path = compute_internet_path(
                    t.snapshot.active_endpoint.as_ref(),
                    t.snapshot.entry.local_endpoint.as_ref(),
                    t.snapshot.entry.manual_endpoint.as_ref(),
                    reply.as_ref(),
                );
                t.snapshot.entry.sync_shared_from_slots();
                let _ = self.inner.store.replace_entry(t.snapshot.entry.clone());
                snap = t.snapshot.clone();
            }
            snap
        };
        if let Some(poll) = superseded {
            poll.cancel();
        }
        internet::stop_taken(taken_tunnel);
        self.emit(&snap);
        snap
    }

    /// Saves a host redeemed via an invite link, refusing if another certificate is already pinned.
    pub fn add_invited_computer(
        &self,
        mut entry: HostEntry,
        internet_play_reply: &str,
    ) -> io::Result<bool> {
        let uuid = entry.shared.unique_id.clone();
        let incoming_der = entry.server_certificate_der();
        if let Some(existing_snap) = self.get_snapshot(&uuid)
            && let Some(existing_der) = existing_snap.entry.server_certificate_der()
            && incoming_der.as_deref() != Some(existing_der.as_slice())
        {
            return Ok(false);
        }
        let _rem_guard = self
            .inner
            .removal_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(saved) = self.inner.store.get_by_uuid(&uuid)
            && let Some(saved_der) = saved.server_certificate_der()
            && incoming_der.as_deref() != Some(saved_der.as_slice())
        {
            return Ok(false);
        }
        entry.shared.internet_play = Some(internet_play_reply.to_owned());
        entry.sync_shared_from_slots();
        self.inner.store.upsert(entry.clone())?;
        let snap = self.upsert_tuple(entry);
        self.emit(&snap);
        Ok(true)
    }

    /// Checks whether `link_fp_sha256` conflicts with an already-pinned host UUID.
    pub fn invite_claims_known_pc(&self, uuid: &str, link_fp_sha256: [u8; 32]) -> bool {
        let cert_der = self
            .get_snapshot(uuid)
            .and_then(|s| s.entry.server_certificate_der())
            .or_else(|| {
                self.inner
                    .store
                    .get_by_uuid(uuid)
                    .and_then(|e| e.server_certificate_der())
            });
        let existing_sha = cert_der.map(|der| certificate_sha256_der(&der));
        nightjar_policy::hosts::invite_claims_known_pc(existing_sha, link_fp_sha256)
    }

    /// Signals stop, cancels active poll sockets, marks tombstone, and deletes host from stores.
    pub fn remove_computer(&self, uuid: &str) -> io::Result<()> {
        let removed_tuple = {
            let mut tuples = self.inner.tuples.lock().unwrap_or_else(|e| e.into_inner());
            tuples.remove(uuid)
        };
        if let Some(arc) = removed_tuple {
            let (handle, cancel) = {
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                t.removal_tombstone = true;
                t.poll_state.removed = true;
                t.poll_signal.stop();
                (t.poll_thread.take(), t.active_cancel.take())
            };
            if let Some(c) = cancel {
                c.cancel();
            }
            self.inner.pool.clear();
            if let Some(h) = handle {
                let mut stopping = self
                    .inner
                    .stopping_threads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                stopping.retain(|existing| !existing.is_finished());
                stopping.push(h);
            }
        }
        let taken_tunnel = {
            let _rem_guard = self
                .inner
                .removal_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = self.inner.store.delete_by_uuid(uuid)?;
            let _ = self.inner.meta.forget(uuid)?;
            internet::take(uuid)
        };
        internet::stop_taken(taken_tunnel);
        Ok(())
    }

    fn mutate_live_tuple(
        &self,
        uuid: &str,
        f: impl FnOnce(&mut ManagedTuple) -> io::Result<()>,
    ) -> io::Result<()> {
        let snap = {
            let _rem_guard = self
                .inner
                .removal_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(arc) = self.get_tuple(uuid) {
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                if t.removal_tombstone {
                    return Ok(());
                }
                f(&mut t)?;
                Some(t.snapshot.clone())
            } else {
                None
            }
        };
        if let Some(snap) = snap {
            self.emit(&snap);
        }
        Ok(())
    }

    pub fn pin_address(&self, uuid: &str, endpoint: Option<EndpointSlot>) -> io::Result<()> {
        self.mutate_live_tuple(uuid, |t| {
            let _ = self.inner.meta.set_pinned(uuid, endpoint.clone())?;
            t.snapshot.pinned_endpoint = endpoint.clone();
            t.snapshot.entry.pinned_endpoint = endpoint.clone();
            t.snapshot.entry.shared.pinned_address = endpoint.as_ref().map(|e| e.address.clone());
            if let Some(ref ep) = endpoint {
                t.snapshot.active_endpoint = Some(ep.clone());
            }
            let _ = self.inner.store.replace_entry(t.snapshot.entry.clone());
            Ok(())
        })
    }

    pub fn forget_certificate(&self, uuid: &str) -> io::Result<()> {
        let (snap, taken_tunnel) = {
            let _rem_guard = self
                .inner
                .removal_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let snap = if let Some(arc) = self.get_tuple(uuid) {
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                if t.removal_tombstone {
                    return Ok(());
                }
                t.snapshot.entry.shared.server_certificate = None;
                t.snapshot.entry.shared.internet_play = None;
                t.snapshot.paired = false;
                Some(t.snapshot.clone())
            } else {
                None
            };
            if let Some(mut saved) = self.inner.store.get_by_uuid(uuid)
                && (saved.shared.server_certificate.take().is_some()
                    | saved.shared.internet_play.take().is_some())
            {
                let _ = self.inner.store.replace_entry(saved)?;
            }
            (snap, internet::take(uuid))
        };
        if let Some(snap) = snap {
            self.emit(&snap);
        }
        internet::stop_taken(taken_tunnel);
        self.inner.pool.clear();
        Ok(())
    }

    /// Updates a host's STUN-resolved remote endpoint and clears `needs_vpn_stun`.
    pub fn set_remote_endpoint(&self, uuid: &str, remote: Option<EndpointSlot>) -> io::Result<()> {
        self.mutate_live_tuple(uuid, |t| {
            t.snapshot.entry.remote_endpoint = remote;
            t.snapshot.needs_vpn_stun = false;
            t.snapshot.entry.sync_shared_from_slots();
            let _ = self.inner.store.replace_entry(t.snapshot.entry.clone())?;
            Ok(())
        })
    }

    /// Resets a single host's reachability state to [`HostReachState::Unknown`].
    pub fn invalidate_state(&self, uuid: &str) {
        let Some(arc) = self.get_tuple(uuid) else {
            return;
        };
        let (net_lock, cancel) = {
            let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
            (Arc::clone(&t.network_lock), t.active_cancel.take())
        };
        if let Some(c) = cancel {
            c.cancel();
        }
        let _net_guard = net_lock.lock().unwrap_or_else(|e| e.into_inner());
        let snap = {
            let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
            if t.removal_tombstone {
                return;
            }
            t.poll_state.has_polled_successfully = false;
            t.snapshot.state = HostReachState::Unknown;
            t.snapshot.server_info = None;
            t.snapshot.clone()
        };
        self.emit(&snap);
    }

    /// Imports or clears stored `internet_play` JSON for `uuid` (e.g. legacy Android migration).
    pub fn import_internet_play(&self, uuid: &str, reply_json: Option<&str>) -> io::Result<()> {
        let _rem_guard = self
            .inner
            .removal_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(arc) = self.get_tuple(uuid) {
            let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
            if t.removal_tombstone {
                return Ok(());
            }
            if t.snapshot.entry.shared.internet_play.as_deref() != reply_json {
                t.snapshot.entry.shared.internet_play = reply_json.map(ToOwned::to_owned);
                let _ = self.inner.store.replace_entry(t.snapshot.entry.clone())?;
            }
        }
        if let Some(mut saved) = self.inner.store.get_by_uuid(uuid)
            && saved.shared.internet_play.as_deref() != reply_json
        {
            saved.shared.internet_play = reply_json.map(ToOwned::to_owned);
            self.inner.store.replace_entry(saved)?;
        }
        Ok(())
    }

    /// Updates a host's pinned PEM certificate in both memory and `hosts.json`.
    pub fn set_server_certificate_pem(&self, uuid: &str, pem: Option<&str>) -> io::Result<()> {
        let der = pem
            .map(pem_decode_certificate)
            .transpose()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        self.mutate_live_tuple(uuid, |t| {
            t.poll_state.has_polled_successfully = false;
            t.snapshot.entry.set_server_certificate_der(der.as_deref());
            t.snapshot.paired = der.is_some();
            let _ = self.inner.store.replace_entry(t.snapshot.entry.clone());
            Ok(())
        })?;
        self.inner.pool.clear();
        Ok(())
    }

    pub fn rename_computer(&self, uuid: &str, alias: Option<&str>) -> io::Result<()> {
        let normalized = nightjar_policy::hosts::HostNames::normalize_alias(alias, None);
        self.mutate_live_tuple(uuid, |t| {
            let _ = self.inner.meta.set_alias(uuid, alias)?;
            t.snapshot.alias = normalized.clone();
            t.snapshot.entry.shared.alias = normalized;
            let _ = self.inner.store.replace_entry(t.snapshot.entry.clone());
            Ok(())
        })
    }

    /// Clears pooled clients and internet tunnels after an OS network transition, skipping any
    /// host that already succeeded polling at or after `at_ms`.
    pub fn reset_network_state(&self, available: bool, at_ms: u64) {
        struct ResetGuard<'a>(&'a std::sync::atomic::AtomicUsize);
        impl Drop for ResetGuard<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::AcqRel);
            }
        }
        self.inner.resetting_network.fetch_add(1, Ordering::AcqRel);
        let _reset_guard = ResetGuard(&self.inner.resetting_network);
        self.inner.network_epoch.fetch_add(1, Ordering::AcqRel);
        self.inner.pool.clear();
        let arcs: Vec<_> = self
            .inner
            .tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        // Cancel all in-flight polls upfront so per-host `network_lock` waits do not stall.
        for arc in &arcs {
            if let Some(c) = arc
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .active_cancel
                .take()
            {
                c.cancel();
            }
        }
        for arc in arcs {
            let net_lock = Arc::clone(&arc.lock().unwrap_or_else(|e| e.into_inner()).network_lock);
            let _net_guard = net_lock.lock().unwrap_or_else(|e| e.into_inner());
            let (snap, taken_tunnel) = {
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                if t.removal_tombstone {
                    continue;
                }
                let uuid = t.snapshot.entry.shared.unique_id.clone();
                if t.poll_state.has_polled_successfully
                    && t.poll_state.last_successful_poll_ms >= at_ms
                {
                    (None, None)
                } else {
                    self.inner.network_epoch.fetch_add(1, Ordering::AcqRel);
                    t.poll_state.has_polled_successfully = false;
                    t.snapshot.state = if available {
                        HostReachState::Unknown
                    } else {
                        HostReachState::Offline
                    };
                    t.snapshot.server_info = None;
                    let taken = internet::take(&uuid);
                    (Some(t.snapshot.clone()), taken)
                }
            };
            drop(_net_guard);
            internet::stop_taken(taken_tunnel);
            if let Some(snap) = snap {
                self.emit(&snap);
            }
        }
    }

    /// Polls an ad-hoc `candidate` through the manager's pool and internet-play fallback without
    /// mutating tracked tuples (backing Android `@VisibleForTesting pollComputer`).
    pub fn poll_details(
        &self,
        mut candidate: HostEntry,
        initial_state: HostReachState,
        active_endpoint: Option<EndpointSlot>,
    ) -> EphemeralPollOutcome {
        if !candidate.has_android_slots() {
            candidate.sync_slots_from_shared();
        }
        let uuid = candidate.shared.unique_id.clone();
        if candidate.shared.internet_play.is_none() && !uuid.is_empty() {
            candidate.shared.internet_play = self
                .get_snapshot(&uuid)
                .and_then(|s| s.entry.shared.internet_play);
        }
        let cert_der = candidate.server_certificate_der();
        let slots = candidate.slots();
        let active_port = active_endpoint.as_ref().map(|e| e.port);
        let active_online_address = (initial_state == HostReachState::Online)
            .then(|| active_endpoint.as_ref().map(|e| e.address.as_str()))
            .flatten();
        let vpn_active = self.inner.vpn_active.load(Ordering::Acquire);
        let probes = filter_probe_plan_for_vpn(
            probe_plan_with_extras(
                &slots,
                &candidate.shared.other_addresses,
                candidate.shared.http_port,
                initial_state == HostReachState::Online,
                active_port,
                candidate.shared.https_port,
            ),
            vpn_active,
            active_online_address,
        );
        let has_non_wan = has_non_wan_candidate(&probes);
        let expected_uuid = (!uuid.is_empty()).then_some(uuid.as_str());
        let likely_online = initial_state == HostReachState::Online;
        let direct = parallel_poll_direct_cancellable(
            &self.inner.pool,
            &probes,
            expected_uuid,
            cert_der.as_deref(),
            likely_online,
            Some(&self.inner.shutdown_cancel),
        );
        let mut winner = direct.winner;
        let mut unreachable_msg = None;
        let mut internet_another_cert = false;

        if winner.is_none()
            && slots.pinned.is_none()
            && crate::internet::enabled()
            && (!has_non_wan || (!vpn_active && !self.inner.vpn_active.load(Ordering::Acquire)))
            && let Some(reply_json) = candidate.shared.internet_play.as_deref()
        {
            let active_is_tunnel = active_endpoint
                .as_ref()
                .is_some_and(|e| nightjar_policy::hosts::is_tunnel_address(&e.address));
            let allow_punch = punches_now(
                slots.local.is_some(),
                initial_state == HostReachState::Offline,
                active_is_tunnel,
            );
            match poll_over_the_internet_cancellable(
                &self.inner.pool,
                &uuid,
                reply_json,
                expected_uuid,
                cert_der.as_deref(),
                &probes,
                direct.tried,
                likely_online,
                allow_punch,
                Some(&self.inner.shutdown_cancel),
            ) {
                Ok((_, win)) => winner = Some(win),
                Err(fail) => {
                    internet_another_cert = fail.another_certificate;
                    unreachable_msg = Some(fail.reason);
                }
            }
        }

        let reply = parse_internet_reply(candidate.shared.internet_play.as_deref());
        let pinned_endpoint = candidate.pinned_endpoint.clone();
        let alias = candidate.shared.alias.clone();
        let mut snap = HostSnapshot {
            paired: candidate.shared.server_certificate.is_some(),
            entry: candidate,
            state: initial_state,
            active_endpoint,
            another_certificate: false,
            running_game_id: 0,
            running_game_uuid: None,
            external_port: 0,
            unreachable: None,
            capabilities_json: None,
            alias,
            pinned_endpoint,
            internet_path: None,
            needs_vpn_stun: false,
            server_info: None,
        };
        if let Some(win) = winner {
            apply_server_info(
                &mut snap,
                &win.info,
                win.candidate.port,
                &win.candidate,
                vpn_active || self.inner.vpn_active.load(Ordering::Acquire),
            );
            snap.state = HostReachState::Online;
            snap.paired = win.info.paired && !win.should_clear_cert;
            if win.should_clear_cert {
                snap.entry.shared.server_certificate = None;
                snap.entry.shared.internet_play = None;
            }
            snap.capabilities_json = win.info.capabilities.to_versioned_json();
            snap.internet_path = compute_internet_path(
                snap.active_endpoint.as_ref(),
                snap.entry.local_endpoint.as_ref(),
                snap.entry.manual_endpoint.as_ref(),
                reply.as_ref(),
            );
            EphemeralPollOutcome {
                ok: true,
                snapshot: snap,
                should_clear_cert: win.should_clear_cert,
            }
        } else {
            snap.another_certificate = direct.another_certificate || internet_another_cert;
            snap.unreachable = unreachable_msg;
            EphemeralPollOutcome {
                ok: false,
                snapshot: snap,
                should_clear_cert: false,
            }
        }
    }
}

pub(super) fn apply_server_info(
    snap: &mut HostSnapshot,
    info: &ServerInfo,
    answered_port: u16,
    candidate: &nightjar_policy::hosts::ProbeCandidate,
    vpn_active: bool,
) {
    if snap.entry.shared.unique_id.is_empty() {
        snap.entry.shared.unique_id.clone_from(&info.unique_id);
    }
    if !info.hostname.is_empty() && info.hostname != "UNKNOWN" {
        snap.entry.shared.name = info.hostname.clone();
    }
    nightjar_policy::wol::remember_mac(&mut snap.entry.shared.mac, info.mac_address.as_deref());
    if info.https_port != 0 {
        snap.entry.shared.https_port = info.https_port;
    }
    snap.external_port = info.external_port;
    snap.running_game_id = info.current_game;
    snap.running_game_uuid = info.current_game_uuid.clone();
    snap.active_endpoint = Some(EndpointSlot {
        address: candidate.address.clone(),
        port: answered_port,
    });
    // LocalIP can name a different adapter. A successful LAN probe is better
    // evidence, and a reply via another path must not lose the old LAN address.
    if candidate.slot != CandidateSlot::Local
        && let Some(ref local_ip) = info.local_ip
        && !local_ip.is_empty()
        && !local_ip.starts_with("127.")
        && !(vpn_active && is_wan_candidate(candidate) && snap.entry.local_endpoint.is_none())
    {
        replace_slot_keeping_other(
            &mut snap.entry.local_endpoint,
            EndpointSlot::new(local_ip, answered_port),
            &mut snap.entry.shared.other_addresses,
        );
    }
    if let Some(ref external_ip) = info.external_ip
        && !external_ip.is_empty()
    {
        let ext_port = if info.external_port != 0 {
            info.external_port
        } else {
            answered_port
        };
        snap.entry.remote_endpoint = EndpointSlot::new(external_ip, ext_port);
    }
    snap.server_info = Some(info.clone());
}

fn replace_slot_keeping_other(
    dst: &mut Option<EndpointSlot>,
    src: Option<EndpointSlot>,
    others: &mut Vec<String>,
) {
    if let Some(next) = src
        && let Some(prev) = dst.replace(next)
        && dst.as_ref().is_some_and(|n| n.address != prev.address)
        && !others.contains(&prev.address)
    {
        others.push(prev.address);
    }
}

pub(super) fn merge_entry_in_memory(dst: &mut HostEntry, src: HostEntry) {
    if !src.shared.name.is_empty() {
        dst.shared.name = src.shared.name;
    }
    nightjar_policy::wol::remember_mac(&mut dst.shared.mac, src.shared.mac.as_deref());
    replace_slot_keeping_other(
        &mut dst.local_endpoint,
        src.local_endpoint,
        &mut dst.shared.other_addresses,
    );
    replace_slot_keeping_other(
        &mut dst.manual_endpoint,
        src.manual_endpoint,
        &mut dst.shared.other_addresses,
    );
    if src.ipv6_endpoint.is_some() {
        dst.ipv6_endpoint = src.ipv6_endpoint;
    }
    replace_slot_keeping_other(
        &mut dst.remote_endpoint,
        src.remote_endpoint,
        &mut dst.shared.other_addresses,
    );
    for addr in src.shared.other_addresses {
        if !addr.is_empty() && !dst.shared.other_addresses.contains(&addr) {
            dst.shared.other_addresses.push(addr);
        }
    }
    if src.pinned_endpoint.is_some() {
        dst.pinned_endpoint = src.pinned_endpoint;
    }
    if src.shared.server_certificate.is_some() {
        dst.shared.server_certificate = src.shared.server_certificate;
    }
    if src.shared.internet_play.is_some() {
        dst.shared.internet_play = src.shared.internet_play;
    }
    dst.sync_shared_from_slots();
}

impl HostManager {
    /// Commits a poll outcome into `t`. Returns `(changed, stop_internet)` so the caller can
    /// detach via `internet::take(uuid)` under lock and defer `internet::stop_taken` +
    /// `pool.clear()` until all locks are released.
    pub(super) fn commit_poll_outcome(
        &self,
        t: &mut ManagedTuple,
        uuid: &str,
        now_ms: u64,
        initial_state: HostReachState,
        mut outcome: PollCommitOutcome,
    ) -> (bool, bool) {
        // Safety net for the plain-key host above: an answer that arrived
        // on a sibling's port belongs to the sibling record, never to this
        // one, even if it slipped past the poll identity check (own port
        // unknown, or already polluted by an earlier sibling answer).
        if !uuid.contains('#')
            && let Some(win) = &outcome.winner
        {
            let sibling_key = format!("{uuid}#{}", win.candidate.port);
            if self.get_snapshot(&sibling_key).is_some()
                || self.inner.store.get_by_uuid(&sibling_key).is_some()
            {
                outcome.winner = None;
                outcome.another_certificate = true;
            }
        }
        match outcome.winner {
            Some(win) => {
                t.poll_state.record_poll_success(now_ms);
                let prev = t.snapshot.clone();
                apply_server_info(
                    &mut t.snapshot,
                    &win.info,
                    win.candidate.port,
                    &win.candidate,
                    self.inner.vpn_active.load(Ordering::Acquire),
                );
                t.snapshot.state = HostReachState::Online;
                t.snapshot.another_certificate = false;
                t.snapshot.unreachable = None;
                t.snapshot.needs_vpn_stun = outcome.needs_vpn_stun;
                let stop_internet = if win.should_clear_cert {
                    t.snapshot.entry.shared.server_certificate = None;
                    t.snapshot.entry.shared.internet_play = None;
                    t.snapshot.paired = false;
                    true
                } else {
                    t.snapshot.paired = win.info.paired;
                    false
                };
                if let Some(remote) = outcome.resolved_stun_remote {
                    t.snapshot.entry.remote_endpoint = Some(remote);
                    t.snapshot.needs_vpn_stun = false;
                }
                if !win.should_clear_cert
                    && let Some(ref raw_update) = outcome.internet_play_update
                {
                    t.snapshot.entry.shared.internet_play = raw_update.clone();
                    t.last_internet_read_ms = Some(now_ms);
                }
                if let Some(caps_json) = win.info.capabilities.to_versioned_json() {
                    let _ = self.inner.meta.save_capabilities(uuid, &caps_json);
                    t.snapshot.capabilities_json = Some(caps_json);
                }
                let reply = parse_internet_reply(t.snapshot.entry.shared.internet_play.as_deref());
                t.snapshot.internet_path = compute_internet_path(
                    t.snapshot.active_endpoint.as_ref(),
                    t.snapshot.entry.local_endpoint.as_ref(),
                    t.snapshot.entry.manual_endpoint.as_ref(),
                    reply.as_ref(),
                );
                t.snapshot.entry.sync_shared_from_slots();
                let _ = self.inner.store.replace_entry(t.snapshot.entry.clone());
                (t.snapshot != prev, stop_internet)
            }
            None => {
                let offline_now = t
                    .poll_state
                    .record_poll_failure(initial_state == HostReachState::Unknown);
                let prev_state = t.snapshot.state;
                let prev_cert_flag = t.snapshot.another_certificate;
                let prev_unreach = t.snapshot.unreachable.clone();
                let prev_path = t.snapshot.internet_path.clone();
                let prev_vpn_stun = t.snapshot.needs_vpn_stun;
                if offline_now {
                    t.snapshot.state = HostReachState::Offline;
                }
                t.snapshot.server_info = None;
                t.snapshot.another_certificate = outcome.another_certificate;
                t.snapshot.internet_path = None;
                t.snapshot.needs_vpn_stun = false;
                if let Some(msg) = outcome.unreachable_msg {
                    t.snapshot.unreachable = Some(msg);
                }
                let changed = t.snapshot.state != prev_state
                    || t.snapshot.another_certificate != prev_cert_flag
                    || t.snapshot.unreachable != prev_unreach
                    || t.snapshot.internet_path != prev_path
                    || t.snapshot.needs_vpn_stun != prev_vpn_stun;
                (changed, false)
            }
        }
    }
}
