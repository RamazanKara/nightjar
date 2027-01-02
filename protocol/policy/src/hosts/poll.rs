//! Pure host reachability polling policies, cadence constants, candidate slot precedence,
//! port reuse rules, when the path over the internet starts ([`path_plan`]), and unpair
//! certificate clearing decisions shared across Nightjar Android and Desktop.

use std::net::{IpAddr, Ipv6Addr};

use serde::{Deserialize, Serialize};

use super::address::{
    DEFAULT_HTTP_PORT, EndpointSlot, HostSlots, is_overlay_ip, is_site_local_ip, public_ipv4,
};

/// Interval between consecutive serverinfo polls on Android (`ComputerManagerService`).
pub const SERVERINFO_POLL_PERIOD_MS: u64 = 1_500;
/// Maximum age before previously polled reachability resets to [`HostReachState::Unknown`].
pub const POLL_DATA_TTL_MS: u64 = 30_000;
/// Number of consecutive failures before an online host transitions to [`HostReachState::Offline`].
pub const OFFLINE_POLL_TRIES: u32 = 3;
/// Number of consecutive failures before an initial/unknown host transitions to [`HostReachState::Offline`].
pub const INITIAL_POLL_TRIES: u32 = 2;
/// App list polling cadence once an app list has been received.
pub const APPLIST_POLL_PERIOD_MS: u64 = 30_000;
/// App list retry cadence before the first app list is received.
pub const APPLIST_RETRY_PERIOD_MS: u64 = 2_000;
/// Number of consecutive empty app list XML responses accepted as genuinely empty.
pub const EMPTY_APPLIST_THRESHOLD: u32 = 3;
/// Minimum interval between re-reading `/internet-play/v1` while on LAN.
pub const INTERNET_PLAY_READ_INTERVAL_MS: u64 = 600_000;
/// How soon to read `/internet-play/v1` again while the host says joined networks are not online yet.
pub const INTERNET_PLAY_RETRY_INTERVAL_MS: u64 = 15_000;
/// Consecutive failed polls after which WAN candidates filtered out for an active VPN are
/// re-admitted: the LAN candidates have had their chances, and egress through the VPN is
/// what the filtered polls were already doing.
pub const VPN_WAN_RETRY_FAILURES: u32 = 3;

/// Host reachability state shared across Desktop and Android.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostReachState {
    #[default]
    Unknown,
    Online,
    Offline,
}

/// Per-host polling state machine (clock-free: callers pass `now_ms`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollTupleState {
    pub state: HostReachState,
    pub last_successful_poll_ms: u64,
    pub has_polled_successfully: bool,
    pub offline_count: u32,
    /// Consecutive failed polls, reset on success. Unlike `offline_count` it keeps counting
    /// past the offline transition, so the VPN re-admission ([`VPN_WAN_RETRY_FAILURES`])
    /// can tell a host that just missed a few polls from one that has failed for a while.
    #[serde(default)]
    pub consecutive_poll_failures: u32,
    /// Failed polls in a row since polling began anew or the network changed, for [`path_plan`]:
    /// what failed before says nothing about this start.
    #[serde(default)]
    pub failed_rounds: u32,
    pub consecutive_empty_applist: u32,
    pub removed: bool,
}

impl PollTupleState {
    /// Whether the cached poll state has expired at `now_ms` and should reset to `Unknown`.
    pub fn is_ttl_expired(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.last_successful_poll_ms) > POLL_DATA_TTL_MS
    }

    /// Enforces [`POLL_DATA_TTL_MS`] on start of polling, resetting state to `Unknown` when stale.
    pub fn enforce_ttl(&mut self, now_ms: u64) {
        if self.is_ttl_expired(now_ms) {
            self.state = HostReachState::Unknown;
            self.failed_rounds = 0;
        }
    }

    /// Whether a poll is due at `now_ms`.
    pub fn is_poll_due(&self, now_ms: u64, force: bool) -> bool {
        if self.removed {
            return false;
        }
        force
            || !self.has_polled_successfully
            || now_ms.saturating_sub(self.last_successful_poll_ms) >= SERVERINFO_POLL_PERIOD_MS
    }

    /// Records a successful poll at `now_ms`, clearing `offline_count`.
    pub fn record_poll_success(&mut self, now_ms: u64) {
        self.state = HostReachState::Online;
        self.last_successful_poll_ms = now_ms;
        self.has_polled_successfully = true;
        self.offline_count = 0;
        self.consecutive_poll_failures = 0;
        self.failed_rounds = 0;
    }

    /// Records a failed poll. Returns `true` when the failure threshold has been reached and the
    /// host transitions to [`HostReachState::Offline`].
    ///
    /// Matches Android `ComputerManagerService::runPoll`: while `offline_count < tries`, returns
    /// `false` and increments `offline_count`; once `offline_count >= tries`, sets `Offline` and
    /// returns `true`.
    pub fn record_poll_failure(&mut self, initial: bool) -> bool {
        self.consecutive_poll_failures = self.consecutive_poll_failures.saturating_add(1);
        self.failed_rounds = self.failed_rounds.saturating_add(1);
        let tries = if initial {
            INITIAL_POLL_TRIES
        } else {
            OFFLINE_POLL_TRIES
        };
        if self.offline_count < tries {
            self.offline_count += 1;
            return false;
        }
        self.state = HostReachState::Offline;
        true
    }
}

/// Which address slot produced a [`ProbeCandidate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CandidateSlot {
    Local,
    Manual,
    Ipv6,
    Remote,
    Pinned,
}

/// A concrete `(address, port)` probe candidate in precedence order with an optional cached HTTPS port.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeCandidate {
    pub slot: CandidateSlot,
    pub address: String,
    pub port: u16,
    pub https_port: u16,
}

/// Returns `known_https_port` if the host is currently online at `active_http_port` matching
/// `candidate_port`, else `0` (forcing HTTPS port discovery via HTTP `serverinfo`).
pub fn port_matches_active_address(
    active_online: bool,
    active_http_port: Option<u16>,
    candidate_port: u16,
    known_https_port: u16,
) -> u16 {
    if active_online && active_http_port == Some(candidate_port) {
        known_https_port
    } else {
        0
    }
}

/// Builds the deduplicated list of direct probe candidates in precedence order.
///
/// If `slots.pinned` is set, returns only `[Pinned]`. Otherwise orders
/// `[Local, Manual, Ipv6, Remote]` and deduplicates by `(address, port)`.
pub fn probe_plan(
    slots: &HostSlots,
    active_online: bool,
    active_http_port: Option<u16>,
    known_https_port: u16,
) -> Vec<ProbeCandidate> {
    if let Some(pinned) = &slots.pinned {
        return vec![ProbeCandidate {
            slot: CandidateSlot::Pinned,
            address: pinned.address.clone(),
            port: pinned.port,
            https_port: port_matches_active_address(
                active_online,
                active_http_port,
                pinned.port,
                known_https_port,
            ),
        }];
    }
    let ordered = [
        (CandidateSlot::Local, &slots.local),
        (CandidateSlot::Manual, &slots.manual),
        (CandidateSlot::Ipv6, &slots.ipv6),
        (CandidateSlot::Remote, &slots.remote),
    ];
    let mut plan: Vec<ProbeCandidate> = Vec::with_capacity(4);
    for (slot, maybe) in ordered {
        let Some(ep) = maybe else { continue };
        if plan
            .iter()
            .any(|p| p.address == ep.address && p.port == ep.port)
        {
            continue;
        }
        plan.push(ProbeCandidate {
            slot,
            address: ep.address.clone(),
            port: ep.port,
            https_port: port_matches_active_address(
                active_online,
                active_http_port,
                ep.port,
                known_https_port,
            ),
        });
    }
    plan
}

/// Builds a direct probe plan like [`probe_plan`] and also includes extra saved endpoints from
/// `other_addresses` (supporting 3+ endpoints such as LAN + Tailscale + WAN without clobbering).
///
/// When `slots.pinned` is set, only `[Pinned]` is probed (extra addresses are skipped).
pub fn probe_plan_with_extras(
    slots: &HostSlots,
    other_addresses: &[String],
    default_port: u16,
    active_online: bool,
    active_http_port: Option<u16>,
    known_https_port: u16,
) -> Vec<ProbeCandidate> {
    let mut plan = probe_plan(slots, active_online, active_http_port, known_https_port);
    if slots.pinned.is_some() || other_addresses.is_empty() {
        return plan;
    }
    let port = if default_port != 0 {
        default_port
    } else {
        DEFAULT_HTTP_PORT
    };
    let https_port =
        port_matches_active_address(active_online, active_http_port, port, known_https_port);
    for raw in other_addresses {
        let Some(ep) = EndpointSlot::new(raw, port) else {
            continue;
        };
        if plan
            .iter()
            .any(|p| p.address == ep.address && p.port == ep.port)
        {
            continue;
        }
        let slot = if ep.address.contains(':') {
            CandidateSlot::Ipv6
        } else if public_ipv4(&ep.address).is_some() {
            CandidateSlot::Remote
        } else {
            CandidateSlot::Manual
        };
        plan.push(ProbeCandidate {
            slot,
            address: ep.address,
            port: ep.port,
            https_port,
        });
    }
    plan
}

/// Builds a direct probe plan like [`probe_plan_with_extras`] and appends host-reported system
/// VPN addresses (`host_vpn_addresses`) after home and extra addresses so home addresses always
/// retain priority in the race while VPN addresses are still probed without waiting.
///
/// When `slots.pinned` is set, only `[Pinned]` is probed.
pub fn probe_plan_with_host_vpn(
    slots: &HostSlots,
    other_addresses: &[String],
    host_vpn_addresses: &[String],
    default_port: u16,
    active_online: bool,
    active_http_port: Option<u16>,
    known_https_port: u16,
) -> Vec<ProbeCandidate> {
    let mut plan = probe_plan_with_extras(
        slots,
        other_addresses,
        default_port,
        active_online,
        active_http_port,
        known_https_port,
    );
    if slots.pinned.is_some() || host_vpn_addresses.is_empty() {
        return plan;
    }
    let port = if default_port != 0 {
        default_port
    } else {
        DEFAULT_HTTP_PORT
    };
    let https_port =
        port_matches_active_address(active_online, active_http_port, port, known_https_port);
    for raw in host_vpn_addresses {
        let Some(ep) = EndpointSlot::new(raw, port) else {
            continue;
        };
        if plan
            .iter()
            .any(|p| p.address == ep.address && p.port == ep.port)
        {
            continue;
        }
        let slot = if ep.address.contains(':') {
            CandidateSlot::Ipv6
        } else if public_ipv4(&ep.address).is_some() {
            CandidateSlot::Remote
        } else {
            CandidateSlot::Manual
        };
        plan.push(ProbeCandidate {
            slot,
            address: ep.address,
            port: ep.port,
            https_port,
        });
    }
    plan
}

fn is_wan_ipv6(address: &str) -> bool {
    let trimmed = address.trim();
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let without_scope = unbracketed.split_once('%').map_or(unbracketed, |(a, _)| a);
    let Ok(ip) = without_scope.parse::<Ipv6Addr>() else {
        return false;
    };
    let ip_addr = IpAddr::V6(ip);
    let is_link_local = (ip.segments()[0] & 0xffc0) == 0xfe80;
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !is_link_local
        && !is_site_local_ip(ip_addr)
        && !is_overlay_ip(ip_addr)
}

const INTERNAL_DNS_SUFFIXES: &[&str] = &[
    ".local",
    ".localhost",
    ".ts.net",
    ".fritz.box",
    ".home.arpa",
    ".lan",
    ".home",
    ".internal",
    ".localdomain",
];

/// Whether a stored address is a public IP or an external DNS name.
pub fn is_wan_address(address: &str) -> bool {
    let trimmed = address.trim();
    if trimmed.is_empty() {
        return false;
    }
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let without_scope = unbracketed.split_once('%').map_or(unbracketed, |(a, _)| a);
    if let Ok(ip) = without_scope.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(_) => public_ipv4(without_scope).is_some(),
            IpAddr::V6(_) => is_wan_ipv6(without_scope),
        };
    }
    let host = without_scope.trim_end_matches('.').to_ascii_lowercase();
    !(host.is_empty()
        || host == "localhost"
        || !host.contains('.')
        || INTERNAL_DNS_SUFFIXES.iter().any(|sfx| host.ends_with(sfx)))
}

/// Whether `candidate` targets a public WAN address (`Remote`, global public IPv6, or a
/// `Manual` public IP or external DNS hostname such as DDNS). Explicit [`CandidateSlot::Pinned`]
/// endpoints and internal/VPN DNS names (`.ts.net`, `.fritz.box`, `.home.arpa`, `.local`, etc.)
/// are never treated as unsolicited WAN probes.
pub fn is_wan_candidate(candidate: &ProbeCandidate) -> bool {
    match candidate.slot {
        CandidateSlot::Remote => true,
        CandidateSlot::Ipv6 => is_wan_ipv6(&candidate.address),
        CandidateSlot::Manual => is_wan_address(&candidate.address),
        CandidateSlot::Local | CandidateSlot::Pinned => false,
    }
}

/// Whether `plan` contains at least one non-WAN candidate (`Local`, private/internal `Manual`,
/// `Pinned`, or private/overlay/link-local `Ipv6`).
pub fn has_non_wan_candidate(plan: &[ProbeCandidate]) -> bool {
    plan.iter().any(|c| !is_wan_candidate(c))
}

/// Whether WAN candidates filtered out for an active VPN are tried again, after
/// `consecutive_poll_failures` failed polls in a row found nothing on the LAN candidates:
/// the traffic leaves through the VPN either way, so re-admitting them leaks nothing the
/// filtered polls did not already send through it.
pub fn vpn_wan_re_admitted(consecutive_poll_failures: u32) -> bool {
    consecutive_poll_failures >= VPN_WAN_RETRY_FAILURES
}

/// Filters out public WAN candidates (`CandidateSlot::Remote`, global public IPv6, and
/// `Manual` public IPs or external DDNS hostnames) when an OS VPN is active and the host
/// already has at least one non-WAN candidate.
///
/// Preserves explicit [`CandidateSlot::Pinned`] candidates, preserves WAN candidates when
/// they are the host's only configured addresses (e.g. a remote-only host reached under an
/// Android ad-blocker or commercial VPN), and preserves WAN candidates while the host's
/// currently active online endpoint is already a WAN address.
pub fn filter_probe_plan_for_vpn(
    plan: Vec<ProbeCandidate>,
    vpn_active: bool,
    active_online_address: Option<&str>,
) -> Vec<ProbeCandidate> {
    filter_probe_plan_for_vpn_with_failures(plan, vpn_active, active_online_address, 0)
}

/// Like [`filter_probe_plan_for_vpn`], but re-admits the WAN candidates once
/// `consecutive_poll_failures` reaches [`VPN_WAN_RETRY_FAILURES`] (see
/// [`vpn_wan_re_admitted`]): a host whose LAN candidates keep failing under a VPN is on
/// another network, and only the WAN candidates can still reach it.
pub fn filter_probe_plan_for_vpn_with_failures(
    mut plan: Vec<ProbeCandidate>,
    vpn_active: bool,
    active_online_address: Option<&str>,
    consecutive_poll_failures: u32,
) -> Vec<ProbeCandidate> {
    if vpn_wan_re_admitted(consecutive_poll_failures) {
        return plan;
    }
    if !vpn_active || plan.iter().any(|c| c.slot == CandidateSlot::Pinned) {
        return plan;
    }
    if !has_non_wan_candidate(&plan) {
        return plan;
    }
    if let Some(active) = active_online_address
        && plan
            .iter()
            .any(|c| is_wan_candidate(c) && c.address.eq_ignore_ascii_case(active))
    {
        return plan;
    }
    plan.retain(|c| !is_wan_candidate(c));
    plan
}

/// Where this device is, as far as its own network interfaces tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Whereabouts {
    /// No network leads anywhere: nothing is looked for over the internet yet.
    NoNetwork,
    /// On the PC's network, or on one that looks like it, or nothing is known of the PC's.
    #[default]
    MaybeHome,
    /// On another network than the PC's.
    Away,
}

/// What a round of polls does about the punched path over the internet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PathPlan {
    /// Starts it beside the PC's own addresses, which get [`PATH_HEAD_START_MS`] first. The round
    /// does not wait for it, so a PC that is off reads as offline as soon as one without it.
    pub beside: bool,
    /// Starts it, or joins the one on its way, once every address failed, and waits for it.
    pub waits: bool,
}

/// How long the PC's own addresses get to answer before the path over the internet starts beside
/// them. The first answer at any of them ends the path, whatever the others do. A PC that answers
/// within this time, directly, through a VPN or at a forwarded port, is reached without a word to
/// any server on the internet. One that takes longer is not: the servers are asked then.
pub const PATH_HEAD_START_MS: u64 = 1_000;

/// What the round does that starts now: `state` and `failed_rounds` (in a row) are those before it.
/// A PC that reads as offline, or is reached through the path already, is worth the wait for it.
/// Before that the path only runs beside: from the first round away from home, and from the second
/// where the network does not tell (many homes use the same few address ranges). `whereabouts` is
/// asked only where it decides.
pub fn path_plan(
    state: HostReachState,
    failed_rounds: u32,
    active_is_tunnel: bool,
    whereabouts: impl FnOnce() -> Whereabouts,
) -> PathPlan {
    let waits = state == HostReachState::Offline || active_is_tunnel;
    let beside = !waits
        && match (state, failed_rounds) {
            (HostReachState::Unknown, 0) => whereabouts() == Whereabouts::Away,
            (HostReachState::Unknown, _) => whereabouts() != Whereabouts::NoNetwork,
            // One lost answer at home is no reason to look elsewhere.
            (HostReachState::Online, 1..) => whereabouts() == Whereabouts::Away,
            (HostReachState::Online, 0) | (HostReachState::Offline, _) => false,
        };
    PathPlan { beside, waits }
}

/// Whether a host's pinned certificate should be cleared when `serverinfo` reports not paired.
///
/// Only the pinned host's own authoritative response (not plain HTTP fallback and not another
/// certificate) clears the stored pairing.
pub fn should_clear_cert_on_unpair(
    pair_state_paired: bool,
    info_path_plain: bool,
    same_cert: bool,
) -> bool {
    !pair_state_paired && !info_path_plain && same_cert
}

/// Whether `/internet-play/v1` should be refreshed from the host at `now_ms`.
pub fn is_internet_play_read_due(last_read_ms: Option<u64>, now_ms: u64) -> bool {
    is_internet_play_read_due_with_pending(last_read_ms, false, now_ms)
}

/// [`is_internet_play_read_due`], retrying sooner while the host's joined networks are still pending.
pub fn is_internet_play_read_due_with_pending(
    last_read_ms: Option<u64>,
    pending: bool,
    now_ms: u64,
) -> bool {
    let interval = if pending {
        INTERNET_PLAY_RETRY_INTERVAL_MS
    } else {
        INTERNET_PLAY_READ_INTERVAL_MS
    };
    match last_read_ms {
        None => true,
        Some(last) => now_ms.saturating_sub(last) >= interval,
    }
}

/// Next sleep delay in milliseconds for app list polling.
pub fn next_applist_interval_ms(received_app_list: bool) -> u64 {
    if received_app_list {
        APPLIST_POLL_PERIOD_MS
    } else {
        APPLIST_RETRY_PERIOD_MS
    }
}

/// Evaluates whether an app list XML payload should be accepted and published.
///
/// Non-empty lists reset `empty_count` to `0` and return `true`. Empty parsed lists increment
/// `empty_count` and return `true` only once [`EMPTY_APPLIST_THRESHOLD`] is reached. Empty raw
/// XML always returns `false`.
pub fn accept_applist_response(
    non_empty_xml: bool,
    apps_empty: bool,
    empty_count: &mut u32,
) -> bool {
    if !non_empty_xml {
        return false;
    }
    if !apps_empty {
        *empty_count = 0;
        return true;
    }
    *empty_count += 1;
    *empty_count >= EMPTY_APPLIST_THRESHOLD
}

/// Structured failure classification for a single address poll attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PollErrorKind {
    CertificateMismatch,
    UuidMismatch { expected: String, actual: String },
    Unreachable,
    Malformed,
    Http(u16),
    Cancelled,
}

/// Structured result of polling a host across direct and internet paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollOutcome {
    pub reached: bool,
    pub active_slot: Option<CandidateSlot>,
    pub active_endpoint: Option<EndpointSlot>,
    pub another_certificate: bool,
    pub error: Option<PollErrorKind>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vpn_filters_manual_ddns_hostname_but_keeps_local_lan_and_internal_vpn_dns() {
        let slots = HostSlots {
            local: EndpointSlot::new("192.168.178.20", DEFAULT_HTTP_PORT),
            manual: EndpointSlot::new("abc12345.myfritz.net", DEFAULT_HTTP_PORT),
            ..Default::default()
        };
        let plan = probe_plan(&slots, false, None, 0);
        let filtered = filter_probe_plan_for_vpn(plan, true, None);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].address, "192.168.178.20");

        // Internal/VPN DNS names (mDNS, Tailscale MagicDNS, FRITZ!Box, home.arpa, .lan) are
        // non-WAN so they remain active over VPN while public Remote candidates are stripped.
        for internal in [
            "gaming-pc.local",
            "gaming-pc.tail1234.ts.net",
            "gaming-pc.fritz.box",
            "gaming-pc.home.arpa",
            "gaming-pc.lan",
        ] {
            let internal_slots = HostSlots {
                manual: EndpointSlot::new(internal, DEFAULT_HTTP_PORT),
                remote: EndpointSlot::new("84.132.10.20", DEFAULT_HTTP_PORT),
                ..Default::default()
            };
            let kept =
                filter_probe_plan_for_vpn(probe_plan(&internal_slots, false, None, 0), true, None);
            assert_eq!(kept.len(), 1, "{internal} should remain over VPN");
            assert_eq!(kept[0].address, internal);
        }
    }

    #[test]
    fn vpn_preserves_explicit_pinned_and_remote_only_hosts() {
        let pinned_public = HostSlots {
            local: EndpointSlot::new("192.168.178.20", DEFAULT_HTTP_PORT),
            pinned: EndpointSlot::new("84.132.10.20", DEFAULT_HTTP_PORT),
            ..Default::default()
        };
        let kept_pinned =
            filter_probe_plan_for_vpn(probe_plan(&pinned_public, false, None, 0), true, None);
        assert_eq!(kept_pinned.len(), 1);
        assert_eq!(kept_pinned[0].slot, CandidateSlot::Pinned);
        assert_eq!(kept_pinned[0].address, "84.132.10.20");

        // Remote-only host (no LAN/internal candidate) stays reachable under ad-blocker/commercial VPNs.
        let wan_only = HostSlots {
            manual: EndpointSlot::new("93.184.216.34", DEFAULT_HTTP_PORT),
            ipv6: EndpointSlot::new("2a02:8109::5", DEFAULT_HTTP_PORT),
            remote: EndpointSlot::new("84.132.10.20", DEFAULT_HTTP_PORT),
            ..Default::default()
        };
        let plan = probe_plan(&wan_only, false, None, 0);
        assert_eq!(plan.len(), 3);
        assert_eq!(filter_probe_plan_for_vpn(plan, true, None).len(), 3);
    }

    #[test]
    fn repeated_lan_failures_under_vpn_re_admit_wan_candidates() {
        let slots = HostSlots {
            local: EndpointSlot::new("192.168.178.20", DEFAULT_HTTP_PORT),
            remote: EndpointSlot::new("84.132.10.20", DEFAULT_HTTP_PORT),
            ..Default::default()
        };
        let plan = |failures: u32| {
            filter_probe_plan_for_vpn_with_failures(
                probe_plan(&slots, false, None, 0),
                true,
                None,
                failures,
            )
        };
        // Before the threshold the VPN filter still holds the WAN candidate back.
        assert!(!vpn_wan_re_admitted(VPN_WAN_RETRY_FAILURES - 1));
        assert_eq!(plan(VPN_WAN_RETRY_FAILURES - 1).len(), 1);
        // After repeated failures the WAN candidate is tried again.
        assert!(vpn_wan_re_admitted(VPN_WAN_RETRY_FAILURES));
        let readmitted = plan(VPN_WAN_RETRY_FAILURES);
        assert_eq!(readmitted.len(), 2);
        assert!(readmitted.iter().any(|c| c.address == "84.132.10.20"));
        assert_eq!(plan(VPN_WAN_RETRY_FAILURES + 5).len(), 2);
    }

    #[test]
    fn consecutive_poll_failures_count_past_offline_and_reset_on_success() {
        let mut tuple = PollTupleState::default();
        tuple.record_poll_success(1_000);
        for _ in 0..5 {
            tuple.record_poll_failure(false);
        }
        assert_eq!(tuple.state, HostReachState::Offline);
        assert_eq!(tuple.consecutive_poll_failures, 5);
        tuple.record_poll_success(2_000);
        assert_eq!(tuple.consecutive_poll_failures, 0);
        assert_eq!(tuple.state, HostReachState::Online);
    }
}
