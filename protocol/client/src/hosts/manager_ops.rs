//! Host addition, invite reconciliation, removal, address pinning, certificate clearing,
//! renaming, network-change reset, and unit tests for [`super::manager::HostManager`].

use std::io;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nightjar_policy::hosts::{
    CandidateSlot, EndpointSlot, HostReachState, Whereabouts, filter_probe_plan_for_vpn,
    has_non_wan_candidate, is_tunnel_address, is_wan_candidate, path_plan, poll::is_wan_address,
    probe_plan_with_host_vpn,
};

use crate::http::{HostStatus, certificate_sha256_der};
use crate::internet;

use super::beside;
use super::manager::{HostManager, HostSnapshot, LinkAddOutcome, ManagedTuple};
use super::poll::{
    PollIpSuccess, compute_internet_path, is_site_local_host, parallel_poll_direct_cancellable,
    parse_internet_reply, poll_over_the_internet_cancellable,
};
use super::store::HostEntry;

const PAIRING_TARGET_CHANGED: &str = "The selected PC changed during pairing. Try again.";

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

    /// Probes a user-entered/discovered candidate entry, verifies it, persists it, and begins polling.
    pub fn add_computer_blocking(&self, candidate: HostEntry) -> Option<HostSnapshot> {
        self.add_computer(candidate, None, false).ok()
    }

    /// Like [`Self::add_computer_blocking`] for an address somebody typed, who has to know whether
    /// nothing answered or a saved PC cannot be matched with the answer.
    pub fn add_typed_computer(&self, candidate: HostEntry) -> Result<HostSnapshot, LinkAddOutcome> {
        self.add_computer(candidate, None, false)
    }

    /// [`Self::add_typed_computer`] for an address typed without a port: a Rubylight that shares
    /// the PC with another host is added too, or in its place when nothing else answers.
    pub fn add_typed_computer_beside(
        &self,
        candidate: HostEntry,
    ) -> Result<HostSnapshot, LinkAddOutcome> {
        self.add_beside(candidate, &beside::PORTS, beside::PATIENCE)
    }

    pub(super) fn add_beside(
        &self,
        candidate: HostEntry,
        ports: &[u16],
        patience: Duration,
    ) -> Result<HostSnapshot, LinkAddOutcome> {
        let address = candidate
            .manual_endpoint
            .as_ref()
            .map_or(&candidate.shared.address, |slot| &slot.address)
            .clone();
        let answers = beside::ask(
            &self.inner.pool,
            &address,
            ports,
            Some(&self.inner.shutdown_cancel),
        );
        let usual = self.add_typed_computer(candidate.clone());
        let until = Instant::now() + patience;
        let at = move |port| {
            let mut side = candidate.clone();
            side.shared.http_port = port;
            if let Some(slot) = side.manual_endpoint.as_mut() {
                slot.port = port;
            }
            side
        };
        let left = move || until.saturating_duration_since(Instant::now());
        let result = match usual {
            // What that port says is the answer, a saved PC that does not match included.
            Err(LinkAddOutcome::Unreachable) => match answers.recv_timeout(left()) {
                Ok(port) => self.add_typed_computer(at(port)),
                Err(_) => Err(LinkAddOutcome::Unreachable),
            },
            other => other,
        };
        // The answer goes back now; a second PC follows as if discovery had found it.
        let manager = Arc::downgrade(&self.inner);
        std::thread::spawn(move || {
            while let Ok(port) = answers.recv_timeout(left()) {
                let Some(inner) = manager.upgrade() else {
                    break;
                };
                HostManager { inner }.discover_computer(at(port));
            }
        });
        result
    }

    /// Like [`Self::add_computer_blocking`] for an announcement on the network. A PC with two
    /// adapters announces both, in any order: while it answers on one, the other is only kept
    /// for the polls that find the first one gone.
    pub fn discover_computer(&self, candidate: HostEntry) -> Option<HostSnapshot> {
        self.add_computer(candidate, None, true).ok()
    }

    /// Adds a PC for a pairing link without overriding a different pinned certificate.
    pub fn add_computer_for_link(
        &self,
        candidate: HostEntry,
        link_cert_sha256: [u8; 32],
    ) -> (LinkAddOutcome, Option<HostSnapshot>) {
        match self.add_computer(candidate, Some(link_cert_sha256), false) {
            Ok(snap) => (LinkAddOutcome::Added, Some(snap)),
            Err(outcome) => (outcome, None),
        }
    }

    fn add_computer(
        &self,
        mut candidate: HostEntry,
        link_cert_sha256: Option<[u8; 32]>,
        announced: bool,
    ) -> Result<HostSnapshot, LinkAddOutcome> {
        let began = self.now_ms();
        let (_discovery, generation) = self
            .inner
            .removal_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin();
        if !candidate.has_android_slots() {
            candidate.sync_slots_from_shared();
        }
        let slots = candidate.slots();
        let probes = probe_plan_with_host_vpn(
            &slots,
            &candidate.shared.other_addresses,
            &candidate.shared.host_vpn_addresses,
            candidate.shared.http_port,
            true,
            None,
            0,
        );
        // An address-only discovery has no expected ID. A supplied registry key
        // must still match its original server, including after a JNI round trip.
        let known = self.get_snapshot(&candidate.shared.unique_id);
        let expected = known
            .as_ref()
            .map_or_else(|| candidate.server_id(), |s| s.entry.server_id());
        let direct = parallel_poll_direct_cancellable(
            &self.inner.pool,
            &probes,
            (!expected.is_empty()).then_some(expected),
            None,
            true,
            Some(&self.inner.shutdown_cancel),
        );
        let discovery = direct.winner.ok_or(LinkAddOutcome::Unreachable)?;
        let id = &discovery.info.unique_id;
        let sibling = format!("{id}#{}", discovery.candidate.port);
        let mut services = {
            let guard = self
                .inner
                .removal_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.check(id, generation)?;
            self.load_services(id)?;
            self.services(id, &discovery.candidate)?
        };
        // A discovery contributes addresses only. Credentials and pins belong
        // to the selected record, never to another discovery candidate.
        candidate.shared.internet_play = None;
        candidate.shared.server_certificate = None;
        candidate.pinned_endpoint = None;
        candidate.sync_shared_from_slots();
        let mut taken_tunnel = None;
        let mut superseded = None;
        let snap = loop {
            let (uuid, win) =
                self.resolve_service(&services, &discovery, link_cert_sha256, &sibling)?;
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
                } else if let Some(remote) =
                    self.resolve_external_ipv4(win.info.external_port, None)
                {
                    candidate.remote_endpoint = Some(remote);
                }
            }
            let guard = self
                .inner
                .removal_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.check(id, generation)?;
            // Concurrent adds may both have started with an empty registry.
            // Re-evaluate the relevant services outside the commit lock.
            let current = self.services(id, &discovery.candidate)?;
            if current != services {
                services = current;
                continue;
            }
            if self.get_tuple(&uuid).is_some() && !services.iter().any(|s| s.key == uuid) {
                return Err(LinkAddOutcome::CertificateMismatch);
            }
            if !candidate.shared.unique_id.is_empty() && candidate.shared.unique_id != uuid {
                return Err(LinkAddOutcome::Unreachable);
            }
            candidate.set_host_key(uuid.clone(), &win.info.unique_id);
            // A discovery can identify a pinned PC by another adapter. That response
            // says nothing about reachability at the address the user selected.
            if let Some(saved) = self.get_snapshot(&uuid) {
                if saved.pinned_endpoint.as_ref().is_some_and(|pin| {
                    pin.address != win.candidate.address || pin.port != win.candidate.port
                }) {
                    return Ok(saved);
                }
                if announced
                    && saved.state == HostReachState::Online
                    && saved.active_endpoint.as_ref().is_some_and(|active| {
                        active.port == win.candidate.port
                            && active.address != win.candidate.address
                            && !is_wan_address(&active.address)
                            && !is_tunnel_address(&active.address)
                    })
                {
                    // An address that refused this device must not end the pairing later,
                    // when a poll finds the current one asleep.
                    if win.should_clear_cert {
                        return Ok(saved);
                    }
                    return Ok(self
                        .keep_alternative(&uuid, win.candidate.address)
                        .unwrap_or(saved));
                }
                // The PC did not answer while the refusal was checked, but a poll found it
                // since. Then the refusal came from a copy of it.
                if win.should_clear_cert
                    && link_cert_sha256.is_none()
                    && saved.active_endpoint.as_ref().is_some_and(|active| {
                        active.address != win.candidate.address || active.port != win.candidate.port
                    })
                    && self.found_paired_since(&uuid, began)
                {
                    return Err(LinkAddOutcome::CertificateMismatch);
                }
                candidate.pinned_endpoint = saved.pinned_endpoint;
            }
            let mut snap = self.upsert_tuple(candidate);
            if let Some(arc) = self.get_tuple(&uuid) {
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                if t.removal_tombstone {
                    return Ok(snap);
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
                if t.networks_epoch != win.info.private_networks_epoch {
                    t.networks_epoch = win.info.private_networks_epoch;
                    t.last_internet_read_ms = None;
                }
                t.snapshot.state = HostReachState::Online;
                t.snapshot.another_certificate = false;
                t.snapshot.unreachable = None;
                t.snapshot.needs_vpn_stun =
                    needs_vpn_stun && t.snapshot.entry.remote_endpoint.is_none();
                if win.should_clear_cert {
                    t.snapshot.entry.shared.server_certificate = None;
                    t.snapshot.entry.shared.internet_play = None;
                    t.snapshot.entry.shared.host_vpn_addresses.clear();
                    t.snapshot.paired = false;
                    taken_tunnel = internet::take(&uuid);
                } else {
                    t.snapshot.paired = win.paired();
                }
                t.snapshot.entry.shared.pairs_by_pake |=
                    win.paired() && win.info.capabilities.has(crate::http::Feature::PakePairing);
                if let Some(caps_json) = win.info.capabilities.to_versioned_json() {
                    let _ = self.inner.meta.save_capabilities(&uuid, &caps_json);
                    t.snapshot.capabilities_json = Some(caps_json);
                }
                let reply = parse_internet_reply(t.snapshot.entry.shared.internet_play.as_deref());
                t.snapshot.internet_path = compute_internet_path(
                    &t.snapshot.entry.shared.unique_id,
                    t.snapshot.active_endpoint.as_ref(),
                    t.snapshot.entry.local_endpoint.as_ref(),
                    t.snapshot.entry.manual_endpoint.as_ref(),
                    reply.as_ref(),
                );
                t.snapshot.entry.sync_shared_from_slots();
                let _ = self.inner.store.replace_entry(t.snapshot.entry.clone());
                snap = t.snapshot.clone();
            }
            break snap;
        };
        if let Some(poll) = superseded {
            poll.cancel();
        }
        internet::stop_taken(taken_tunnel);
        self.emit(&snap);
        Ok(snap)
    }

    /// Whether the PC last accepted this device at or after `since`.
    fn found_paired_since(&self, uuid: &str, since: u64) -> bool {
        self.get_tuple(uuid).is_some_and(|arc| {
            let t = arc.lock().unwrap_or_else(|e| e.into_inner());
            t.snapshot.paired
                && t.poll_state.has_polled_successfully
                && t.poll_state.last_successful_poll_ms >= since
        })
    }

    /// Remembers another verified address of a tracked PC. Called under `removal_lock`.
    fn keep_alternative(&self, uuid: &str, address: String) -> Option<HostSnapshot> {
        let arc = self.get_tuple(uuid)?;
        let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
        let others = &mut t.snapshot.entry.shared.other_addresses;
        if !others.contains(&address) {
            others.push(address);
            t.snapshot.entry.sync_shared_from_slots();
            let _ = self.inner.store.replace_entry(t.snapshot.entry.clone());
        }
        Some(t.snapshot.clone())
    }

    /// Saves a host redeemed via an invite link, refusing if another certificate is already pinned.
    pub fn add_invited_computer(
        &self,
        mut entry: HostEntry,
        internet_play_reply: &str,
    ) -> io::Result<bool> {
        let uuid = entry.shared.unique_id.clone();
        let incoming_der = entry.server_certificate_der();
        let guard = self
            .inner
            .removal_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for existing in [
            self.get_snapshot(&uuid).map(|s| s.entry),
            self.inner.store.get_by_uuid(&uuid),
        ]
        .into_iter()
        .flatten()
        {
            if !existing.accepts_identity(&uuid, incoming_der.as_deref()) {
                return Ok(false);
            }
        }
        entry.shared.internet_play = Some(internet_play_reply.to_owned());
        entry.sync_shared_from_slots();
        self.inner.store.upsert(entry.clone())?;
        let snap = self.upsert_tuple(entry);
        // With the addresses it was known by, which the invite does not name.
        self.inner.store.replace_entry(snap.entry.clone())?;
        drop(guard);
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
        // Invalidate adds that are still probing, and remove memory and disk
        // together so a concurrent add cannot reload the record being forgotten.
        let mut removals = self
            .inner
            .removal_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let removed_tuple = {
            let mut tuples = self.inner.tuples.lock().unwrap_or_else(|e| e.into_inner());
            tuples.remove(uuid)
        };
        if let Some(arc) = removed_tuple {
            let (handle, cancel) = {
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                removals.forget(t.snapshot.entry.server_id());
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
        } else {
            removals.forget(uuid);
        }
        self.inner.store.delete_by_uuid(uuid)?;
        self.inner.meta.forget(uuid)?;
        let taken_tunnel = internet::take(uuid);
        drop(removals);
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

    /// A remembered alternate may now be a sibling's primary service.
    pub fn pin_address(&self, uuid: &str, endpoint: Option<EndpointSlot>) -> io::Result<bool> {
        let guard = self
            .inner
            .removal_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(arc) = self.get_tuple(uuid) else {
            return Ok(false);
        };
        // Check other tuples before locking the target for the write.
        if let Some(ep) = &endpoint {
            let entry = arc
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .snapshot
                .entry
                .clone();
            if !self.owns_route(&entry, &ep.address, ep.port) {
                return Ok(false);
            }
        }
        let (snapshot, superseded) = {
            let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
            if t.removal_tombstone {
                return Ok(false);
            }
            let mut next = t.snapshot.clone();
            next.pinned_endpoint = endpoint.clone();
            next.entry.pinned_endpoint = endpoint.clone();
            next.entry.shared.pinned_address = endpoint.as_ref().map(|e| e.address.clone());
            if endpoint.is_some() && endpoint != next.active_endpoint {
                next.active_endpoint = endpoint.clone();
                next.entry.shared.https_port = 0;
                next.server_info = None;
                next.state = HostReachState::Unknown;
            }
            let changed = self.inner.meta.set_pinned(uuid, endpoint)?;
            if let Err(error) = self.inner.store.replace_entry(next.entry.clone()) {
                if changed {
                    self.inner
                        .meta
                        .set_pinned(uuid, t.snapshot.pinned_endpoint.clone())?;
                }
                return Err(error);
            }
            t.snapshot = next.clone();
            (next, t.active_cancel.take())
        };
        drop(guard);
        if let Some(poll) = superseded {
            poll.cancel();
        }
        if snapshot.pinned_endpoint.is_some() {
            // Nothing but that address is asked from here on.
            internet::end_beside(uuid);
        }
        self.emit(&snapshot);
        Ok(true)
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

    /// A PIN exchange can outlive a route, pin or registry change. Check the selection
    /// under the same tuple and removal locks that commit the certificate.
    pub fn save_pairing(&self, selected: &HostSnapshot, der: &[u8]) -> io::Result<()> {
        let used = selected.request_endpoint();
        if !self.owns_route(&selected.entry, &used.address, used.port) {
            return Err(io::Error::other(PAIRING_TARGET_CHANGED));
        }
        self.update_certificate(&selected.entry.shared.unique_id, Some(der), Some(selected))
    }

    fn update_certificate(
        &self,
        uuid: &str,
        der: Option<&[u8]>,
        selected: Option<&HostSnapshot>,
    ) -> io::Result<()> {
        let mut saved = false;
        self.mutate_live_tuple(uuid, |t| {
            if selected.is_some_and(|s| !s.same_pairing_target(&t.snapshot)) {
                return Err(io::Error::other(PAIRING_TARGET_CHANGED));
            }
            let mut entry = t.snapshot.entry.clone();
            // What a pairing with an older certificate brought does not hold for the new one.
            let before = entry.server_certificate_der();
            if before.is_some() && before.as_deref() != der {
                entry.shared.internet_play = None;
            }
            entry.set_server_certificate_der(der);
            self.inner.store.replace_entry(entry.clone())?;
            t.poll_state.has_polled_successfully = false;
            t.snapshot.entry = entry;
            t.snapshot.paired = der.is_some();
            saved = true;
            Ok(())
        })?;
        if selected.is_some() && !saved {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "This PC is no longer known.",
            ));
        }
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
                    t.poll_state.failed_rounds = 0;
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
        if !uuid.is_empty()
            && let Some(saved) = self.get_snapshot(&uuid)
        {
            candidate.set_host_key(uuid.clone(), saved.entry.server_id());
            candidate.shared.internet_play = candidate
                .shared
                .internet_play
                .or(saved.entry.shared.internet_play);
            if saved.entry.shared.server_certificate.is_some() {
                candidate.shared.server_certificate = saved.entry.shared.server_certificate;
            }
        }
        let cert_der = candidate.server_certificate_der();
        let slots = candidate.slots();
        let active_port = active_endpoint.as_ref().map(|e| e.port);
        let active_online_address = (initial_state == HostReachState::Online)
            .then(|| active_endpoint.as_ref().map(|e| e.address.as_str()))
            .flatten();
        let vpn_active = self.inner.vpn_active.load(Ordering::Acquire);
        let mut probes = filter_probe_plan_for_vpn(
            probe_plan_with_host_vpn(
                &slots,
                &candidate.shared.other_addresses,
                &candidate.shared.host_vpn_addresses,
                candidate.shared.http_port,
                initial_state == HostReachState::Online,
                active_port,
                candidate.shared.https_port,
            ),
            vpn_active,
            active_online_address,
        );
        // A malformed saved pin must never turn this into a plaintext poll.
        let invalid_pin = candidate.shared.server_certificate.is_some() && cert_der.is_none();
        probes.retain(|p| !invalid_pin && self.owns_endpoint(&candidate, p));
        let has_non_wan = has_non_wan_candidate(&probes);
        let expected_uuid = (!uuid.is_empty()).then_some(candidate.server_id());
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
            && !invalid_pin
            && slots.pinned.is_none()
            && crate::internet::enabled()
            && (!has_non_wan || (!vpn_active && !self.inner.vpn_active.load(Ordering::Acquire)))
            && let Some(reply_json) = candidate.shared.internet_play.as_deref()
        {
            let active_is_tunnel = active_endpoint
                .as_ref()
                .is_some_and(|e| nightjar_policy::hosts::is_tunnel_address(&e.address));
            // One check, with no rounds after it to run anything beside.
            let plan = path_plan(initial_state, 0, active_is_tunnel, Default::default);
            match poll_over_the_internet_cancellable(
                &self.inner.pool,
                &uuid,
                reply_json,
                expected_uuid,
                cert_der.as_deref(),
                &probes,
                direct.tried,
                likely_online,
                plan.waits,
                Some(&self.inner.shutdown_cancel),
            ) {
                Ok((_, win)) => winner = Some(win),
                Err(fail) => {
                    internet_another_cert = fail.another_certificate;
                    unreachable_msg = Some(fail.reason);
                }
            }
        }

        let winner = winner.filter(|win| self.owns_endpoint(&candidate, &win.candidate));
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
            snap.paired = win.paired();
            if win.should_clear_cert {
                snap.entry.shared.server_certificate = None;
                snap.entry.shared.internet_play = None;
            }
            snap.capabilities_json = win.info.capabilities.to_versioned_json();
            snap.internet_path = compute_internet_path(
                &snap.entry.shared.unique_id,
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
            snap.another_certificate =
                invalid_pin || direct.another_certificate || internet_another_cert;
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
    info: &HostStatus,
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
        && !(candidate.slot == CandidateSlot::Remote && snap.entry.local_endpoint.is_some())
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
    if info.paired
        && info.capabilities.has(crate::http::Feature::VpnAddresses)
        && let Some(ref vpns) = info.vpn_addresses
    {
        snap.entry.shared.host_vpn_addresses = vpns.clone();
    }
    snap.server_info = Some(info.clone());
    snap.entry.shared.answered();
}

/// Days since 1970, 0 with a clock before that.
fn today() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| (since.as_secs() / 86_400) as u32)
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
    // The router's former internet address is someone else's by now: it is not kept as another one.
    if src.remote_endpoint.is_some() {
        dst.remote_endpoint = src.remote_endpoint;
    }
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
    // When a known alternative becomes primary, the old primary is still
    // an alternative route. Remember it for the next discovery on that port.
    if dst.shared.other_http_ports.contains(&src.shared.http_port) {
        dst.shared.other_http_ports.push(dst.shared.http_port);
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
        outcome: PollCommitOutcome,
    ) -> (bool, bool) {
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
                if t.networks_epoch != win.info.private_networks_epoch {
                    t.networks_epoch = win.info.private_networks_epoch;
                    t.last_internet_read_ms = None;
                }
                t.snapshot.state = HostReachState::Online;
                t.snapshot.another_certificate = false;
                t.snapshot.unreachable = None;
                t.snapshot.needs_vpn_stun = outcome.needs_vpn_stun;
                let stop_internet = if win.should_clear_cert {
                    t.snapshot.entry.shared.server_certificate = None;
                    t.snapshot.entry.shared.internet_play = None;
                    t.snapshot.entry.shared.host_vpn_addresses.clear();
                    t.snapshot.paired = false;
                    true
                } else {
                    t.snapshot.paired = win.paired();
                    false
                };
                if let Some(remote) = outcome.resolved_stun_remote {
                    t.snapshot.entry.remote_endpoint = Some(remote);
                    t.snapshot.needs_vpn_stun = false;
                }
                if !win.should_clear_cert
                    && let Some(update) = outcome.internet_play_update.as_ref()
                {
                    let previous = t.snapshot.entry.shared.internet_play.clone();
                    t.snapshot.entry.shared.internet_play = update.as_ref().map(|raw| {
                        crate::http::merge_pending_networks(previous.as_deref(), raw.clone())
                    });
                    t.last_internet_read_ms = Some(now_ms);
                }
                t.snapshot.entry.shared.pairs_by_pake |=
                    win.paired() && win.info.capabilities.has(crate::http::Feature::PakePairing);
                if let Some(caps_json) = win.info.capabilities.to_versioned_json() {
                    let _ = self.inner.meta.save_capabilities(uuid, &caps_json);
                    t.snapshot.capabilities_json = Some(caps_json);
                }
                let reply = parse_internet_reply(t.snapshot.entry.shared.internet_play.as_deref());
                t.snapshot.internet_path = compute_internet_path(
                    &t.snapshot.entry.shared.unique_id,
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
                    // Once a day, only where the PC could have answered, and not for a PC that is
                    // paired or has settings. The list does not show it.
                    let today = today();
                    let counts = t.snapshot.entry.shared.server_certificate.is_none()
                        && t.snapshot.entry.shared.missed_day != today
                        && self.whereabouts(&t.snapshot.entry) == Whereabouts::MaybeHome
                        && !self.has_own_settings(uuid);
                    let shared = &mut t.snapshot.entry.shared;
                    if counts
                        && shared.miss(today)
                        && let Ok(Some((days, day))) = self.inner.store.note_missed(uuid, today)
                    {
                        shared.missed_days = days;
                        shared.missed_day = day;
                    }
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
