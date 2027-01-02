//! Per-host polling execution (`HostManager::poll_host_inner`), committing poll state and
//! dropping mutexes before emitting snapshots or running post-commit STUN / internet refresh.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use nightjar_policy::hosts::poll::{filter_probe_plan_for_vpn_with_failures, vpn_wan_re_admitted};
use nightjar_policy::hosts::{
    CandidateSlot, HostReachState, ProbeCandidate, Whereabouts, has_non_wan_candidate,
    is_internet_play_read_due_with_pending, path_plan, probe_plan_with_host_vpn,
};

use crate::http::{Error, HostApiError};

use super::manager::{HostManager, Inner, ManagedTuple, PollSignal};
use super::manager_ops::PollCommitOutcome;
use super::poll::{
    DirectPollOutcome, PollCancel, compute_internet_path, gives_details_at, is_site_local_host,
    parallel_poll_direct_noting, parse_internet_reply, poll_over_the_internet_cancellable,
    poll_through_the_path, refresh_internet_play_cancellable, reply_candidates,
    try_poll_ip_cancellable, whereabouts,
};
use super::siblings::same_address;
use super::store::HostEntry;

struct ActivePollGuard<'a>(&'a Inner);

impl Drop for ActivePollGuard<'_> {
    fn drop(&mut self) {
        let mut count = self
            .0
            .active_polls
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.0.active_polls_cv.notify_all();
        }
    }
}

struct ActiveCancelClearGuard {
    arc: Arc<Mutex<ManagedTuple>>,
    cancel: PollCancel,
}

impl Drop for ActiveCancelClearGuard {
    fn drop(&mut self) {
        let mut t = self.arc.lock().unwrap_or_else(|e| e.into_inner());
        if t.active_cancel
            .as_ref()
            .is_some_and(|c| c.ptr_eq(&self.cancel))
        {
            t.active_cancel = None;
        }
    }
}

impl HostManager {
    #[cfg(test)]
    pub(super) fn set_allow_loopback_stun_for_test(&self, allow: bool) {
        self.inner
            .allow_loopback_stun
            .store(allow, Ordering::Release);
    }

    fn stun_eligible_host(&self, host: &str) -> bool {
        #[cfg(test)]
        if self.inner.allow_loopback_stun.load(Ordering::Acquire) {
            return true;
        }
        is_site_local_host(host)
    }

    fn gives_details_at(&self, host: &str) -> bool {
        #[cfg(test)]
        if self.inner.loopback_is_vpn.load(Ordering::Acquire) {
            return true;
        }
        gives_details_at(host)
    }

    pub(super) fn whereabouts(&self, entry: &HostEntry) -> Whereabouts {
        #[cfg(test)]
        if let Some(set) = *self.inner.whereabouts.lock().unwrap() {
            return set;
        }
        let slots = [
            &entry.local_endpoint,
            &entry.manual_endpoint,
            &entry.ipv6_endpoint,
        ];
        let slots = slots
            .into_iter()
            .flatten()
            .map(|slot| slot.address.as_str());
        whereabouts(slots.chain(entry.shared.other_addresses.iter().map(String::as_str)))
    }

    pub(super) fn poll_host_inner(
        &self,
        uuid: &str,
        force: bool,
        bg_stop: Option<&PollSignal>,
    ) -> bool {
        let Some(arc) = self
            .inner
            .tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(uuid)
            .cloned()
        else {
            return false;
        };
        let network_lock = {
            let t = arc.lock().unwrap_or_else(|e| e.into_inner());
            if t.removal_tombstone {
                return false;
            }
            if !force && !t.poll_state.is_poll_due(self.now_ms(), false) {
                return false;
            }
            Arc::clone(&t.network_lock)
        };

        self.read_internet_play_after_network_online();
        let mut net_guard = Some(network_lock.lock().unwrap_or_else(|e| e.into_inner()));
        let epoch_before = self.inner.network_epoch.load(Ordering::Acquire);
        if self.inner.resetting_network.load(Ordering::Acquire) > 0 {
            return false;
        }
        {
            let mut count = self
                .inner
                .active_polls
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *count += 1;
        }
        let _active_guard = ActivePollGuard(&self.inner);

        let pass_cancel = PollCancel::new();
        let (
            initial_state,
            snap_before,
            displaced_cancel,
            consecutive_poll_failures,
            failed_rounds,
        ) = {
            let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
            let bg_stopped = bg_stop.is_some_and(|sig| {
                sig.interrupted()
                    || !self.inner.polling_active.load(Ordering::Acquire)
                    || self.inner.polling_paused.load(Ordering::Acquire)
            });
            if t.removal_tombstone
                || bg_stopped
                || self.inner.shutdown_cancel.is_cancelled()
                || self.inner.resetting_network.load(Ordering::Acquire) > 0
                || self.inner.network_epoch.load(Ordering::Acquire) != epoch_before
            {
                return false;
            }
            t.active_is_background = bg_stop.is_some();
            let displaced = t.active_cancel.replace(pass_cancel.clone());
            (
                t.snapshot.state,
                t.snapshot.clone(),
                displaced,
                t.poll_state.consecutive_poll_failures,
                t.poll_state.failed_rounds,
            )
        };
        if let Some(prev) = displaced_cancel {
            prev.cancel();
        }
        let _cancel_guard = ActiveCancelClearGuard {
            arc: Arc::clone(&arc),
            cancel: pass_cancel.clone(),
        };
        // Re-check after registering `pass_cancel` so a concurrent `reset_network_state()` that
        // already drained `active_cancel` cannot be stalled behind this poll.
        if self.inner.resetting_network.load(Ordering::Acquire) > 0
            || self.inner.network_epoch.load(Ordering::Acquire) != epoch_before
        {
            return false;
        }
        let is_cancelled =
            || pass_cancel.is_cancelled() || self.inner.shutdown_cancel.is_cancelled();

        let cert_der = snap_before.entry.server_certificate_der();
        let slots = snap_before.entry.slots();
        let active_port = snap_before.active_endpoint.as_ref().map(|e| e.port);
        let active_online_address = (initial_state == HostReachState::Online)
            .then(|| {
                snap_before
                    .active_endpoint
                    .as_ref()
                    .map(|e| e.address.as_str())
            })
            .flatten();
        let vpn_active = self.inner.vpn_active.load(Ordering::Acquire);
        // After repeated failures of the LAN candidates the WAN candidates are re-admitted
        // despite the VPN (egress goes through it either way); `wan_re_admitted` then also
        // lets the internet-play fallback below run despite it.
        let wan_re_admitted = vpn_wan_re_admitted(consecutive_poll_failures);
        let mut candidates = filter_probe_plan_for_vpn_with_failures(
            probe_plan_with_host_vpn(
                &slots,
                &snap_before.entry.shared.other_addresses,
                &snap_before.entry.shared.host_vpn_addresses,
                snap_before.entry.shared.http_port,
                initial_state == HostReachState::Online,
                active_port,
                snap_before.entry.shared.https_port,
            ),
            vpn_active,
            active_online_address,
            consecutive_poll_failures,
        );
        // A malformed saved pin must never turn this into a plaintext poll.
        let invalid_pin =
            snap_before.entry.shared.server_certificate.is_some() && cert_der.is_none();
        candidates.retain(|p| !invalid_pin && self.owns_endpoint(&snap_before.entry, p));
        let has_non_wan = has_non_wan_candidate(&candidates);
        let likely_online = initial_state == HostReachState::Online;

        // The path over the internet: started beside the first rounds where this device is away,
        // so that it is through by the time they would have given up.
        let reply_json = snap_before
            .entry
            .shared
            .internet_play
            .as_deref()
            .filter(|_| !invalid_pin && slots.pinned.is_none() && crate::internet::enabled());
        let vpn_lets_out = || {
            !has_non_wan
                || wan_re_admitted
                || (!vpn_active && !self.inner.vpn_active.load(Ordering::Acquire))
        };
        let active_is_tunnel = snap_before
            .active_endpoint
            .as_ref()
            .is_some_and(|e| nightjar_policy::hosts::is_tunnel_address(&e.address));
        let mut through = None;
        let mut plan = path_plan(initial_state, 0, active_is_tunnel, Whereabouts::default);
        if let Some(reply) = parse_internet_reply(reply_json).filter(|_| vpn_lets_out()) {
            // No more rounds follow a check that is asked for while nobody polls.
            let more_rounds = self.inner.polling_active.load(Ordering::Acquire)
                && !self.inner.polling_paused.load(Ordering::Acquire);
            plan = path_plan(initial_state, failed_rounds, active_is_tunnel, || {
                self.whereabouts(&snap_before.entry)
            });
            if plan.beside && more_rounds {
                crate::internet::start_beside(uuid, &reply, &pass_cancel);
                // Asked with the others, not after them: a PC that answers there answers before the
                // path has asked anybody.
                let mut named = reply_candidates(&reply, &candidates);
                named.retain(|p| self.owns_endpoint(&snap_before.entry, p));
                candidates.extend(named);
            }
            // It came through since the last round, whose addresses were all silent.
            if !likely_online && crate::internet::came_through_beside(uuid) {
                through = Some(poll_through_the_path(
                    &self.inner.pool,
                    uuid,
                    &reply,
                    Some(snap_before.entry.server_id()),
                    cert_der.as_deref(),
                    Default::default(),
                    likely_online,
                    Some(&pass_cancel),
                ));
            }
        }
        let (mut winner, silent_path) = match through {
            Some(Ok((_, win))) => (Some(win), None),
            Some(Err(fail)) => (None, Some(fail)),
            None => (None, None),
        };
        let direct = if winner.is_some() {
            DirectPollOutcome::default()
        } else {
            parallel_poll_direct_noting(
                &self.inner.pool,
                &candidates,
                Some(snap_before.entry.server_id()),
                cert_der.as_deref(),
                likely_online,
                Some(&pass_cancel),
                // Reached without it: whatever still looks for the PC over the internet can end.
                &|| crate::internet::end_beside(uuid),
            )
        };
        if is_cancelled() {
            return false;
        }

        let now_ms = self.now_ms();
        winner = winner.or(direct.winner);
        let mut unreachable_msg: Option<String> = None;
        let mut internet_another_cert = silent_path
            .as_ref()
            .is_some_and(|fail| fail.another_certificate);

        if winner.is_none()
            && let Some(reply_json) = reply_json
            && !vpn_lets_out()
        {
            // A VPN holds the path back until the PC reads as offline: it comes next.
            unreachable_msg = parse_internet_reply(Some(reply_json))
                .map(|reply| crate::internet::unreachable(&reply, direct.tried, None));
        } else if winner.is_none()
            && let Some(reply_json) = reply_json
        {
            // One that came through during this round is worth no wait, but an answer.
            let ask_path =
                silent_path.is_none() && (plan.waits || crate::internet::connected(uuid).is_some());
            match poll_over_the_internet_cancellable(
                &self.inner.pool,
                uuid,
                reply_json,
                Some(snap_before.entry.server_id()),
                cert_der.as_deref(),
                &candidates,
                direct.tried,
                likely_online,
                ask_path,
                Some(&pass_cancel),
            ) {
                Ok((_, win)) => winner = Some(win),
                Err(fail) => {
                    internet_another_cert |= fail.another_certificate;
                    unreachable_msg = Some(fail.reason);
                }
            }
            if is_cancelled() {
                return false;
            }
        }

        // A copy of the PC can hold a saved address of it in this network. Its refusal ends the
        // pairing only once the address the PC is connected at no longer accepts this device.
        if let Some(refusal) = winner.as_ref().filter(|win| win.should_clear_cert)
            && slots.pinned.is_none()
            && let Some((active, https_port)) = snap_before.connected()
            && (active.port != refusal.candidate.port
                || !same_address(&active.address, &refusal.candidate.address))
        {
            let connected = ProbeCandidate {
                slot: CandidateSlot::Remote,
                address: active.address,
                port: active.port,
                https_port,
            };
            let answer = try_poll_ip_cancellable(
                &self.inner.pool,
                &connected,
                Some(snap_before.entry.server_id()),
                cert_der.as_deref(),
                likely_online,
                Some(&pass_cancel),
            );
            if is_cancelled() {
                return false;
            }
            if let Ok(win) = answer
                && win.paired()
            {
                winner = Some(win);
            }
        }

        // The VPN re-ask is a legacy-STUN send too: like every other legacy STUN below, it
        // happens only while Play over the internet is on.
        let needs_vpn_stun = crate::internet::enabled()
            && winner.as_ref().is_some_and(|w| {
                snap_before.entry.remote_endpoint.is_none()
                    && w.info.external_ip.is_none()
                    && self.stun_eligible_host(&w.candidate.address)
                    && self.inner.vpn_active.load(Ordering::Acquire)
            });
        let mut changed_any = {
            let _rem_guard = self
                .inner
                .removal_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            winner = winner.filter(|win| self.owns_endpoint(&snap_before.entry, &win.candidate));
            let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
            // A discovery or pin change can supersede this poll between the last
            // network cancellation check and acquiring the commit locks.
            if t.removal_tombstone
                || !t
                    .active_cancel
                    .as_ref()
                    .is_some_and(|c| c.ptr_eq(&pass_cancel))
                || t.snapshot.pinned_endpoint != snap_before.pinned_endpoint
                || t.snapshot.entry.shared.server_certificate
                    != snap_before.entry.shared.server_certificate
            {
                return false;
            }
            let (changed, stop_internet) = self.commit_poll_outcome(
                &mut t,
                uuid,
                now_ms,
                initial_state,
                PollCommitOutcome {
                    winner: winner.clone(),
                    resolved_stun_remote: None,
                    needs_vpn_stun,
                    internet_play_update: None,
                    another_certificate: invalid_pin
                        || direct.another_certificate
                        || internet_another_cert,
                    unreachable_msg,
                },
            );
            let taken_tunnel = stop_internet.then(|| crate::internet::take(uuid)).flatten();
            let emitted = changed.then(|| t.snapshot.clone());
            drop(t);
            drop(_rem_guard);
            net_guard.take();
            if stop_internet {
                crate::internet::stop_taken(taken_tunnel);
                self.inner.pool.clear();
            }
            if let Some(snap) = emitted {
                self.emit(&snap);
            }
            changed
        };

        let Some(ref win) = winner else {
            return changed_any;
        };
        // Reached at an address that was asked after the others.
        crate::internet::end_beside(uuid);
        // Legacy STUN for the remote address only while Play over the internet is on; with it
        // off there is no STUN send and no backoff bookkeeping for one.
        let need_stun = crate::internet::enabled()
            && snap_before.entry.remote_endpoint.is_none()
            && win.info.external_ip.is_none()
            && self.stun_eligible_host(&win.candidate.address)
            && !self.inner.vpn_active.load(Ordering::Acquire)
            && now_ms
                >= arc
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .next_stun_retry_ms;
        if need_stun
            && !is_cancelled()
            && self.inner.network_epoch.load(Ordering::Acquire) == epoch_before
        {
            // Run DNS + STUN outside `network_lock` so OS network transitions are never blocked
            // for up to 3 s, and re-lock only to commit if the pass was not cancelled and the
            // network epoch has not advanced.
            let resolved = self.resolve_external_ipv4(win.info.external_port, Some(&pass_cancel));
            if !is_cancelled() && self.inner.network_epoch.load(Ordering::Acquire) == epoch_before {
                let stun_net = network_lock.lock().unwrap_or_else(|e| e.into_inner());
                if !is_cancelled()
                    && self.inner.network_epoch.load(Ordering::Acquire) == epoch_before
                {
                    let _rem_guard = self
                        .inner
                        .removal_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                    if !t.removal_tombstone
                        && t.snapshot.entry.shared.server_certificate
                            == snap_before.entry.shared.server_certificate
                        && t.snapshot.entry.remote_endpoint.is_none()
                    {
                        if let Some(remote) = resolved {
                            t.stun_backoff_ms = 0;
                            t.next_stun_retry_ms = 0;
                            t.snapshot.entry.remote_endpoint = Some(remote);
                            t.snapshot.needs_vpn_stun = false;
                            t.snapshot.entry.sync_shared_from_slots();
                            let _ = self.inner.store.replace_entry(t.snapshot.entry.clone());
                            let snap = t.snapshot.clone();
                            drop(t);
                            drop(_rem_guard);
                            drop(stun_net);
                            self.emit(&snap);
                            changed_any = true;
                        } else {
                            let backoff = if t.stun_backoff_ms == 0 {
                                15_000
                            } else {
                                (t.stun_backoff_ms * 2).min(300_000)
                            };
                            t.stun_backoff_ms = backoff;
                            t.next_stun_retry_ms = now_ms.saturating_add(backoff);
                        }
                    }
                }
            }
        }
        let last_internet_read_ms = arc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_internet_read_ms;
        let internet_pending =
            parse_internet_reply(snap_before.entry.shared.internet_play.as_deref())
                .is_some_and(|reply| reply.networks_pending);
        if win.paired()
            && !win.should_clear_cert
            && !is_cancelled()
            && is_internet_play_read_due_with_pending(
                last_internet_read_ms,
                internet_pending,
                now_ms,
            )
            && self.gives_details_at(&win.candidate.address)
            && let Some(ref cert) = cert_der
        {
            let ip_net = Some(network_lock.lock().unwrap_or_else(|e| e.into_inner()));
            let ip_res = refresh_internet_play_cancellable(
                &self.inner.pool,
                &win.candidate.address,
                win.candidate.port,
                win.info.https_port,
                cert,
                &win.info.capabilities,
                Some(&pass_cancel),
            );
            let ip_update = match ip_res {
                Ok(raw) => Some(Some(crate::http::merge_pending_networks(
                    snap_before.entry.shared.internet_play.as_deref(),
                    raw,
                ))),
                Err(HostApiError::Host(Error::NotFound(_))) => Some(None),
                Err(_) => None,
            };
            if let Some(update) = ip_update
                && !is_cancelled()
            {
                let _rem_guard = self
                    .inner
                    .removal_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                if !t.removal_tombstone
                    && t.snapshot.entry.shared.server_certificate
                        == snap_before.entry.shared.server_certificate
                {
                    t.snapshot.entry.shared.internet_play = update;
                    t.last_internet_read_ms = Some(now_ms);
                    let reply =
                        parse_internet_reply(t.snapshot.entry.shared.internet_play.as_deref());
                    t.snapshot.internet_path = compute_internet_path(
                        &t.snapshot.entry.shared.unique_id,
                        t.snapshot.active_endpoint.as_ref(),
                        t.snapshot.entry.local_endpoint.as_ref(),
                        t.snapshot.entry.manual_endpoint.as_ref(),
                        reply.as_ref(),
                    );
                    t.snapshot.entry.sync_shared_from_slots();
                    let _ = self.inner.store.replace_entry(t.snapshot.entry.clone());
                    let snap = t.snapshot.clone();
                    drop(t);
                    drop(_rem_guard);
                    drop(ip_net);
                    self.emit(&snap);
                    changed_any = true;
                }
            }
        }
        changed_any
    }

    /// Clears every host's last internet-play read when this device's provider membership came online.
    fn read_internet_play_after_network_online(&self) {
        let now = rubylight_traverse::overlay::online_epoch();
        let before = self.inner.online_epoch.swap(now, Ordering::AcqRel);
        if now == before {
            return;
        }
        let arcs: Vec<_> = self
            .inner
            .tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        for arc in arcs {
            arc.lock()
                .unwrap_or_else(|e| e.into_inner())
                .last_internet_read_ms = None;
        }
    }
}
