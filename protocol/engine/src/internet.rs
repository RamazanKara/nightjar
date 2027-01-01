//! Reaching a host from outside its network, shared by desktop and Android: the paths in order
//! (local network, IPv6, a forwarded IPv4 port, a punched path), one tunnel per host, and the
//! words for the path in use and for when none works.
//!
//! The direct paths are plain addresses, tried by the caller's own probe (a serverinfo request).
//! The punched path starts a [`ClientTunnel`] that binds the host's ports on a loopback address
//! of this device; the caller then talks to that address exactly as to the host, so streams,
//! pairing pins and Moonlight's engine stay as they are.

use crate::hosts::cancel::PollCancel;
use crate::http::InternetPlay;
use nightjar_policy::away::PathFailure;
use nightjar_policy::hosts::PATH_HEAD_START_MS;
use rubylight_traverse::{
    client::{
        BOTH_SYMMETRIC, CONNECT_WAIT, ClientConfig, ClientTunnel, PC_SILENT, RECORD_NOT_FOUND,
        RECORD_NOT_STORED, Status, UDP_BLOCKED,
    },
    overlay::Destination,
    path::{self, Path},
};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub use rubylight_traverse::path::{Outcome, Path as InternetPath, failure_message};

/// How long the punched path may take to come up: as long as the tunnel itself may take (the
/// DHT lookups, the host's next look for this device's record and the punching), and a little
/// more, so the tunnel's own words for a failure come through rather than a timeout.
pub const PUNCH_WAIT: Duration = Duration::from_secs(CONNECT_WAIT.as_secs() + 5);

/// How long after a punched path failed it is not tried again: a PC that is off would
/// otherwise have the DHT asked on every poll.
pub const RETRY_AFTER: Duration = Duration::from_secs(60);

struct Entry {
    tunnel: ClientTunnel,
    started: Instant,
    retired: bool,
    selected: Option<Destination>,
    /// Started by [`start_beside`], and nobody waited for it since: [`end_beside`] ends it.
    beside: bool,
}

impl Entry {
    fn cooling_down(&self, now: Instant) -> bool {
        now.duration_since(self.tunnel.retry_since().unwrap_or(self.started)) < RETRY_AFTER
    }
}

static TUNNELS: LazyLock<Mutex<HashMap<String, Entry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The path to each host that was last started beside a round, and when.
static STARTED_BESIDE: LazyLock<Mutex<HashMap<String, (Instant, ClientTunnel)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

const HEAD_START: Duration = Duration::from_millis(PATH_HEAD_START_MS);

/// Whether a path asks the servers it needs. This crate's own tests start paths from whole polls,
/// and ask nobody on the internet.
static ASKS_SERVERS: AtomicBool = AtomicBool::new(!cfg!(test));

/// The same for the tests of the crates that build on this one.
#[doc(hidden)]
pub fn ask_no_servers() {
    ASKS_SERVERS.store(false, Ordering::Release);
}

/// This device's "Play over the internet" setting; off until the app says otherwise.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Takes in the setting; turning it off ends every tunnel.
pub fn set_enabled(on: bool) {
    if !ENABLED.swap(on, Ordering::AcqRel) || on {
        return;
    }
    stop_all();
}

/// Whether this device may look up and punch paths.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

#[cfg(test)]
static TEST_ENABLED_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub(crate) struct TestEnabledGuard {
    prev: bool,
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for TestEnabledGuard {
    fn drop(&mut self) {
        set_enabled(self.prev);
    }
}

/// Serializes tests that toggle the global [`ENABLED`] flag and restores the prior state on drop.
#[cfg(test)]
pub(crate) fn test_lock_enabled(on: bool) -> TestEnabledGuard {
    let lock = TEST_ENABLED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev = enabled();
    set_enabled(on);
    TestEnabledGuard { prev, _lock: lock }
}

const NOT_IN_TIME: &str = "the PC did not answer in time";
const SILENT_ON_THE_PATH: &str = "the PC did not answer over the direct path";
const INTERNET_PLAY_OFF: &str = "Play over the internet is off in Nightjar's settings";
const STILL_LOOKING: &str = "still looking for the PC";
const NOT_TRIED_YET: &str = "not tried yet";

/// The tunnel to `host_id`, started from `info` unless one is already up or on its way.
pub fn tunnel(host_id: &str, info: &InternetPlay) -> Result<ClientTunnel, String> {
    tunnel_with(host_id, info, std::convert::identity)
}

fn tunnel_with(
    host_id: &str,
    info: &InternetPlay,
    configure: impl FnOnce(ClientConfig) -> ClientConfig,
) -> Result<ClientTunnel, String> {
    reserve_tunnel(host_id, info, None, false, None, configure)
}

/// Starts the path to `host_id` beside a round that asks the host's own addresses, and returns at
/// once: nobody waits for it, and the addresses get [`PATH_HEAD_START_MS`] before it sends
/// anything. Does nothing without this device's key, while a path is up or on its way, or for
/// [`RETRY_AFTER`] after the last one failed or was started here: opening and closing the app over
/// and over asks no server more often than waiting for the path does. A private destination that
/// came online after discovery failed can still be tried once. One that ended within its head
/// start asked nobody and does not count: Android names the network once more right after a start,
/// which ends every path.
pub fn start_beside(host_id: &str, info: &InternetPlay, poll: &PollCancel) {
    if info.enabled {
        let _ = reserve_tunnel(host_id, info, Some(poll), true, None, |config| {
            ClientConfig {
                head_start: HEAD_START,
                ..config
            }
        });
    }
}

/// Ends a path that still runs beside the rounds: the host answered at one of its own addresses, or
/// no more rounds follow. One that a round waits for or came through on stays.
pub fn end_beside(host_id: &str) {
    cancel_attempt(host_id, |entry| entry.beside);
}

/// How the punched path to `host_id` stands, for the words of a round that does not wait for it
/// ([`unreachable`]). None while it was not tried.
pub fn so_far(host_id: &str) -> Option<String> {
    let tunnels = TUNNELS.lock().unwrap();
    let entry = tunnels.get(host_id).filter(|entry| !entry.retired)?;
    match entry.tunnel.status() {
        Status::LookingUp | Status::Punching | Status::Connected { .. } => {
            Some(STILL_LOOKING.into())
        }
        Status::Failed(reason) => Some(reason),
        Status::Stopped => None,
    }
}

fn reserve_tunnel(
    host_id: &str,
    info: &InternetPlay,
    poll: Option<&PollCancel>,
    beside: bool,
    selected: Option<&Destination>,
    configure: impl FnOnce(ClientConfig) -> ClientConfig,
) -> Result<ClientTunnel, String> {
    let secret = info.secret.ok_or_else(|| {
        "connect once on the PC's network with Play over the internet on".to_owned()
    })?;
    if !enabled() {
        return Err(INTERNET_PLAY_OFF.into());
    }
    // Publish before a worker can bind ports. A simultaneous renewal can
    // then retire this attempt even if its caller is delayed during launch.
    let (tunnel, launch, expired) = {
        let mut tunnels = TUNNELS.lock().unwrap();
        // A poll may still have been trying direct addresses when the PC
        // renewed its credentials. Check before both reuse and reservation,
        // under the same lock as retire_for_invite, even for an empty slot.
        if poll.is_some_and(PollCancel::is_cancelled) {
            return Err("cancelled".into());
        }
        if !enabled() {
            return Err(INTERNET_PLAY_OFF.into());
        }
        let mut retry = None;
        if let Some(entry) = tunnels.get_mut(host_id).filter(|entry| !entry.retired) {
            // An explicit Tailscale launch cannot inherit an unrelated
            // automatic path or a failed public lookup's retry delay.
            let matches = selected.is_none_or(|target| {
                entry.selected.as_ref() == Some(target)
                    || matches!(entry.tunnel.status(), Status::Connected { peer, .. } if target.carries(peer))
            });
            if matches && entry.tunnel.is_active() {
                // Whoever waits for it keeps it.
                entry.beside &= beside;
                return Ok(entry.tunnel.clone());
            }
            if selected.is_none() && entry.cooling_down(Instant::now()) {
                retry = Some(&entry.tunnel);
            }
        }
        let mut started = STARTED_BESIDE.lock().unwrap();
        let asked_lately = |(at, last): &(Instant, ClientTunnel)| {
            let sent = |ended: Instant| ended.duration_since(*at) >= HEAD_START;
            at.elapsed() < RETRY_AFTER && last.ended_at().is_none_or(sent)
        };
        let public_beside = beside && retry.is_none();
        if public_beside && started.get(host_id).is_some_and(asked_lately) {
            return Err(NOT_TRIED_YET.into());
        }
        let networks = if info.enabled {
            info.networks.as_slice()
        } else {
            &[]
        };
        let (tunnel, launch) =
            ClientTunnel::prepare_for_poll(networks, retry).ok_or_else(|| {
                match retry.map(ClientTunnel::status) {
                    Some(Status::Failed(reason)) => reason,
                    _ => "stopped".into(),
                }
            })?;
        if public_beside {
            started.insert(host_id.to_owned(), (Instant::now(), tunnel.clone()));
        }
        let expired = tunnels.insert(
            host_id.to_owned(),
            Entry {
                tunnel: tunnel.clone(),
                started: Instant::now(),
                retired: false,
                selected: selected.cloned(),
                beside,
            },
        );
        (tunnel, launch, expired)
    };
    if let Some(entry) = expired {
        entry.tunnel.stop();
    }
    launch(configure(config(host_id, info, secret)));
    if !enabled() {
        tunnel.stop();
        return Err(INTERNET_PLAY_OFF.into());
    }
    Ok(tunnel)
}

fn config(host_id: &str, info: &InternetPlay, secret: [u8; 32]) -> ClientConfig {
    let ask = ASKS_SERVERS.load(Ordering::Acquire);
    let servers = |names: &[&str]| -> Vec<String> {
        let asked = names.iter().filter(|_| ask);
        asked.map(|&name| name.to_owned()).collect()
    };
    ClientConfig {
        host_id: host_id.to_owned(),
        secret,
        known: Some(info.host_info()),
        stun_servers: servers(rubylight_traverse::STUN_SERVERS),
        bootstrap: servers(rubylight_traverse::DHT_BOOTSTRAP),
        head_start: Duration::ZERO,
    }
}

/// A verified renewal invalidates the old connection and its retry cooldown,
/// even on LAN. Only the next poll that needs a tunnel starts one. The caller
/// can stop this exact handle off the UI thread, never a later replacement.
pub fn retire_for_invite(host_id: &str) -> Option<ClientTunnel> {
    let mut tunnels = TUNNELS.lock().unwrap();
    let entry = tunnels.get_mut(host_id)?;
    entry.retired = true;
    Some(entry.tunnel.clone())
}

/// Whether a tunnel to `host_id` is up or on its way: [`tunnel`] hands that one out instead of
/// starting another.
pub fn active(host_id: &str) -> bool {
    active_as(host_id, |_| true)
}

/// [`active`], but for one that only runs beside the rounds ([`start_beside`]).
pub fn waited_for(host_id: &str) -> bool {
    active_as(host_id, |entry| !entry.beside)
}

/// Whether the path that runs beside the rounds came through, and no round has used it yet. Only
/// such a new one is asked before the host's own addresses: one in use reads as connected for a
/// while after this device has moved to another network, and home again the addresses are faster.
pub fn came_through_beside(host_id: &str) -> bool {
    active_as(host_id, |entry| {
        entry.beside && matches!(entry.tunnel.status(), Status::Connected { .. })
    })
}

fn active_as(host_id: &str, counts: impl FnOnce(&Entry) -> bool) -> bool {
    let tunnels = TUNNELS.lock().unwrap();
    tunnels
        .get(host_id)
        .is_some_and(|entry| !entry.retired && entry.tunnel.is_active() && counts(entry))
}

/// Waits up to `wait` for `tunnel` to come through: the loopback address that reaches the host.
pub fn wait(tunnel: &ClientTunnel, wait: Duration) -> Result<IpAddr, String> {
    wait_while(tunnel, wait, || false)
}

/// Waits up to `wait` for `tunnel` to come through, aborting promptly when `cancelled()` returns `true`.
pub fn wait_while(
    tunnel: &ClientTunnel,
    wait: Duration,
    cancelled: impl FnMut() -> bool,
) -> Result<IpAddr, String> {
    wait_http(tunnel, wait, cancelled).map(|(http, _)| http.ip())
}

/// The live path may have replaced a saved session after the PC restarted on new ports.
fn wait_http(
    tunnel: &ClientTunnel,
    wait: Duration,
    mut cancelled: impl FnMut() -> bool,
) -> Result<(SocketAddr, u16), String> {
    let deadline = Instant::now() + wait;
    loop {
        if cancelled() {
            return Err("cancelled".into());
        }
        match tunnel.status() {
            Status::Connected { address, ports, .. } => {
                return Ok((SocketAddr::new(address, ports.http), ports.https));
            }
            Status::Failed(reason) => return Err(reason),
            Status::Stopped => return Err("stopped".into()),
            Status::LookingUp | Status::Punching => {}
        }
        if Instant::now() >= deadline {
            return Err(NOT_IN_TIME.into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The loopback address of `host_id`'s tunnel while it is through.
pub fn connected(host_id: &str) -> Option<IpAddr> {
    match TUNNELS
        .lock()
        .unwrap()
        .get(host_id)
        .filter(|e| !e.retired)?
        .tunnel
        .status()
    {
        Status::Connected { address, .. } => Some(address),
        _ => None,
    }
}

/// Whether `address` is the loopback end of an internet play tunnel (127.78.x.y, or 127.0.0.1
/// where the platform binds only that).
pub fn is_tunnel(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.octets()[..2] == [127, 78] || TUNNELS
            .lock()
            .unwrap()
            .values()
            .any(|entry| matches!(entry.tunnel.status(), Status::Connected { address, .. } if address == IpAddr::V4(ip))),
        IpAddr::V6(_) => false,
    }
}

/// Detaches `host_id`'s tunnel from the registry without blocking on teardown, so callers
/// holding manager locks can remove the old tunnel atomically and stop it via [`stop_taken`]
/// after releasing locks without racing a newly inserted tunnel.
pub(crate) fn take(host_id: &str) -> Option<ClientTunnel> {
    TUNNELS.lock().unwrap().remove(host_id).map(|e| e.tunnel)
}

/// A delayed cancellation can only detach the attempt it was waiting on.
fn stop_attempt(host_id: &str, attempt: &ClientTunnel) {
    cancel_attempt(host_id, |entry| entry.tunnel.same_attempt(attempt));
}

/// Cancelling the private continuation does not cancel the original failure.
/// A renewal or an explicit stop still invalidates the entire entry.
fn cancel_attempt(host_id: &str, matches: impl FnOnce(&Entry) -> bool) {
    let mut tunnels = TUNNELS.lock().unwrap();
    let Some(entry) = tunnels.get_mut(host_id).filter(|entry| matches(entry)) else {
        return;
    };
    let old = if !entry.retired
        && let Some(failed) = entry.tunnel.take_retry_failure()
    {
        entry.beside = false;
        std::mem::replace(&mut entry.tunnel, failed)
    } else if entry.tunnel.is_active() {
        tunnels.remove(host_id).unwrap().tunnel
    } else {
        // The worker failed before cancellation. Keep its reason and cooldown.
        return;
    };
    drop(tunnels);
    old.stop();
}

/// Stops a tunnel previously detached via [`take`]. Call with no manager locks held.
pub(crate) fn stop_taken(tunnel: Option<ClientTunnel>) {
    if let Some(tunnel) = tunnel {
        tunnel.stop();
    }
}

/// Ends `host_id`'s tunnel.
pub fn stop(host_id: &str) {
    stop_taken(take(host_id));
}

/// Ends every tunnel (the app closes, or the user turned Play over the internet off).
pub fn stop_all() {
    let removed: Vec<Entry> = TUNNELS.lock().unwrap().drain().map(|(_, e)| e).collect();
    for entry in removed {
        entry.tunnel.stop();
    }
}

/// Which path `address` is, for a host known at `lan` with internet play reply `info`.
pub fn path_of(address: IpAddr, lan: &[IpAddr], info: Option<&InternetPlay>) -> Path {
    path_for_host(None, address, lan, info)
}

/// Several hosts may share 127.0.0.1 on systems without per-host loopback aliases.
pub fn path_for_host(
    host_id: Option<&str>,
    address: IpAddr,
    lan: &[IpAddr],
    info: Option<&InternetPlay>,
) -> Path {
    if is_tunnel(address) {
        let tunnels = TUNNELS.lock().unwrap();
        let mut matches = tunnels
            .iter()
            .filter(|(id, _)| host_id.is_none_or(|host| host == id.as_str()))
            .filter_map(|(_, entry)| match entry.tunnel.status() {
                Status::Connected {
                    address: local,
                    peer,
                    ..
                } if local == address => Some(peer),
                _ => None,
            });
        let peer = matches.next();
        if matches.next().is_some() {
            return Path::Punched;
        }
        return peer
            .and_then(rubylight_traverse::overlay::provider)
            .unwrap_or(Path::Punched);
    }
    if lan.contains(&address) {
        return Path::Lan;
    }
    match (address, info) {
        (IpAddr::V6(ip), Some(info)) if info.ipv6.contains(&ip) => Path::Ipv6,
        (IpAddr::V4(ip), Some(info)) if info.external_ipv4 == Some(ip) => Path::MappedIpv4,
        _ => Path::Lan,
    }
}

/// The attempt ends on the worker, before its result is queued. A stale
/// completion therefore cannot replace or stop a newer device tunnel.
pub(crate) fn with_invite_slot<T>(device: &str, redeem: impl FnOnce(&str) -> T) -> T {
    let local = |name: &str| {
        rubylight_traverse::tunnel::bindable_loopback(ClientConfig::loopback_for(name))
    };
    invite_slot_on(device, local, redeem)
}

fn invite_slot_on<T>(
    device: &str,
    local: impl Fn(&str) -> IpAddr,
    redeem: impl FnOnce(&str) -> T,
) -> T {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // ':' is not legal in a serverinfo ID.
    // The local address is derived from only two bytes of the name.
    // Avoid a hash collision. Where only localhost binds, the actual
    // socket bind decides whether the requested ports are available.
    let slot = loop {
        let slot = format!(":invite:{}", NEXT.fetch_add(1, Ordering::Relaxed));
        if ClientConfig::loopback_for(&slot) != ClientConfig::loopback_for(device) {
            break slot;
        }
    };
    // Apple systems bind 127.0.0.1 only, where this PC's own tunnel already has its ports and
    // polls keep it up. The invite goes through that one, which an accepted invite then replaces.
    if active(device) && local(&slot) == local(device) {
        return redeem(device);
    }
    let result = redeem(&slot);
    stop(&slot);
    result
}

/// Tries the paths to a host in order. `probe` asks the host at an address (its HTTP port) and
/// says whether it answered; the punched path starts or reuses the tunnel and probes its
/// loopback end. Returns the path and the address that answered, or the words for every path
/// that failed.
pub fn reach(
    host_id: &str,
    lan: &[IpAddr],
    info: Option<&InternetPlay>,
    punch: bool,
    probe: impl FnMut(SocketAddr) -> bool,
) -> Result<(Path, SocketAddr), String> {
    reach_with(
        host_id,
        lan,
        info,
        punch,
        probe,
        std::convert::identity,
        PUNCH_WAIT,
    )
}

fn reach_with(
    slot: &str,
    lan: &[IpAddr],
    info: Option<&InternetPlay>,
    punch: bool,
    mut probe: impl FnMut(SocketAddr) -> bool,
    mut configure: impl FnMut(ClientConfig) -> ClientConfig,
    timeout: Duration,
) -> Result<(Path, SocketAddr), String> {
    let known = match info {
        Some(info) => info.known(lan, punch),
        // Without a reply only the local addresses are known; the port is the caller's.
        None => path::Known {
            lan: lan.iter().map(|&ip| SocketAddr::new(ip, 0)).collect(),
            ..Default::default()
        },
    };
    path::first_working(&known, |path, address| match (path, address) {
        (Path::Punched, _) => {
            let info = info.ok_or(Outcome::Unknown)?;
            let tunnel = tunnel_with(slot, info, &mut configure).map_err(Outcome::Failed)?;
            let (at, _) = wait_http(&tunnel, timeout, || false).map_err(Outcome::Failed)?;
            if probe(at) {
                Ok(at)
            } else {
                stop_attempt(slot, &tunnel);
                Err(Outcome::Failed(SILENT_ON_THE_PATH.into()))
            }
        }
        (_, Some(at)) => {
            if probe(at) {
                Ok(at)
            } else {
                Err(Outcome::NoAnswer)
            }
        }
        (_, None) => Err(Outcome::Unknown),
    })
}

/// The words for a path, as the host list shows it.
pub fn label(path: Path) -> &'static str {
    path.label()
}

/// Which direct paths a poll asked, for [`unreachable`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tried {
    pub lan: bool,
    pub ipv6: bool,
    pub mapped: bool,
}

/// What a device says when no path reached a PC that gave it internet play details: every path
/// in order and why it failed. `punched` is why the punched path failed or how it stands
/// ([`so_far`]), None when it was not tried (and this says why not).
pub fn unreachable(reply: &InternetPlay, tried: Tried, punched: Option<String>) -> String {
    let asked = |known: bool, asked: bool| match (known, asked) {
        (true, true) => Outcome::NoAnswer,
        _ => Outcome::Unknown,
    };
    let punched = match punched {
        Some(reason) => Outcome::Failed(reason),
        None if !enabled() => {
            Outcome::Failed("Play over the internet is off in Nightjar's settings".into())
        }
        None if !reply.enabled => Outcome::Failed("Play over the internet is off on the PC".into()),
        None if reply.secret.is_some() => Outcome::Failed(NOT_TRIED_YET.into()),
        None => Outcome::Unknown,
    };
    let mapped = reply.mapped_ports && reply.external_ipv4.is_some();
    failure_message(&[
        (Path::Lan, asked(true, tried.lan)),
        (Path::Ipv6, asked(!reply.ipv6.is_empty(), tried.ipv6)),
        (Path::MappedIpv4, asked(mapped, tried.mapped)),
        (Path::Punched, punched),
    ])
}

/// What the words for a PC that was not reached (from [`unreachable`], [`punch`] or [`reach`])
/// say about the direct path, for the advice each app gives in the player's language.
pub fn path_failure(words: &str) -> PathFailure {
    let says = |reasons: &[&str]| reasons.iter().any(|reason| words.contains(reason));
    if says(&[UDP_BLOCKED, BOTH_SYMMETRIC, RECORD_NOT_STORED]) {
        PathFailure::NetworkBlocks
    } else if says(&[RECORD_NOT_FOUND, PC_SILENT, NOT_IN_TIME, SILENT_ON_THE_PATH]) {
        PathFailure::PcSilent
    } else if says(&[STILL_LOOKING, NOT_TRIED_YET]) {
        PathFailure::Looking
    } else {
        PathFailure::Unknown
    }
}

/// A manually addressed peer has already answered over pinned HTTPS.
/// Its selected membership is sufficient, without a public rendezvous.
pub(crate) fn tailscale_stream(
    host_id: &str,
    mut reply: InternetPlay,
    peer: &Destination,
    cancelled: impl FnMut() -> bool,
) -> Result<(SocketAddr, u16), String> {
    reply.networks.retain(|d| d.same_peer(peer));
    if !reply.enabled || reply.networks.is_empty() {
        return Err(PC_SILENT.into());
    }
    reply.endpoints.clear();
    let tunnel = reserve_tunnel(host_id, &reply, None, false, Some(peer), |mut config| {
        config.stun_servers.clear();
        config.bootstrap.clear();
        config
    })?;
    wait_http(&tunnel, PUNCH_WAIT, cancelled)
}

/// The punched path to `host_id` as one blocking step: the tunnel, then its loopback address,
/// or the words for every path when it does not come through.
pub fn punch(host_id: &str, reply: &InternetPlay, tried: Tried) -> Result<SocketAddr, String> {
    punch_cancellable(host_id, reply, tried, || false)
}

/// Cancellable variant of [`punch`] that aborts waiting promptly when `cancelled()` returns `true`.
pub fn punch_cancellable(
    host_id: &str,
    reply: &InternetPlay,
    tried: Tried,
    cancelled: impl FnMut() -> bool,
) -> Result<SocketAddr, String> {
    punch_with(host_id, reply, tried, None, cancelled).map(|(http, _)| http)
}

/// Returns the live HTTP endpoint and HTTPS port. A host poll must still own its
/// credentials when it reserves a tunnel.
pub fn punch_for_poll(
    host_id: &str,
    reply: &InternetPlay,
    tried: Tried,
    poll: Option<&PollCancel>,
) -> Result<(SocketAddr, u16), String> {
    punch_with(host_id, reply, tried, poll, || {
        poll.is_some_and(PollCancel::is_cancelled)
    })
}

fn punch_with(
    host_id: &str,
    reply: &InternetPlay,
    tried: Tried,
    poll: Option<&PollCancel>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<(SocketAddr, u16), String> {
    if cancelled() {
        return Err("cancelled".into());
    }
    if !enabled() || !reply.enabled || reply.secret.is_none() {
        return Err(unreachable(reply, tried, None));
    }
    let tunnel = reserve_tunnel(host_id, reply, poll, false, None, std::convert::identity)
        .map_err(|reason| {
            if reason == "cancelled" {
                reason
            } else {
                unreachable(reply, tried, Some(reason))
            }
        })?;
    match wait_http(&tunnel, PUNCH_WAIT, &mut cancelled) {
        Ok(endpoint) => Ok(endpoint),
        Err(reason) if reason == "cancelled" || cancelled() => {
            stop_attempt(host_id, &tunnel);
            Err("cancelled".into())
        }
        Err(reason) => Err(unreachable(reply, tried, Some(reason))),
    }
}

/// One JSON request in, one JSON answer out, for Android's `com.limelight.computers.InternetPlay`
/// (desktop calls the functions above directly). The answer is `{"ok": ...}` or
/// `{"error": words}`. Requests, by `op`:
///
/// - `enable` `{on}`: the device's setting.
/// - `addresses` `{reply}`: the internet addresses to poll after the local ones, in order:
///   `{"ipv6": [..], "mapped": ip|null, "port": http}`.
/// - `connect` `{host, reply, tried: {lan, ipv6, mapped}}`: blocks up to [`PUNCH_WAIT`];
///   `{"address", "port"}` of the tunnel's loopback end, or the error for every path.
/// - `unreachable` `{reply, tried}`: the error for every path without punching.
/// - `path` `{address, lan: [..], reply|null}`: `"lan"`, `"ipv6"`, `"mapped"` or `"punched"`.
/// - `stop` `{host}`, `stopAll`.
/// - `invite` `{link, now}`: what the confirmation shows ([`crate::invite::summary`]).
/// - `redeem` `{link, uniqueId, certificate, key, name, now}`: blocks while the PC is reached and
///   pairs; `{uniqueId, name, address, port, httpsPort, path, certificate, reply}`.
pub mod json {
    use super::*;
    use serde_json::{Value, json};

    fn reply(request: &Value) -> Result<InternetPlay, String> {
        let text = request
            .get("reply")
            .and_then(Value::as_str)
            .ok_or("no reply")?;
        InternetPlay::parse(text).map_err(|e| e.to_string())
    }

    fn tried(request: &Value) -> Tried {
        let flag = |name: &str| request["tried"][name].as_bool().unwrap_or(false);
        Tried {
            lan: flag("lan"),
            ipv6: flag("ipv6"),
            mapped: flag("mapped"),
        }
    }

    fn answer(request: &Value) -> Result<Value, String> {
        let text = |name: &str| request.get(name).and_then(Value::as_str);
        match text("op").ok_or("no op")? {
            "enable" => {
                set_enabled(request["on"].as_bool().ok_or("no on")?);
                Ok(Value::Null)
            }
            "addresses" => {
                let reply = reply(request)?;
                let mapped = reply.external_ipv4.filter(|_| reply.mapped_ports);
                Ok(json!({
                    "ipv6": reply.ipv6.iter().map(ToString::to_string).collect::<Vec<_>>(),
                    "mapped": mapped.map(|ip| ip.to_string()),
                    "port": reply.ports.http,
                }))
            }
            "connect" => {
                let reply = reply(request)?;
                let host = text("host").ok_or("no host")?;
                let at = punch(host, &reply, tried(request))?;
                Ok(json!({"address": at.ip().to_string(), "port": at.port()}))
            }
            "unreachable" => Ok(Value::String(unreachable(
                &reply(request)?,
                tried(request),
                None,
            ))),
            "path" => {
                let address: IpAddr = text("address")
                    .and_then(|a| a.parse().ok())
                    .ok_or("no address")?;
                let lan: Vec<IpAddr> = request["lan"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter_map(|a| a.as_str()?.parse().ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let reply = reply(request).ok();
                Ok(Value::String(
                    path_for_host(text("host"), address, &lan, reply.as_ref())
                        .key()
                        .into(),
                ))
            }
            "stop" => {
                stop(text("host").ok_or("no host")?);
                Ok(Value::Null)
            }
            "stopAll" => {
                stop_all();
                Ok(Value::Null)
            }
            "invite" => {
                let link = crate::invite::parse(text("link").ok_or("no link")?)?;
                Ok(crate::invite::summary(
                    &link,
                    request["now"].as_u64().unwrap_or(0),
                ))
            }
            "redeem" => {
                let link = crate::invite::parse(text("link").ok_or("no link")?)?;
                let identity = crate::http::ClientIdentity::from_pem(
                    text("uniqueId").ok_or("no uniqueId")?,
                    text("certificate").ok_or("no certificate")?,
                    text("key").ok_or("no key")?,
                )
                .map_err(|e| e.to_string())?;
                let redeemed = crate::invite::redeem(
                    &link,
                    std::sync::Arc::new(identity),
                    text("name").unwrap_or("Nightjar"),
                    request["now"].as_u64().unwrap_or(0),
                )?;
                Ok(json!({
                    "uniqueId": redeemed.unique_id,
                    "name": redeemed.name,
                    "address": redeemed.address.ip().to_string(),
                    "port": redeemed.address.port(),
                    "httpsPort": redeemed.https_port,
                    "path": redeemed.path.key(),
                    "certificate": redeemed.server_certificate_pem,
                    "reply": redeemed.reply,
                }))
            }
            other => Err(format!("unknown op {other}")),
        }
    }

    pub fn call(request: &str) -> String {
        let answer = serde_json::from_str::<Value>(request)
            .map_err(|_| "the request is not JSON".to_owned())
            .and_then(|request| answer(&request));
        match answer {
            Ok(value) => json!({ "ok": value }),
            Err(error) => json!({ "error": error }),
        }
        .to_string()
    }
}

/// Managed networks for the local Nightjar application.
pub mod networks {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    pub use rubylight_traverse::overlay::awaiting_login;
    #[cfg(target_os = "tvos")]
    pub use rubylight_traverse::overlay::register_keychain;
    pub use rubylight_traverse::overlay::{
        available, check_libraries, configure, init, init_with_name, login_again, online_epoch,
        remove, set_enabled, set_routes, status,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = r#"{"version":1,"enabled":true,"portMapping":true,
        "externalIpv4":"203.0.113.5","mappedPorts":true,"ipv6":["2001:db8::5"],
        "ports":{"http":47989,"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}"#;

    #[test]
    fn the_local_network_is_tried_first_and_answers_without_any_internet_path() {
        let info = InternetPlay::parse(REPLY).unwrap();
        let lan: [IpAddr; 1] = ["192.168.1.10".parse().unwrap()];
        let mut asked = Vec::new();
        let (path, at) = reach("host", &lan, Some(&info), true, |at| {
            asked.push(at);
            true
        })
        .unwrap();
        assert_eq!(path, Path::Lan);
        assert_eq!(at.to_string(), "192.168.1.10:47989");
        assert_eq!(asked.len(), 1);
    }

    #[test]
    fn away_from_home_ipv6_comes_before_the_forwarded_port() {
        let info = InternetPlay::parse(REPLY).unwrap();
        let lan: [IpAddr; 1] = ["192.168.1.10".parse().unwrap()];
        let mut asked = Vec::new();
        let (path, at) = reach("host", &lan, Some(&info), true, |at| {
            asked.push(at);
            at.ip() == "203.0.113.5".parse::<IpAddr>().unwrap()
        })
        .unwrap();
        assert_eq!(path, Path::MappedIpv4);
        assert_eq!(at.port(), 47989);
        let order: Vec<String> = asked.iter().map(ToString::to_string).collect();
        assert_eq!(
            order,
            [
                "192.168.1.10:47989",
                "[2001:db8::5]:47989",
                "203.0.113.5:47989"
            ]
        );
        assert_eq!(path_of(at.ip(), &lan, Some(&info)), Path::MappedIpv4);
        assert_eq!(
            path_of("2001:db8::5".parse().unwrap(), &lan, Some(&info)),
            Path::Ipv6
        );
        assert_eq!(
            path_of("127.78.1.2".parse().unwrap(), &lan, Some(&info)),
            Path::Punched
        );
    }

    #[test]
    fn the_words_for_a_failed_path_say_what_the_player_can_do() {
        let info = InternetPlay::parse(REPLY).unwrap();
        let of = |reason: &str| {
            path_failure(&unreachable(
                &info,
                Tried::default(),
                Some(reason.to_owned()),
            ))
        };
        for reason in [RECORD_NOT_FOUND, PC_SILENT, NOT_IN_TIME, SILENT_ON_THE_PATH] {
            assert_eq!(of(reason), PathFailure::PcSilent, "{reason}");
        }
        for reason in [UDP_BLOCKED, BOTH_SYMMETRIC, RECORD_NOT_STORED] {
            assert_eq!(of(reason), PathFailure::NetworkBlocks, "{reason}");
        }
        // Not tried, or stopped here: nothing the PC or the network did.
        assert_eq!(of(INTERNET_PLAY_OFF), PathFailure::Unknown);
        assert_eq!(of("stopped"), PathFailure::Unknown);
        assert_eq!(
            path_failure(&unreachable(&info, Tried::default(), None)),
            PathFailure::Unknown
        );
        assert_eq!(path_failure("connection refused"), PathFailure::Unknown);
        // This device has its key: the path is only still to come, which is no error of its own.
        let mut keyed = info.clone();
        keyed.secret = Some([7; 32]);
        let _enabled = test_lock_enabled(true);
        let words = unreachable(&keyed, Tried::default(), None);
        assert!(words.ends_with("a direct internet path: not tried yet."));
        assert_eq!(path_failure(&words), PathFailure::Looking);
        assert_eq!(of(STILL_LOOKING), PathFailure::Looking);
    }

    #[test]
    fn when_nothing_answers_the_error_names_every_path() {
        let info = InternetPlay::parse(REPLY).unwrap();
        // No secret in the reply: the punched path is not tried and says how to get one.
        let error = reach("host", &[], Some(&info), true, |_| false).unwrap_err();
        assert!(error.starts_with("The PC could not be reached."), "{error}");
        assert!(error.contains("IPv6: no answer"), "{error}");
        assert!(error.contains("a forwarded port: no answer"), "{error}");
        assert!(
            error.contains("connect once on the PC's network"),
            "{error}"
        );
    }

    #[test]
    fn the_json_calls_answer_addresses_paths_and_refusals() {
        let request = |value: serde_json::Value| -> serde_json::Value {
            serde_json::from_str(&json::call(&value.to_string())).unwrap()
        };
        let addresses = request(serde_json::json!({"op": "addresses", "reply": REPLY}));
        assert_eq!(addresses["ok"]["ipv6"][0], "2001:db8::5");
        assert_eq!(addresses["ok"]["mapped"], "203.0.113.5");
        assert_eq!(addresses["ok"]["port"], 47989);
        let path = request(serde_json::json!({
            "op": "path", "address": "2001:db8::5", "lan": ["192.168.1.10"], "reply": REPLY
        }));
        assert_eq!(path["ok"], "ipv6");
        let lan = request(serde_json::json!({
            "op": "path", "address": "192.168.1.10", "lan": ["192.168.1.10"], "reply": null
        }));
        assert_eq!(lan["ok"], "lan");
        // No secret: connect refuses at once with the words for every path, and punches nothing.
        let refused = request(serde_json::json!({
            "op": "connect", "host": "h", "reply": REPLY, "tried": {"lan": true, "ipv6": true, "mapped": true}
        }));
        let words = refused["error"].as_str().unwrap();
        assert!(words.starts_with("The PC could not be reached."), "{words}");
        assert!(words.contains("a forwarded port: no answer"), "{words}");
        assert!(request(serde_json::json!({"op": "nope"}))["error"].is_string());
        assert!(
            serde_json::from_str::<serde_json::Value>(&json::call("not json")).unwrap()["error"]
                .is_string()
        );
    }

    #[test]
    fn the_failure_names_why_the_punched_path_failed() {
        let info = InternetPlay::parse(REPLY).unwrap();
        let words = unreachable(
            &info,
            Tried {
                lan: true,
                ipv6: false,
                mapped: true,
            },
            Some("both routers change ports per destination".into()),
        );
        assert!(words.contains("the local network: no answer"), "{words}");
        assert!(
            words.contains("IPv6: the PC has no public IPv6 address known"),
            "{words}"
        );
        assert!(
            words.contains("a direct internet path: both routers change ports"),
            "{words}"
        );
    }

    #[test]
    fn tunnel_refuses_when_disabled_and_stops_tunnel_if_disabled_during_start() {
        let _restore = test_lock_enabled(false);
        let mut info = InternetPlay::parse(REPLY).unwrap();
        info.secret = Some([0x42; 32]);

        // Disabled before start: refuses immediately without calling start.
        set_enabled(false);
        let mut started_calls = 0usize;
        let err = tunnel_with("disabled-before-start", &info, |cfg| {
            started_calls += 1;
            cfg
        })
        .err()
        .expect("disabled tunnel must error");
        assert_eq!(err, INTERNET_PLAY_OFF);
        assert_eq!(started_calls, 0);
        assert!(!active("disabled-before-start"));

        // Disabling after registration but before the worker starts must
        // stop the reserved handle and prevent it from being installed again.
        set_enabled(true);
        let mut leaked_check: Option<ClientTunnel> = None;
        let err = tunnel_with("disabled-mid-start", &info, |mut cfg| {
            cfg.stun_servers.clear();
            cfg.bootstrap.clear();
            leaked_check = Some(TUNNELS.lock().unwrap()["disabled-mid-start"].tunnel.clone());
            set_enabled(false);
            cfg
        })
        .err()
        .expect("mid-start disable must error");
        assert_eq!(err, INTERNET_PLAY_OFF);
        assert!(!active("disabled-mid-start"));
        let created = leaked_check.expect("tunnel was created before disable");
        assert!(
            !created.is_active(),
            "tunnel created during disable race must be stopped, got {:?}",
            created.status()
        );
    }

    fn offline(mut cfg: ClientConfig) -> ClientConfig {
        cfg.stun_servers.clear();
        cfg.bootstrap.clear();
        cfg
    }

    #[test]
    fn a_failed_poll_keeps_its_reason_without_a_new_route() {
        let _restore = test_lock_enabled(true);
        let id = "unavailable-membership";
        let mut info = InternetPlay {
            enabled: true,
            secret: Some([8; 32]),
            ..Default::default()
        };
        let first = tunnel_with(id, &info, offline).unwrap();
        assert_eq!(
            wait(&first, Duration::from_secs(5)).unwrap_err(),
            UDP_BLOCKED
        );
        let poll = PollCancel::new();
        let still_blocked = |info: &InternetPlay| {
            start_beside(id, info, &poll);
            assert_eq!(so_far(id).as_deref(), Some(UDP_BLOCKED));
            let blocked = tunnel_with(id, info, |_| panic!("restarted public discovery"));
            assert_eq!(blocked.err().as_deref(), Some(UDP_BLOCKED));
            assert!(TUNNELS.lock().unwrap()[id].tunnel.same_attempt(&first));
        };
        still_blocked(&info);
        // A waiter may notice cancellation after the worker published its
        // terminal result. The next poll must still see that failure.
        stop_attempt(id, &first);
        still_blocked(&info);
        info.networks = rubylight_traverse::overlay::Destination::parse(&serde_json::json!([{
            "id": "11111111111111111111111111111111", "address": "192.0.2.1:47998"
        }]));
        still_blocked(&info);
        info.enabled = false;
        still_blocked(&info);
        // A private continuation can have a much later start. The public
        // failure still sets both sides of the retry boundary.
        let failure = first.retry_since().unwrap();
        let late = Entry {
            selected: None,
            tunnel: first,
            started: failure + Duration::from_secs(55),
            retired: false,
            beside: true,
        };
        let retry = failure + RETRY_AFTER;
        assert!(late.cooling_down(retry - Duration::from_millis(1)));
        assert!(!late.cooling_down(retry));
        stop(id);
    }

    fn loopback_info(id: &str, peer: &std::net::UdpSocket) -> InternetPlay {
        let local = rubylight_traverse::tunnel::bindable_loopback(ClientConfig::loopback_for(id));
        let http = std::net::TcpListener::bind((local, 0)).unwrap();
        let https = std::net::TcpListener::bind((local, 0)).unwrap();
        let mut info = InternetPlay {
            enabled: true,
            secret: Some([0x77; 32]),
            session: Some([1; 16]),
            endpoints: vec![peer.local_addr().unwrap()],
            ..Default::default()
        };
        info.ports.http = http.local_addr().unwrap().port();
        info.ports.https = https.local_addr().unwrap().port();
        info
    }

    fn assert_bound(tunnel: &ClientTunnel) {
        let deadline = Instant::now() + Duration::from_secs(4);
        while tunnel.status() == Status::LookingUp && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(tunnel.status(), Status::Punching);
    }

    /// A path beside a round: silent while the host's own addresses have their head start, ended
    /// without a word where one of them answers, and kept once a round waits for it.
    #[test]
    fn a_path_beside_a_round_gives_the_addresses_a_head_start_and_ends_with_them() {
        let _enabled = test_lock_enabled(true);
        let pc = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        pc.set_read_timeout(Some(HEAD_START * 2)).unwrap();
        let heard = || pc.recv_from(&mut [0; 2048]).is_ok();
        let poll = PollCancel::new();

        let id = "beside-answered";
        let info = loopback_info(id, &pc);
        assert_eq!(so_far(id), None);
        start_beside(id, &info, &poll);
        assert!(active(id) && !waited_for(id));
        assert_eq!(so_far(id).as_deref(), Some(STILL_LOOKING));
        end_beside(id);
        assert!(!active(id) && !heard());
        // It asked nobody, so the next round starts one again. That one did ask: opened and closed
        // over and over, the app starts no more of them than before.
        start_beside(id, &info, &poll);
        assert!(active(id));
        let began = Instant::now();
        while !heard() {
            assert!(began.elapsed() < Duration::from_secs(20), "no punch");
        }
        end_beside(id);
        start_beside(id, &info, &poll);
        assert!(!active(id));
        // A round that waits still may, and ending what runs beside leaves that one alone.
        let waited = tunnel_with(id, &info, offline).unwrap();
        end_beside(id);
        assert!(waited_for(id) && waited.is_active());
        stop(id);

        let id = "beside-waited";
        let pc = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        pc.set_read_timeout(Some(HEAD_START * 2)).unwrap();
        let info = loopback_info(id, &pc);
        let began = Instant::now();
        start_beside(id, &info, &poll);
        let waited = tunnel_with(id, &info, |_| panic!("there is one")).unwrap();
        assert!(waited_for(id));
        end_beside(id);
        while pc.recv_from(&mut [0; 2048]).is_err() {
            assert!(began.elapsed() < Duration::from_secs(20), "no punch");
        }
        assert!(waited.is_active());
        stop(id);

        poll.cancel();
        start_beside("beside-cancelled", &info, &poll);
        assert!(!active("beside-cancelled"));
    }

    #[test]
    fn pending_invite_cleanup_leaves_the_readded_device_tunnel_alone() {
        let _restore = test_lock_enabled(true);
        let id = "pending-readded";
        let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let info = loopback_info(id, &peer);
        let start = offline;
        let (attempt, device) = with_invite_slot(id, |slot| {
            let local = |name| {
                rubylight_traverse::tunnel::bindable_loopback(ClientConfig::loopback_for(name))
            };
            assert_ne!(
                ClientConfig::loopback_for(slot),
                ClientConfig::loopback_for(id)
            );
            let attempt = (local(slot) != local(id)).then(|| {
                let pending = tunnel_with(slot, &info, start).unwrap();
                assert_bound(&pending);
                pending
            });
            let device = tunnel_with(id, &info, start).unwrap();
            assert_bound(&device);
            (attempt, device)
        });
        assert!(attempt.is_none_or(|t| !t.is_active()));
        // Force another PC's invite onto the same real address even on platforms
        // with multiple loopback addresses. Pairing must never be reached.
        with_invite_slot("pending-other", |slot| {
            let err = reach_with(
                slot,
                &[],
                Some(&info),
                true,
                |_| panic!("a failed bind must not probe or spend the invite"),
                |mut cfg| {
                    cfg.host_id = id.into();
                    start(cfg)
                },
                Duration::from_secs(5),
            )
            .unwrap_err();
            assert!(err.contains("same local address and ports"), "{err}");
        });
        assert_eq!(device.status(), Status::Punching);
        assert!(active(id));
        stop(id);
    }

    #[test]
    fn an_invite_uses_the_pcs_own_tunnel_where_both_would_bind_one_address() {
        let _restore = test_lock_enabled(true);
        let id = "invite-one-loopback";
        let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let info = loopback_info(id, &peer);
        let one = |_: &str| IpAddr::from([127, 0, 0, 1]);
        let own = |name: &str| ClientConfig::loopback_for(name);
        let is_pending = |slot: &str| slot.starts_with(":invite:");
        assert!(invite_slot_on(id, one, is_pending), "no tunnel yet");
        let device = tunnel_with(id, &info, offline).unwrap();
        assert_bound(&device);
        assert!(invite_slot_on(id, own, is_pending), "ports of its own");
        assert!(invite_slot_on("invite-other-pc", one, is_pending));
        invite_slot_on(id, one, |slot| {
            assert_eq!(slot, id);
            let used = tunnel_with(slot, &info, |_| panic!("started another tunnel")).unwrap();
            assert!(used.same_attempt(&device));
        });
        assert!(active(id), "a failed invite leaves the tunnel up");
        stop(id);
        assert!(invite_slot_on(id, one, is_pending));
    }

    #[test]
    fn accepted_invite_supersedes_a_device_tunnel_and_its_cooldown() {
        let _restore = test_lock_enabled(true);
        let id = "accepted-invite";
        let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut info = loopback_info(id, &peer);
        let mut current = tunnel_with(id, &info, offline).unwrap();
        assert_bound(&current);
        for cooldown in [false, true] {
            if cooldown {
                current.stop();
                assert!(tunnel_with(id, &info, |_| panic!("expected cooldown")).is_err());
            }
            info.secret = Some([if cooldown { 2 } else { 1 }; 32]);
            let old = retire_for_invite(id).unwrap();
            assert!(!active(id));
            // A LAN renewal alone must not start another network connection.
            let next = tunnel_with(id, &info, |cfg| {
                assert!(Some(cfg.secret) == info.secret);
                assert_eq!(cfg.known, Some(info.host_info()));
                offline(cfg)
            })
            .unwrap();
            old.stop();
            assert_bound(&next);
            assert_eq!(current.status(), Status::Stopped);
            current = next;
        }
        stop(id);
    }

    #[test]
    fn a_poll_still_trying_direct_addresses_cannot_reserve_or_reuse_after_renewal() {
        let _restore = test_lock_enabled(true);
        let id = "delayed-direct-probe";
        let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let old_reply = loopback_info(id, &peer);
        let previous = PollCancel::new();
        let worker = previous.clone();
        // The old poll has a reply but has not reached the tunnel registry.
        previous.cancel();
        assert!(retire_for_invite(id).is_none());
        let stale = || {
            reserve_tunnel(id, &old_reply, Some(&worker), false, None, |_| {
                panic!("a stale poll started a tunnel")
            })
        };
        assert_eq!(stale().err().as_deref(), Some("cancelled"));
        assert!(!active(id));
        let mut reply = old_reply.clone();
        reply.secret = Some([5; 32]);
        let current = PollCancel::new();
        let renewed = reserve_tunnel(id, &reply, Some(&current), false, None, offline).unwrap();
        assert_bound(&renewed);
        assert_eq!(stale().err().as_deref(), Some("cancelled"));
        assert!(active(id));
        stop(id);
    }

    #[test]
    fn a_poll_delayed_at_launch_cannot_overwrite_a_renewed_tunnel_or_its_failure() {
        let _restore = test_lock_enabled(true);
        let id = "delayed-start";
        let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut info = loopback_info(id, &peer);
        for failed in [false, true] {
            let old = tunnel_with(id, &info.clone(), |cfg| {
                let retired = retire_for_invite(id).unwrap();
                info.secret = Some([5; 32]);
                let renewed = tunnel_with(id, &info, offline).unwrap();
                assert_bound(&renewed);
                if failed {
                    renewed.stop();
                }
                retired.stop();
                offline(cfg)
            })
            .unwrap();
            assert_eq!(old.status(), Status::Stopped);
            // Delayed cancellation must not detach the new attempt or cooldown.
            stop_attempt(id, &old);
            assert_eq!(active(id), !failed);
            let current = tunnel_with(id, &info, |_| panic!("lost the newer attempt"));
            if failed {
                assert_eq!(current.err().as_deref(), Some("stopped"));
            } else {
                assert_eq!(current.unwrap().status(), Status::Punching);
            }
            stop(id);
        }
    }

    #[test]
    fn deferred_stop_taken_does_not_kill_newly_inserted_tunnel() {
        let _restore = test_lock_enabled(true);

        let host_id = "toctou-readded-tunnel";
        stop(host_id);
        let mut info = InternetPlay::parse(REPLY).unwrap();
        info.secret = Some([0x77; 32]);

        let start_offline = offline;

        // Start tunnel 1 and detach it under lock via `take()`, without stopping yet.
        let t1 = tunnel_with(host_id, &info, start_offline).expect("tunnel 1 started");
        let taken = take(host_id);
        assert!(taken.is_some(), "take() must detach existing tunnel");
        assert!(!active(host_id), "registry slot must be empty after take()");

        // Before the caller invokes `stop_taken`, a concurrent re-add/reconnect inserts tunnel 2.
        let t2 = tunnel_with(host_id, &info, start_offline).expect("tunnel 2 started");
        assert!(active(host_id));
        assert!(t2.is_active());

        // Deferred teardown of the detached tunnel 1 must stop only tunnel 1, never tunnel 2.
        stop_taken(taken);
        assert!(
            !t1.is_active(),
            "detached tunnel 1 must be stopped, got {:?}",
            t1.status()
        );
        assert!(
            t2.is_active(),
            "newly inserted tunnel 2 must stay active, got {:?}",
            t2.status()
        );
        assert!(
            active(host_id),
            "newly inserted tunnel 2 must remain registered in TUNNELS"
        );

        stop(host_id);
        assert!(!t2.is_active());
    }

    #[test]
    fn punch_cancellable_returns_cancelled_directly_and_stops_tunnel() {
        let _guard = test_lock_enabled(true);
        let host_id = "test-cancel-stops-tunnel";
        stop(host_id);
        let mut info = InternetPlay::parse(REPLY).unwrap();
        info.secret = Some([0x33; 32]);
        let start_offline = offline;
        let t = tunnel_with(host_id, &info, start_offline).expect("tunnel started");
        assert!(active(host_id));
        let mut checks = 0;
        let err = punch_cancellable(host_id, &info, Tried::default(), || {
            checks += 1;
            checks >= 2
        })
        .unwrap_err();
        assert_eq!(err, "cancelled");
        assert!(!active(host_id));
        assert!(!t.is_active());
    }
}
