//! Parallel host polling across direct address slots and internet-play fallback,
//! `is_site_local_host` resolution, Desktop address ordering, and `/internet-play/v1` refresh.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use nightjar_policy::hosts::{
    CandidateSlot, PollErrorKind, ProbeCandidate, SharedHostFields, Whereabouts, is_overlay_ip,
    is_site_local_ip, is_tunnel_address, literal_ip, should_clear_cert_on_unpair,
};

use crate::http::{
    Error, HostApiError, HostCapabilities, HostClient, HostClientCanceller, InfoPath, InternetPlay,
    ServerInfo,
};
use crate::internet::{self, Tried};
use crate::session;

use super::client_pool::HostClientPool;

/// Successful single-address `/serverinfo` poll.
#[derive(Clone, Debug)]
pub struct PollIpSuccess {
    pub candidate: ProbeCandidate,
    pub info: ServerInfo,
    pub path: InfoPath,
    pub should_clear_cert: bool,
}

impl PollIpSuccess {
    pub(super) fn paired(&self) -> bool {
        self.path == InfoPath::Pinned && self.info.paired
    }
}

/// Failed single-address `/serverinfo` poll.
#[derive(Clone, Debug)]
pub struct PollIpError {
    pub candidate: ProbeCandidate,
    pub kind: PollErrorKind,
    pub message: Option<String>,
}

/// Aggregate result of polling direct candidates in precedence order.
#[derive(Clone, Debug, Default)]
pub struct DirectPollOutcome {
    pub winner: Option<PollIpSuccess>,
    pub another_certificate: bool,
    pub tried: Tried,
    pub last_error: Option<PollErrorKind>,
}

#[derive(Default)]
struct PollCancelState {
    next_id: u64,
    cancellers: Vec<(u64, HostClientCanceller)>,
    wakers: Vec<(u64, Box<dyn FnOnce() + Send>)>,
}

#[derive(Default)]
struct PollCancelInner {
    cancelled: AtomicBool,
    state: Mutex<PollCancelState>,
}

/// Thread-safe cancellation scope tracking active [`HostClientCanceller`]s for a poll pass.
#[derive(Clone, Default)]
pub struct PollCancel(Arc<PollCancelInner>);

/// RAII guard unregistering a [`HostClientCanceller`] or wake callback from [`PollCancel`] on drop.
pub struct PollCancelGuard {
    inner: Arc<PollCancelInner>,
    id: u64,
}

impl Drop for PollCancelGuard {
    fn drop(&mut self) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.cancellers.retain(|(id, _)| *id != self.id);
        state.wakers.retain(|(id, _)| *id != self.id);
    }
}

impl PollCancel {
    /// Creates an uncancelled [`PollCancel`] scope.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether [`Self::cancel`] has been called on this scope.
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    pub(super) fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Registers `canceller` until the returned guard is dropped, or cancels immediately if already
    /// cancelled.
    pub fn register(&self, canceller: HostClientCanceller) -> Option<PollCancelGuard> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.0.cancelled.load(Ordering::Acquire) {
            drop(state);
            canceller.cancel();
            return None;
        }
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1);
        state.cancellers.push((id, canceller));
        Some(PollCancelGuard {
            inner: Arc::clone(&self.0),
            id,
        })
    }

    /// Registers a non-blocking wake callback invoked once if this scope is cancelled.
    pub(super) fn register_wake(
        &self,
        wake: impl FnOnce() + Send + 'static,
    ) -> Option<PollCancelGuard> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.0.cancelled.load(Ordering::Acquire) {
            drop(state);
            wake();
            return None;
        }
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1);
        state.wakers.push((id, Box::new(wake)));
        Some(PollCancelGuard {
            inner: Arc::clone(&self.0),
            id,
        })
    }

    /// Marks this scope cancelled and aborts every currently registered [`HostClientCanceller`].
    ///
    /// Holds the registration mutex across `canceller.cancel()` so a finishing worker's
    /// [`PollCancelGuard::drop`] cannot return its client to the pool until cancellation finishes.
    /// Registered cancellers must be fast and non-blocking (never wait on the worker thread).
    pub fn cancel(&self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        self.0.cancelled.store(true, Ordering::Release);
        for (_, canceller) in state.cancellers.drain(..) {
            canceller.cancel();
        }
        for (_, wake) in state.wakers.drain(..) {
            wake();
        }
    }
}

/// Resolves whether `host` points at a site-local / private / link-local address.
///
/// IP literals are classified directly without network I/O; hostnames resolve via DNS.
pub fn is_site_local_host(host: &str) -> bool {
    let trimmed = host.trim();
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let without_scope = match unbracketed.split_once('%') {
        Some((addr, _)) if addr.contains(':') => addr,
        _ => unbracketed,
    };
    if let Ok(ip) = without_scope.parse::<IpAddr>() {
        return is_site_local_ip(ip);
    }
    if rubylight_traverse::overlay::tailscale_peer(unbracketed).is_some() {
        return false;
    }
    let Ok(addrs) = (trimmed, 0).to_socket_addrs() else {
        return false;
    };
    addrs.into_iter().any(|sa| is_site_local_ip(sa.ip()))
}

/// Whether the PC that answered at `host` is on this device's own network, where it hands out what
/// this device needs to reach it from elsewhere. Unlike [`is_site_local_host`], a home network with
/// nothing but link-local or public IPv6 addresses counts too.
pub(super) fn is_at_home(host: &str) -> bool {
    is_at_home_with(host, session::is_on_link)
}

fn is_at_home_with(host: &str, on_link: impl Fn(IpAddr) -> bool) -> bool {
    let literal = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split('%')
        .next()
        .and_then(|address| address.parse::<IpAddr>().ok());
    is_site_local_host(host) || literal.is_some_and(|ip| session::is_private(ip) || on_link(ip))
}

/// Whether the PC that answered at `host` may give this device its details for Play over the
/// internet: at home, or through a VPN, where a device that never is on the PC's network meets it.
/// Not at a public address or through the tunnel itself. The address proves nothing either way:
/// they are read only over HTTPS from the certificate this device paired with, and the PC gives
/// them only to the certificate of a paired device.
pub(super) fn gives_details_at(host: &str) -> bool {
    let bare = host.trim().trim_start_matches('[').trim_end_matches(']');
    rubylight_traverse::overlay::tailscale_peer(bare).is_some()
        || is_at_home(host)
        || is_vpn_host(host)
}

/// Whether `host` is an address of a VPN such as Tailscale, or a name for one.
fn is_vpn_host(host: &str) -> bool {
    let bare = host.trim().trim_start_matches('[').trim_end_matches(']');
    match bare.parse::<IpAddr>() {
        Ok(ip) => is_overlay_ip(ip),
        Err(_) => (bare, 0)
            .to_socket_addrs()
            .is_ok_and(|found| found.into_iter().any(|at| is_overlay_ip(at.ip()))),
    }
}

/// Where this device is, for a PC known at `addresses`. Goes by the routes of the system alone and
/// sends nothing. The size of a network is not known here, so a home network wider than a /24 can
/// read as [`Whereabouts::Away`]; the PC answers there before that matters.
pub(super) fn whereabouts<'a>(addresses: impl Iterator<Item = &'a str>) -> Whereabouts {
    whereabouts_with(addresses, |remote| {
        // A connected UDP socket: its port is never used.
        session::local_address_toward(SocketAddr::new(remote, 9))
            .ok()
            .map(|own| own.ip())
    })
}

fn whereabouts_with<'a>(
    addresses: impl Iterator<Item = &'a str>,
    own_toward: impl Fn(IpAddr) -> Option<IpAddr>,
) -> Whereabouts {
    // Addresses for documentation, which only the route to the internet covers.
    let outside = [
        IpAddr::from([192, 0, 2, 1]),
        IpAddr::from([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1]),
    ];
    if outside.iter().all(|&ip| own_toward(ip).is_none()) {
        return Whereabouts::NoNetwork;
    }
    let (mut home_known, mut only_outside) = (false, true);
    for address in addresses {
        let Ok(ip) = address.parse::<IpAddr>() else {
            only_outside = false;
            continue;
        };
        let near = match (ip, own_toward(ip)) {
            (IpAddr::V4(pc), Some(IpAddr::V4(own))) => pc.octets()[..3] == own.octets()[..3],
            (IpAddr::V6(pc), Some(IpAddr::V6(own))) => pc.segments()[..4] == own.segments()[..4],
            _ => false,
        };
        let private = session::is_private(ip);
        if near && !is_tunnel_address(address) && !is_overlay_ip(ip) {
            return Whereabouts::MaybeHome;
        }
        home_known |= private && ip.is_ipv4();
        only_outside &= !private && !is_overlay_ip(ip);
    }
    // A friend's PC joined through an invite was never met on a network of its own.
    if home_known || only_outside {
        Whereabouts::Away
    } else {
        Whereabouts::MaybeHome
    }
}

/// The host addresses to unicast-probe on `local`'s subnet when mDNS found
/// nothing (see `hosts` discovery): every host address of a /24 or smaller
/// subnet — a wider one is never swept — without the network, broadcast or
/// `local` itself. At most 254: that is one probe pass per subnet, run only
/// after an empty mDNS window, and a responder counts only once `/serverinfo`
/// answered it (the caller's poll), so the sweep itself stays a TCP reachability
/// check on the serverinfo port.
pub fn subnet_probe_addresses(
    local: std::net::Ipv4Addr,
    prefix_len: u8,
) -> Vec<std::net::Ipv4Addr> {
    if !(24..=30).contains(&prefix_len) {
        return Vec::new();
    }
    let mask = u32::MAX << (32 - prefix_len);
    let network = u32::from(local) & mask;
    let broadcast = network | !mask;
    (network + 1..broadcast)
        .filter(|ip| *ip != u32::from(local))
        .map(std::net::Ipv4Addr::from)
        .collect()
}

/// Polls a single candidate using a borrowed [`HostClient`] from `pool`.
pub fn try_poll_ip(
    pool: &HostClientPool,
    candidate: &ProbeCandidate,
    expected_uuid: Option<&str>,
    cert_der: Option<&[u8]>,
    likely_online: bool,
) -> Result<PollIpSuccess, PollIpError> {
    try_poll_ip_cancellable(
        pool,
        candidate,
        expected_uuid,
        cert_der,
        likely_online,
        None,
    )
}

/// Cancellable variant of [`try_poll_ip`], registering the borrowed client with `cancel`.
pub fn try_poll_ip_cancellable(
    pool: &HostClientPool,
    candidate: &ProbeCandidate,
    expected_uuid: Option<&str>,
    cert_der: Option<&[u8]>,
    likely_online: bool,
    cancel: Option<&PollCancel>,
) -> Result<PollIpSuccess, PollIpError> {
    if cancel.is_some_and(PollCancel::is_cancelled) {
        return Err(PollIpError {
            candidate: candidate.clone(),
            kind: PollErrorKind::Cancelled,
            message: Some("cancelled".into()),
        });
    }
    let (client, pool_gen) = match pool.take(
        &candidate.address,
        candidate.port,
        candidate.https_port,
        cert_der,
    ) {
        Ok(taken) => taken,
        Err(err) => {
            return Err(PollIpError {
                candidate: candidate.clone(),
                kind: classify_http_error(&err),
                message: Some(err.to_string()),
            });
        }
    };
    let guard = if let Some(scope) = cancel {
        match scope.register(client.canceller()) {
            Some(g) => Some(g),
            None => {
                pool.give_back(
                    &candidate.address,
                    candidate.port,
                    cert_der,
                    pool_gen,
                    client,
                );
                return Err(PollIpError {
                    candidate: candidate.clone(),
                    kind: PollErrorKind::Cancelled,
                    message: Some("cancelled".into()),
                });
            }
        }
    } else {
        None
    };
    let result = try_poll_ip_with_client(
        &client,
        candidate,
        expected_uuid,
        cert_der.is_some(),
        likely_online,
    );
    drop(guard);
    pool.give_back(
        &candidate.address,
        candidate.port,
        cert_der,
        pool_gen,
        client,
    );
    result
}

/// Polls a single candidate on a provided [`HostClient`].
pub fn try_poll_ip_with_client(
    client: &HostClient,
    candidate: &ProbeCandidate,
    expected_uuid: Option<&str>,
    has_pinned_cert: bool,
    likely_online: bool,
) -> Result<PollIpSuccess, PollIpError> {
    match client.server_info_checked(likely_online) {
        Ok((info, path)) => {
            if let Some(expected) = expected_uuid
                && !expected.is_empty()
                && info.unique_id != expected
            {
                return Err(PollIpError {
                    candidate: candidate.clone(),
                    kind: PollErrorKind::UuidMismatch {
                        expected: expected.to_owned(),
                        actual: info.unique_id,
                    },
                    message: Some("Host uniqueid mismatch".into()),
                });
            }
            // After a refusal the reply came over HTTP, whose PairStatus proves nothing.
            let should_clear_cert = has_pinned_cert
                && should_clear_cert_on_unpair(
                    (info.paired || info.access_ended()) && path == InfoPath::Pinned,
                    matches!(path, InfoPath::Plain),
                    !matches!(path, InfoPath::CertificateMismatch),
                );
            Ok(PollIpSuccess {
                candidate: candidate.clone(),
                info,
                path,
                should_clear_cert,
            })
        }
        Err(err) => Err(PollIpError {
            candidate: candidate.clone(),
            kind: classify_http_error(&err),
            message: Some(err.to_string()),
        }),
    }
}

/// Like [`HostClient::server_info_polled`]. A single probe keeps the bare 401 for the service
/// resolver, which accepts it with a matching pairing link.
fn poll_answer(answer: Result<PollIpSuccess, PollIpError>) -> Result<PollIpSuccess, PollIpError> {
    match answer {
        Ok(win) if win.path == InfoPath::Unauthorized => Err(PollIpError {
            candidate: win.candidate,
            kind: PollErrorKind::Http(401),
            message: Some("Unauthorized".into()),
        }),
        answer => answer,
    }
}

fn classify_http_error(err: &Error) -> PollErrorKind {
    match err {
        Error::CertificateMismatch => PollErrorKind::CertificateMismatch,
        Error::Cancelled => PollErrorKind::Cancelled,
        Error::Status { code, .. } => PollErrorKind::Http(*code as u16),
        Error::NotFound(_) => PollErrorKind::Http(404),
        Error::Malformed(_) => PollErrorKind::Malformed,
        _ => PollErrorKind::Unreachable,
    }
}

fn record_tried(tried: &mut Tried, candidate: &ProbeCandidate) {
    match candidate.slot {
        CandidateSlot::Local | CandidateSlot::Manual => tried.lan = true,
        CandidateSlot::Ipv6 => tried.ipv6 = true,
        CandidateSlot::Remote => {
            if is_tunnel_address(&candidate.address) {
                // Tunneled path is tracked as punched, not direct WAN.
            } else if candidate.address.contains(':') {
                tried.ipv6 = true;
            } else {
                tried.mapped = true;
            }
        }
        CandidateSlot::Pinned => {
            if candidate.address.contains(':') {
                tried.ipv6 = true;
            } else if is_site_local_host(&candidate.address) {
                tried.lan = true;
            } else {
                tried.mapped = true;
            }
        }
    }
}

/// Polls direct `candidates` concurrently while strictly preserving precedence order (`0..N`).
///
/// As soon as candidate `i` has succeeded and every higher-precedence candidate `< i` has
/// finished, all lower-precedence in-flight requests (`> i`) are cancelled via
/// [`HostClientCanceller::cancel`] and the winning response is returned immediately.
pub fn parallel_poll_direct(
    pool: &Arc<HostClientPool>,
    candidates: &[ProbeCandidate],
    expected_uuid: Option<&str>,
    cert_der: Option<&[u8]>,
    likely_online: bool,
) -> DirectPollOutcome {
    parallel_poll_direct_cancellable(
        pool,
        candidates,
        expected_uuid,
        cert_der,
        likely_online,
        None,
    )
}

/// Cancellable variant of [`parallel_poll_direct`], aborting all in-flight candidate sockets when
/// `cancel` triggers.
pub fn parallel_poll_direct_cancellable(
    pool: &Arc<HostClientPool>,
    candidates: &[ProbeCandidate],
    expected_uuid: Option<&str>,
    cert_der: Option<&[u8]>,
    likely_online: bool,
    cancel: Option<&PollCancel>,
) -> DirectPollOutcome {
    parallel_poll_direct_noting(
        pool,
        candidates,
        expected_uuid,
        cert_der,
        likely_online,
        cancel,
        &|| (),
    )
}

/// [`parallel_poll_direct_cancellable`] that calls `answered` as soon as the host answers at any of
/// `candidates`: an address before that one can stay silent for seconds until the outcome is known.
pub(super) fn parallel_poll_direct_noting(
    pool: &Arc<HostClientPool>,
    candidates: &[ProbeCandidate],
    expected_uuid: Option<&str>,
    cert_der: Option<&[u8]>,
    likely_online: bool,
    cancel: Option<&PollCancel>,
    answered: &dyn Fn(),
) -> DirectPollOutcome {
    let mut outcome = DirectPollOutcome::default();
    if candidates.is_empty() {
        return outcome;
    }
    for cand in candidates {
        record_tried(&mut outcome.tried, cand);
    }
    if candidates.len() == 1 {
        let cand = &candidates[0];
        match poll_answer(try_poll_ip_cancellable(
            pool,
            cand,
            expected_uuid,
            cert_der,
            likely_online,
            cancel,
        )) {
            Ok(win) => {
                answered();
                outcome.winner = Some(win);
            }
            Err(err) => {
                outcome.another_certificate =
                    matches!(err.kind, PollErrorKind::CertificateMismatch);
                outcome.last_error = Some(err.kind);
            }
        }
        return outcome;
    }

    let (tx, rx) = mpsc::channel::<Option<(usize, Result<PollIpSuccess, PollIpError>)>>();
    let _wake_guard = cancel.and_then(|scope| {
        let tx_wake = tx.clone();
        scope.register_wake(move || {
            let _ = tx_wake.send(None);
        })
    });
    let n = candidates.len();
    let mut results: Vec<Option<Result<PollIpSuccess, PollIpError>>> = vec![None; n];
    // Per-worker cancel scope synchronized with `pool.give_back` so a winner's cancellation
    // never fires after a loser's client has already been returned to and reused from the pool.
    let mut slot_cancels: Vec<Option<PollCancel>> = Vec::with_capacity(n);

    for (idx, cand) in candidates.iter().enumerate() {
        if cancel.is_some_and(PollCancel::is_cancelled) {
            slot_cancels.push(None);
            results[idx] = Some(Err(PollIpError {
                candidate: cand.clone(),
                kind: PollErrorKind::Cancelled,
                message: Some("cancelled".into()),
            }));
            continue;
        }
        let taken = pool.take(&cand.address, cand.port, cand.https_port, cert_der);
        match taken {
            Ok((client, pool_gen)) => {
                let guard = if let Some(scope) = cancel {
                    match scope.register(client.canceller()) {
                        Some(g) => Some(g),
                        None => {
                            pool.give_back(&cand.address, cand.port, cert_der, pool_gen, client);
                            slot_cancels.push(None);
                            results[idx] = Some(Err(PollIpError {
                                candidate: cand.clone(),
                                kind: PollErrorKind::Cancelled,
                                message: Some("cancelled".into()),
                            }));
                            continue;
                        }
                    }
                } else {
                    None
                };
                let slot_cancel = PollCancel::new();
                let slot_guard = slot_cancel.register(client.canceller());
                slot_cancels.push(Some(slot_cancel));
                let pool = Arc::clone(pool);
                let cand_bg = cand.clone();
                let expected = expected_uuid.map(ToOwned::to_owned);
                let cert = cert_der.map(ToOwned::to_owned);
                let tx = tx.clone();
                if let Err(err) = std::thread::Builder::new()
                    .name(format!("nj-poll-{idx}"))
                    .spawn(move || {
                        let _cancel_guard = guard;
                        let _slot_guard = slot_guard;
                        let res = poll_answer(try_poll_ip_with_client(
                            &client,
                            &cand_bg,
                            expected.as_deref(),
                            cert.is_some(),
                            likely_online,
                        ));
                        drop(_slot_guard);
                        drop(_cancel_guard);
                        pool.give_back(
                            &cand_bg.address,
                            cand_bg.port,
                            cert.as_deref(),
                            pool_gen,
                            client,
                        );
                        let _ = tx.send(Some((idx, res)));
                    })
                {
                    results[idx] = Some(Err(PollIpError {
                        candidate: cand.clone(),
                        kind: PollErrorKind::Unreachable,
                        message: Some(err.to_string()),
                    }));
                }
            }
            Err(err) => {
                slot_cancels.push(None);
                results[idx] = Some(Err(PollIpError {
                    candidate: cand.clone(),
                    kind: classify_http_error(&err),
                    message: Some(err.to_string()),
                }));
            }
        }
    }
    drop(tx);

    loop {
        let mut winner_idx = None;
        for (i, slot) in results.iter().enumerate() {
            match slot {
                None => break,
                Some(Ok(_)) => {
                    winner_idx = Some(i);
                    break;
                }
                Some(Err(err)) => {
                    if matches!(err.kind, PollErrorKind::CertificateMismatch) {
                        outcome.another_certificate = true;
                    }
                    outcome.last_error = Some(err.kind.clone());
                }
            }
        }
        if let Some(win_i) = winner_idx {
            for (j, cancel) in slot_cancels.iter().enumerate() {
                if j > win_i
                    && results[j].is_none()
                    && let Some(c) = cancel
                {
                    c.cancel();
                }
            }
            if let Some(Ok(win)) = results[win_i].take() {
                outcome.winner = Some(win);
            }
            return outcome;
        }
        if results.iter().all(Option::is_some) {
            return outcome;
        }
        if cancel.is_some_and(PollCancel::is_cancelled) {
            for (j, slot_cancel) in slot_cancels.iter().enumerate() {
                if results[j].is_none()
                    && let Some(c) = slot_cancel
                {
                    c.cancel();
                }
            }
            outcome.last_error = Some(PollErrorKind::Cancelled);
            return outcome;
        }
        match rx.recv() {
            Ok(Some((idx, res))) => {
                if res.is_ok() {
                    answered();
                }
                results[idx] = Some(res);
            }
            Ok(None) => {
                for (j, slot_cancel) in slot_cancels.iter().enumerate() {
                    if results[j].is_none()
                        && let Some(c) = slot_cancel
                    {
                        c.cancel();
                    }
                }
                outcome.last_error = Some(PollErrorKind::Cancelled);
                return outcome;
            }
            Err(_) => return outcome,
        }
    }
}

/// Failure details from [`poll_over_the_internet_cancellable`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InternetPollFailure {
    pub reason: String,
    pub another_certificate: bool,
}

/// The addresses `reply` names for the internet that are not in `asked` already: IPv6 before the
/// forwarded IPv4 port.
pub(super) fn reply_candidates(
    reply: &InternetPlay,
    asked: &[ProbeCandidate],
) -> Vec<ProbeCandidate> {
    let mapped = reply.external_ipv4.filter(|_| reply.mapped_ports);
    let named = (reply.ipv6.iter())
        .map(|ip| (CandidateSlot::Ipv6, ip.to_string()))
        .chain(mapped.map(|ip| (CandidateSlot::Remote, ip.to_string())));
    let mut fresh: Vec<ProbeCandidate> = Vec::new();
    for (slot, address) in named {
        let known = |c: &ProbeCandidate| c.address == address && c.port == reply.ports.http;
        if !asked.iter().chain(&fresh).any(known) {
            fresh.push(ProbeCandidate {
                slot,
                address,
                port: reply.ports.http,
                https_port: reply.ports.https,
            });
        }
    }
    fresh
}

/// Probes WAN candidates from `internet_play_json` (IPv6 first, then UPnP/mapped IPv4) before
/// optionally gating only [`internet::punch`] on `allow_punch`, computing `unreachable` on failure.
#[allow(clippy::too_many_arguments)]
pub fn poll_over_the_internet_cancellable(
    pool: &Arc<HostClientPool>,
    uuid: &str,
    internet_play_json: &str,
    expected_uuid: Option<&str>,
    cert_der: Option<&[u8]>,
    direct_candidates: &[ProbeCandidate],
    mut tried: Tried,
    likely_online: bool,
    allow_punch: bool,
    cancel: Option<&PollCancel>,
) -> Result<(SocketAddr, PollIpSuccess), InternetPollFailure> {
    let is_cancelled = || cancel.is_some_and(PollCancel::is_cancelled);
    if is_cancelled() {
        return Err(InternetPollFailure {
            reason: "cancelled".into(),
            another_certificate: false,
        });
    }
    if !internet::enabled() {
        let reason = InternetPlay::parse(internet_play_json)
            .map(|reply| internet::unreachable(&reply, tried, None))
            .unwrap_or_else(|_| "Play over the internet is off in Nightjar's settings".into());
        return Err(InternetPollFailure {
            reason,
            another_certificate: false,
        });
    }
    let reply = InternetPlay::parse(internet_play_json).map_err(|e| InternetPollFailure {
        reason: e.to_string(),
        another_certificate: false,
    })?;
    let mut another_certificate = false;

    // Probe deduplicated WAN candidates (IPv6 before mapped external IPv4) in parallel while
    // strictly preserving IPv6 > IPv4 preference via `parallel_poll_direct_cancellable`.
    tried.ipv6 |= !reply.ipv6.is_empty();
    tried.mapped |= reply.mapped_ports && reply.external_ipv4.is_some();
    let wan_candidates = reply_candidates(&reply, direct_candidates);

    if !wan_candidates.is_empty() {
        let wan = parallel_poll_direct_cancellable(
            pool,
            &wan_candidates,
            expected_uuid,
            cert_der,
            likely_online,
            cancel,
        );
        another_certificate |= wan.another_certificate;
        if let Some(win) = wan.winner
            && let Ok(ip) = win.candidate.address.parse::<IpAddr>()
        {
            return Ok((SocketAddr::new(ip, win.candidate.port), win));
        }
        if is_cancelled() || matches!(wan.last_error, Some(PollErrorKind::Cancelled)) {
            return Err(InternetPollFailure {
                reason: "cancelled".into(),
                another_certificate,
            });
        }
    }

    if is_cancelled() {
        return Err(InternetPollFailure {
            reason: "cancelled".into(),
            another_certificate,
        });
    }
    if !allow_punch {
        return Err(InternetPollFailure {
            reason: internet::unreachable(&reply, tried, internet::so_far(uuid)),
            another_certificate,
        });
    }
    poll_through_the_path(
        pool,
        uuid,
        &reply,
        expected_uuid,
        cert_der,
        tried,
        likely_online,
        cancel,
    )
    .map_err(|mut failure| {
        failure.another_certificate |= another_certificate;
        failure
    })
}

/// Asks the PC through the punched path, waiting for it where it is not through yet.
#[allow(clippy::too_many_arguments)]
pub(super) fn poll_through_the_path(
    pool: &Arc<HostClientPool>,
    uuid: &str,
    reply: &InternetPlay,
    expected_uuid: Option<&str>,
    cert_der: Option<&[u8]>,
    tried: Tried,
    likely_online: bool,
    cancel: Option<&PollCancel>,
) -> Result<(SocketAddr, PollIpSuccess), InternetPollFailure> {
    let (addr, https_port) =
        internet::punch_for_poll(uuid, reply, tried, cancel).map_err(|reason| {
            InternetPollFailure {
                reason,
                another_certificate: false,
            }
        })?;
    let candidate = ProbeCandidate {
        slot: CandidateSlot::Remote,
        address: addr.ip().to_string(),
        port: addr.port(),
        https_port,
    };
    match poll_answer(try_poll_ip_cancellable(
        pool,
        &candidate,
        expected_uuid,
        cert_der,
        likely_online,
        cancel,
    )) {
        Ok(win) => Ok((addr, win)),
        Err(err) => {
            let another_certificate = matches!(err.kind, PollErrorKind::CertificateMismatch);
            let msg = err.message.unwrap_or_else(|| "internet poll failed".into());
            Err(InternetPollFailure {
                reason: internet::unreachable(reply, tried, Some(msg)),
                another_certificate,
            })
        }
    }
}

/// Computes the path key for an active endpoint given
/// local/manual LAN endpoints and stored `/internet-play/v1` reply.
pub fn compute_internet_path(
    host_id: &str,
    active: Option<&nightjar_policy::hosts::EndpointSlot>,
    local: Option<&nightjar_policy::hosts::EndpointSlot>,
    manual: Option<&nightjar_policy::hosts::EndpointSlot>,
    reply: Option<&InternetPlay>,
) -> Option<String> {
    let active_addr = literal_ip(&active?.address)?;
    let lan: Vec<IpAddr> = local
        .into_iter()
        .chain(manual)
        .filter_map(|ep| literal_ip(&ep.address))
        .collect();
    Some(
        internet::path_for_host(Some(host_id), active_addr, &lan, reply)
            .key()
            .to_owned(),
    )
}

/// Fetches a fresh `/internet-play/v1` reply from the host over HTTPS.
pub fn refresh_internet_play_cancellable(
    pool: &HostClientPool,
    address: &str,
    http_port: u16,
    https_port: u16,
    cert_der: &[u8],
    capabilities: &HostCapabilities,
    cancel: Option<&PollCancel>,
) -> Result<String, HostApiError> {
    if cancel.is_some_and(PollCancel::is_cancelled) {
        return Err(HostApiError::Host(Error::Cancelled));
    }
    let (client, pool_gen) = pool.take(address, http_port, https_port, Some(cert_der))?;
    let guard = if let Some(scope) = cancel {
        match scope.register(client.canceller()) {
            Some(g) => Some(g),
            None => {
                pool.give_back(address, http_port, Some(cert_der), pool_gen, client);
                return Err(HostApiError::Host(Error::Cancelled));
            }
        }
    } else {
        None
    };
    let res = client.internet_play(capabilities).map(|(raw, _)| raw);
    drop(guard);
    pool.give_back(address, http_port, Some(cert_der), pool_gen, client);
    res
}

/// Parses stored `internet_play` JSON cleanly.
pub fn parse_internet_reply(raw: Option<&str>) -> Option<InternetPlay> {
    raw.and_then(|text| InternetPlay::parse(text).ok())
}

/// Builds the ordered poll candidate addresses for a Desktop host entry.
///
/// Pinned addresses poll alone; otherwise active + other non-remote addresses run before
/// IPv6, stored remote, and mapped IPv4 internet candidates.
pub fn desktop_poll_addresses(
    shared: &SharedHostFields,
    reply: Option<&InternetPlay>,
) -> Vec<String> {
    if let Some(pinned) = &shared.pinned_address {
        return vec![pinned.clone()];
    }
    let remote = shared.remote_address.as_ref();
    let mut addresses: Vec<String> = std::iter::once(&shared.address)
        .chain(&shared.other_addresses)
        .filter(|a| !a.is_empty() && Some(*a) != remote)
        .cloned()
        .collect();

    let mut away: Vec<String> = Vec::new();
    if let Some(reply) = reply {
        away.extend(reply.ipv6.iter().map(ToString::to_string));
    }
    away.extend(remote.cloned());
    if let Some(mapped) = reply
        .filter(|r| r.mapped_ports)
        .and_then(|r| r.external_ipv4)
    {
        away.push(mapped.to_string());
    }
    for address in away {
        if !address.is_empty() && !addresses.contains(&address) {
            addresses.push(address);
        }
    }
    addresses
}

/// Whether `address` reaches a Desktop host from outside its home network.
pub fn away_address(
    shared: &SharedHostFields,
    reply: Option<&InternetPlay>,
    address: &str,
) -> bool {
    if shared.remote_address.as_deref() == Some(address) {
        return true;
    }
    let Ok(ip) = address.parse::<IpAddr>() else {
        return false;
    };
    if internet::is_tunnel(ip) {
        return true;
    }
    reply.is_some_and(|r| match ip {
        IpAddr::V6(ip6) => r.ipv6.contains(&ip6),
        IpAddr::V4(ip4) => r.external_ipv4 == Some(ip4),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pc_is_at_home_on_every_kind_of_home_network() {
        // The one public IPv6 address on this device's own link.
        let neighbour: IpAddr = "2001:db8:1::20".parse().unwrap();
        for (host, home) in [
            ("192.168.1.20", true),
            ("169.254.7.7", true),
            ("fd12::20", true),
            ("fe80::20%3", true),
            ("[fe80::20%wlan0]", true),
            ("2001:db8:1::20", true),
            ("[2001:db8:1::20]", true),
            // Somewhere else on the internet, or through a VPN.
            ("2001:db8:2::20", false),
            ("203.0.113.20", false),
            ("100.101.102.103", false),
            ("fd7a:115c:a1e0::20", false),
            // Play over the internet's own tunnel.
            ("127.77.0.2", false),
        ] {
            assert_eq!(is_at_home_with(host, |ip| ip == neighbour), home, "{host}");
        }
    }

    #[test]
    fn a_pc_gives_its_details_at_home_and_through_a_vpn_but_nowhere_else() {
        for (host, gives) in [
            ("192.168.1.20", true),
            ("100.101.102.103", true),
            ("fd7a:115c:a1e0::20", true),
            ("[fd7a:115c:a1e0::20]", true),
            ("203.0.113.20", false),
            ("127.78.0.2", false),
            ("definitely-invalid.invalid", false),
        ] {
            assert_eq!(gives_details_at(host), gives, "{host}");
        }
    }

    #[test]
    fn only_another_network_than_the_pcs_reads_as_away() {
        let from = |own: Option<&str>, addresses: &[&str]| {
            let own: Option<IpAddr> = own.map(|own| own.parse().unwrap());
            whereabouts_with(addresses.iter().copied(), |remote| {
                own.filter(|own| own.is_ipv4() == remote.is_ipv4())
            })
        };
        let pc = ["192.168.50.20", "100.101.102.103"];
        assert_eq!(from(Some("10.20.30.5"), &pc), Whereabouts::Away);
        assert_eq!(from(Some("192.168.50.37"), &pc), Whereabouts::MaybeHome);
        assert_eq!(from(None, &pc), Whereabouts::NoNetwork);
        // Mobile data without IPv4 of its own.
        assert_eq!(from(Some("2001:db8:7::5"), &pc), Whereabouts::Away);
        assert_eq!(
            from(Some("2001:db8:7::5"), &["2001:db8:7::20"]),
            Whereabouts::MaybeHome
        );
        // Neither a name nor a VPN's address says where the PC's home is.
        for unknown in ["pc.local", "100.101.102.103"] {
            let at = from(Some("10.20.30.5"), &[unknown]);
            assert_eq!(at, Whereabouts::MaybeHome, "{unknown}");
        }
        // A friend's PC was only ever met over the internet.
        for friend in ["127.78.1.2", "203.0.113.5", "2001:4860::5"] {
            let at = from(Some("192.168.50.37"), &[friend]);
            assert_eq!(at, Whereabouts::Away, "{friend}");
        }
    }

    #[test]
    fn a_subnet_sweep_stays_inside_a_slash24_or_smaller() {
        let local: std::net::Ipv4Addr = "192.168.1.57".parse().unwrap();
        let swept = subnet_probe_addresses(local, 24);
        assert_eq!(swept.len(), 253);
        assert_eq!(
            swept[0],
            "192.168.1.1".parse::<std::net::Ipv4Addr>().unwrap()
        );
        assert_eq!(
            *swept.last().unwrap(),
            "192.168.1.254".parse::<std::net::Ipv4Addr>().unwrap()
        );
        assert!(!swept.contains(&local));
        // A /25 sweeps only its own half.
        let half = subnet_probe_addresses(local, 25);
        assert_eq!(half.len(), 125);
        assert!(!half.iter().any(|ip| ip.octets()[3] >= 128));
        // Wider subnets, a point-to-point /31 and a host route are never swept.
        for prefix in [8, 16, 23, 31, 32] {
            assert!(
                subnet_probe_addresses(local, prefix).is_empty(),
                "prefix {prefix}"
            );
        }
    }
}
