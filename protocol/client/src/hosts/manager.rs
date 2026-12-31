//! Unified host registry, polling lifecycle, address pinning, add/invite/remove flows,
//! and change-detecting persistence shared across Android `ComputerManagerService` and Desktop.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_policy::hosts::{
    EndpointSlot, HostReachState, PollTupleState, SERVERINFO_POLL_PERIOD_MS,
};
use serde::{Deserialize, Serialize};

use crate::http::{ClientIdentity, ServerInfo};
use crate::stun::{
    MOONLIGHT_STUN_PORT, MOONLIGHT_STUN_SERVER, STUN_TIMEOUT, find_external_ipv4_cancellable,
};

use super::client_pool::HostClientPool;
use super::identity::IdentityStore;
#[cfg(test)]
pub(super) use super::manager_ops::apply_server_info;
pub(super) use super::manager_ops::merge_entry_in_memory;
use super::meta::HostMetaStore;
use super::poll::{PollCancel, compute_internet_path, parse_internet_reply};
use super::store::{HostEntry, HostStore};
use crate::wol::WakeTargetsStore;

/// Snapshot of a managed host's persisted entry and live reachability/session fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSnapshot {
    pub entry: HostEntry,
    pub state: HostReachState,
    pub active_endpoint: Option<EndpointSlot>,
    pub paired: bool,
    pub another_certificate: bool,
    pub running_game_id: i32,
    pub running_game_uuid: Option<String>,
    pub external_port: u16,
    pub unreachable: Option<String>,
    pub capabilities_json: Option<String>,
    pub alias: Option<String>,
    pub pinned_endpoint: Option<EndpointSlot>,
    pub internet_path: Option<String>,
    pub needs_vpn_stun: bool,
    #[serde(skip)]
    pub server_info: Option<ServerInfo>,
}

impl HostSnapshot {
    /// Where a request for this snapshot goes, even before the first poll.
    pub fn request_endpoint(&self) -> EndpointSlot {
        let mut endpoint = self
            .active_endpoint
            .clone()
            .unwrap_or_else(|| EndpointSlot {
                address: self.entry.shared.address.clone(),
                port: self.entry.shared.http_port,
            });
        if endpoint.port == 0 {
            endpoint.port = nightjar_policy::hosts::DEFAULT_HTTP_PORT;
        }
        endpoint
    }

    pub fn request_https_port(&self) -> u16 {
        self.server_info
            .as_ref()
            .map_or(self.entry.shared.https_port, |i| i.https_port)
    }

    /// Where the PC answers right now and its HTTPS port. None while it is not reached.
    pub(super) fn connected(&self) -> Option<(EndpointSlot, u16)> {
        let active = self.active_endpoint.clone();
        active
            .filter(|_| self.state == HostReachState::Online)
            .map(|ep| (ep, self.request_https_port()))
    }

    /// Whether a PIN exchange with this selection still belongs to `current`. A poll may have
    /// moved the PC to another of its own addresses, or learned its HTTPS port, meanwhile.
    pub fn same_pairing_target(&self, current: &Self) -> bool {
        let used = self.request_endpoint();
        let ports = (self.request_https_port(), current.request_https_port());
        self.entry.shared.unique_id == current.entry.shared.unique_id
            && self.entry.server_id() == current.entry.server_id()
            && (used == current.request_endpoint() || current.entry.knows_route(&used))
            && (ports.0 == ports.1 || ports.0 == 0 || ports.1 == 0)
            && self.entry.shared.server_certificate == current.entry.shared.server_certificate
            && self.entry.pinned_endpoint == current.entry.pinned_endpoint
    }
}

/// Outcome of [`HostManager::add_computer_for_link`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkAddOutcome {
    Added,
    Unreachable,
    CertificateMismatch,
}

/// Hook for resolving external IPv4 via STUN (used by Android when VPN requires `Network.bindSocket`).
pub type ExternalIpv4Resolver = Arc<dyn Fn(u16) -> Option<EndpointSlot> + Send + Sync>;

/// Callback invoked whenever a host snapshot changes meaningfully.
pub type HostUpdateListener = Arc<dyn Fn(&HostSnapshot) + Send + Sync>;

pub(super) struct ManagedTuple {
    pub(super) snapshot: HostSnapshot,
    pub(super) poll_state: PollTupleState,
    pub(super) last_internet_read_ms: Option<u64>,
    pub(super) networks_epoch: u64,
    pub(super) next_stun_retry_ms: u64,
    pub(super) stun_backoff_ms: u64,
    pub(super) network_lock: Arc<Mutex<()>>,
    pub(super) poll_signal: Arc<PollSignal>,
    pub(super) poll_thread: Option<JoinHandle<()>>,
    /// Only a background pass may be cancelled when the TV starts streaming.
    pub(super) active_is_background: bool,
    pub(super) active_cancel: Option<PollCancel>,
    pub(super) removal_tombstone: bool,
}

/// Keep the reason for waking beside the condition variable. A resume arriving
/// while a poll is finishing must still bypass both the next sleep and the due check.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PollAction {
    Scheduled,
    Paused,
    Refresh,
    Stopped,
}

pub(super) struct PollSignal {
    action: Mutex<PollAction>,
    wake: Condvar,
}

impl PollSignal {
    fn new(paused: bool) -> Self {
        Self {
            action: Mutex::new(if paused {
                PollAction::Paused
            } else {
                PollAction::Scheduled
            }),
            wake: Condvar::new(),
        }
    }

    fn signal(&self, next: PollAction) {
        let mut action = self.action.lock().unwrap_or_else(|e| e.into_inner());
        if *action != PollAction::Stopped {
            *action = next;
            self.wake.notify_one();
        }
    }

    pub(super) fn stop(&self) {
        self.signal(PollAction::Stopped);
    }

    pub(super) fn interrupted(&self) -> bool {
        *self.action.lock().unwrap_or_else(|e| e.into_inner()) != PollAction::Scheduled
    }

    /// Wait without retaining a strong reference to the manager. Return whether to
    /// force the pass, or None to exit on removal or shutdown.
    fn wait_for_pass(&self, delay: Duration) -> Option<bool> {
        let mut action = self.action.lock().unwrap_or_else(|e| e.into_inner());
        if !delay.is_zero() {
            action = self
                .wake
                .wait_timeout_while(action, delay, |a| *a == PollAction::Scheduled)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        let mut action = self
            .wake
            .wait_while(action, |a| *a == PollAction::Paused)
            .unwrap_or_else(|e| e.into_inner());
        if *action == PollAction::Stopped {
            return None;
        }
        let force = *action == PollAction::Refresh;
        *action = PollAction::Scheduled;
        Some(force)
    }
}

/// By default all states keep the historical period. webOS opts into longer
/// intervals for stable PCs because each poll costs a fresh TLS handshake.
#[derive(Clone, Copy)]
struct PollCadence {
    online_ms: u64,
    offline_ms: u64,
}

impl Default for PollCadence {
    fn default() -> Self {
        Self {
            online_ms: SERVERINFO_POLL_PERIOD_MS,
            offline_ms: SERVERINFO_POLL_PERIOD_MS,
        }
    }
}

pub(super) struct Inner {
    epoch: Instant,
    pub(super) store: HostStore,
    pub(super) meta: HostMetaStore,
    pub(super) pool: Arc<HostClientPool>,
    pub(super) tuples: Mutex<HashMap<String, Arc<Mutex<ManagedTuple>>>>,
    /// Fast path for the usual registry with no collisions. Once set, stays set.
    pub(super) has_siblings: AtomicBool,
    /// Serializes registry commits and records removals during discovery.
    pub(super) removal_lock: Mutex<super::siblings::Removals>,
    pub(super) polling_active: AtomicBool,
    /// Background polls parked while a stream runs (webOS): threads stay alive, no
    /// serverinfo request is made, and resuming forces one immediate pass per host.
    pub(super) polling_paused: AtomicBool,
    poll_cadence: Mutex<PollCadence>,
    pub(super) vpn_active: AtomicBool,
    /// Monotonic counter bumped on every [`HostManager::reset_network_state`] so stale
    /// pre-roam STUN resolutions cannot commit after an OS network transition.
    pub(super) network_epoch: AtomicU64,
    /// Last provider-membership online counter observed by this manager.
    pub(super) online_epoch: AtomicU64,
    /// Number of active [`HostManager::reset_network_state`] passes draining `network_lock`s so
    /// queued polls yield immediately instead of starting a new dead-network poll/punch.
    pub(super) resetting_network: std::sync::atomic::AtomicUsize,
    pub(super) active_polls: Mutex<usize>,
    pub(super) active_polls_cv: Condvar,
    pub(super) stopping_threads: Mutex<Vec<JoinHandle<()>>>,
    wait_lock: Mutex<()>,
    /// Keys of the settings the app keeps for PCs ([`HostManager::set_settings_keys`]).
    settings_keys: Mutex<Vec<String>>,
    wake: WakeTargetsStore,
    pub(super) shutdown_cancel: PollCancel,
    listener: Mutex<Option<HostUpdateListener>>,
    pub(super) stun_resolver: Mutex<Option<ExternalIpv4Resolver>>,
    #[cfg(test)]
    pub(super) allow_loopback_stun: AtomicBool,
    /// Loopback stands for a VPN's address in a test of what a PC gives there.
    #[cfg(test)]
    pub(super) loopback_is_vpn: AtomicBool,
    /// Where a test says this device is.
    #[cfg(test)]
    pub(super) whereabouts: Mutex<Option<nightjar_policy::hosts::Whereabouts>>,
}

/// Default non-VPN direct UDP STUN resolver.
fn refresh_external_ipv4_direct_cancellable(
    external_port: u16,
    cancel: &AtomicBool,
) -> Option<EndpointSlot> {
    let port = if external_port == 0 {
        nightjar_policy::hosts::DEFAULT_HTTP_PORT
    } else {
        external_port
    };
    let ip = find_external_ipv4_cancellable(
        MOONLIGHT_STUN_SERVER,
        MOONLIGHT_STUN_PORT,
        STUN_TIMEOUT,
        cancel,
    )
    .ok()
    .flatten()?;
    Some(EndpointSlot {
        address: ip.to_string(),
        port,
    })
}

/// Unified host manager coordinating [`HostStore`], [`HostMetaStore`], [`HostClientPool`],
/// per-host polling threads, and host lifecycle mutations.
#[derive(Clone)]
pub struct HostManager {
    pub(super) inner: Arc<Inner>,
}

/// The ID stands anywhere in a key: beside a game's, or behind its own length.
fn has_settings(keys: &[String], uuid: &str) -> bool {
    keys.iter().any(|key| key.contains(uuid))
}

impl HostManager {
    /// Opens stores in `config_dir`, initializes [`HostClientPool`] with `identity` (or loads from
    /// [`IdentityStore`]), and seeds tuples from `hosts.json`.
    pub fn open(config_dir: &Path, identity: Option<Arc<ClientIdentity>>) -> io::Result<Self> {
        let store = HostStore::open(config_dir);
        let meta = HostMetaStore::open(config_dir);
        let resolved_identity = match identity {
            Some(id) => id,
            None => {
                let loaded = IdentityStore::open(config_dir)
                    .load_or_create(None, None, None)
                    .map_err(io::Error::other)?;
                Arc::new(
                    ClientIdentity::from_pem(
                        &loaded.unique_id,
                        &loaded.certificate_pem,
                        &loaded.private_key_pem,
                    )
                    .map_err(io::Error::other)?,
                )
            }
        };
        let pool = Arc::new(HostClientPool::new(resolved_identity));
        let mgr = Self {
            inner: Arc::new(Inner {
                epoch: Instant::now(),
                store,
                meta,
                pool,
                tuples: Mutex::new(HashMap::new()),
                removal_lock: Mutex::default(),
                has_siblings: AtomicBool::new(false),
                polling_active: AtomicBool::new(false),
                polling_paused: AtomicBool::new(false),
                poll_cadence: Mutex::new(PollCadence::default()),
                vpn_active: AtomicBool::new(false),
                network_epoch: AtomicU64::new(0),
                online_epoch: AtomicU64::new(rubylight_traverse::overlay::online_epoch()),
                resetting_network: std::sync::atomic::AtomicUsize::new(0),
                active_polls: Mutex::new(0),
                active_polls_cv: Condvar::new(),
                stopping_threads: Mutex::new(Vec::new()),
                wait_lock: Mutex::new(()),
                settings_keys: Mutex::default(),
                wake: WakeTargetsStore::open(config_dir),
                shutdown_cancel: PollCancel::new(),
                listener: Mutex::new(None),
                stun_resolver: Mutex::new(None),
                #[cfg(test)]
                allow_loopback_stun: AtomicBool::new(false),
                #[cfg(test)]
                loopback_is_vpn: AtomicBool::new(false),
                #[cfg(test)]
                whereabouts: Mutex::new(None),
            }),
        };
        mgr.reload_from_store();
        Ok(mgr)
    }

    /// Drops the PCs of `config_dir` that were only ever discovered and have not answered for long
    /// ([`HostStore::prune_stale_unpaired`]). For the app's start, before [`Self::open`]: a PC
    /// never goes from a list on the screen.
    /// `settings` are the keys of what the app keeps for PCs in stores of its own, each with the
    /// PC's ID in it: a PC with settings is in use, paired or not.
    pub fn drop_stale_discoveries(config_dir: &Path, settings: &[String]) -> io::Result<usize> {
        let meta = HostMetaStore::open(config_dir);
        let mut used = meta.used_hosts()?;
        used.extend(WakeTargetsStore::open(config_dir).manual_hosts()?);
        let dropped = HostStore::open(config_dir)
            .prune_stale_unpaired(|uuid| used.contains(uuid) || has_settings(settings, uuid))?;
        for uuid in &dropped {
            meta.forget(uuid)?;
        }
        Ok(dropped.len())
    }

    /// The `settings` of [`Self::drop_stale_discoveries`]: their PCs' missed days are not counted.
    pub fn set_settings_keys(&self, settings: Vec<String>) {
        *self.inner.settings_keys.lock().unwrap() = settings;
    }

    /// Whether the player set something for this PC, in the app's stores or its wake addresses.
    pub(super) fn has_own_settings(&self, uuid: &str) -> bool {
        has_settings(&self.inner.settings_keys.lock().unwrap(), uuid)
            || !self.inner.wake.manual(uuid).is_empty()
    }

    pub fn store(&self) -> &HostStore {
        &self.inner.store
    }

    pub fn meta(&self) -> &HostMetaStore {
        &self.inner.meta
    }

    pub fn pool(&self) -> &Arc<HostClientPool> {
        &self.inner.pool
    }

    pub fn set_listener(&self, listener: Option<HostUpdateListener>) {
        *self
            .inner
            .listener
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = listener;
    }

    pub fn set_stun_resolver(&self, resolver: ExternalIpv4Resolver) {
        *self
            .inner
            .stun_resolver
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(resolver);
    }

    /// Resolves external IPv4 via any custom hook or the default cancellable direct STUN path.
    /// Must be called without `network_lock` held so OS network transitions cancel promptly.
    pub(super) fn resolve_external_ipv4(
        &self,
        external_port: u16,
        pass_cancel: Option<&PollCancel>,
    ) -> Option<EndpointSlot> {
        // Every legacy-STUN resolution goes through here (poll and first-add alike): with Play
        // over the internet off, resolve nothing and send no STUN.
        if !crate::internet::enabled() {
            return None;
        }
        let custom = self
            .inner
            .stun_resolver
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(resolver) = custom {
            return resolver(external_port);
        }
        let stun_cancel = Arc::new(AtomicBool::new(false));
        let wake_shutdown = Arc::clone(&stun_cancel);
        let _g_shutdown = self.inner.shutdown_cancel.register_wake(move || {
            wake_shutdown.store(true, Ordering::Release);
        })?;
        let _g_pass = if let Some(cancel) = pass_cancel {
            let wake_pass = Arc::clone(&stun_cancel);
            let guard = cancel.register_wake(move || {
                wake_pass.store(true, Ordering::Release);
            })?;
            Some(guard)
        } else {
            None
        };
        refresh_external_ipv4_direct_cancellable(external_port, &stun_cancel)
    }

    /// Sets whether an OS VPN interface is active (suppressing WAN/Internet-Play probes and
    /// direct UDP STUN). On `false -> true`, cancels any already in-flight poll passes so no
    /// pre-VPN WAN/Internet-Play probes leak out (Nightjar #299).
    pub fn set_vpn_active(&self, active: bool) {
        let was_active = self.inner.vpn_active.swap(active, Ordering::AcqRel);
        if active && !was_active {
            let arcs: Vec<_> = self
                .inner
                .tuples
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
                .cloned()
                .collect();
            let mut cancels = Vec::new();
            for arc in arcs {
                if let Some(c) = arc
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .active_cancel
                    .take()
                {
                    cancels.push(c);
                }
            }
            for c in cancels {
                c.cancel();
            }
        }
    }

    /// Joins stopped worker threads and blocks until every in-flight `poll_host` call completes.
    pub fn wait_for_polling_stopped(&self) {
        let _wait = self
            .inner
            .wait_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        loop {
            let handles = {
                let mut stopping = self
                    .inner
                    .stopping_threads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *stopping)
            };
            for h in handles {
                let _ = h.join();
            }
            let mut count = self
                .inner
                .active_polls
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            while *count != 0 {
                count = self
                    .inner
                    .active_polls_cv
                    .wait(count)
                    .unwrap_or_else(|e| e.into_inner());
            }
            let empty = self
                .inner
                .stopping_threads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty();
            if empty {
                break;
            }
        }
    }

    /// Whether any poll pass is active or any stopped worker thread has not yet exited.
    pub fn has_active_workers(&self) -> bool {
        let active = *self
            .inner
            .active_polls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            != 0;
        let mut stopping = self
            .inner
            .stopping_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stopping.retain(|h| !h.is_finished());
        active || !stopping.is_empty()
    }

    /// Cancels all polling and ad-hoc manager requests non-blockingly for teardown.
    pub fn shutdown(&self) {
        self.inner.shutdown_cancel.cancel();
        self.stop_polling();
    }

    /// Monotonic milliseconds elapsed since this manager was opened.
    pub fn now_ms(&self) -> u64 {
        self.inner.epoch.elapsed().as_millis() as u64
    }

    pub(super) fn emit(&self, snapshot: &HostSnapshot) {
        let cb = self
            .inner
            .listener
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(snapshot);
        }
    }

    /// Loads saved entries from `hosts.json` into in-memory tuples. What only the player sets
    /// follows the file for a known PC too, cleared or switched off included: the next poll writes
    /// the tuple back over the file.
    pub fn reload_from_store(&self) {
        let _guard = self
            .inner
            .removal_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.reload_locked();
    }

    /// Runs `save`, another writer's change to `hosts.json`, then loads the file as
    /// [`Self::reload_from_store`] does. A poll that ends meanwhile waits: it would write what it
    /// knew before over the change. `save` must not call this manager.
    pub fn save_and_reload(&self, save: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let _guard = self
            .inner
            .removal_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        save()?;
        self.reload_locked();
        Ok(())
    }

    /// Takes in what only the player sets on a known PC when `hosts.json` could not be written:
    /// it holds for this run, and a poll that can write the file again keeps it there.
    pub fn keep_unsaved(&self, uuid: &str, quit_on_leave: &BTreeSet<String>, wake_macs: &[String]) {
        if let Some(tuple) = self.get_tuple(uuid) {
            let mut tuple = tuple.lock().unwrap_or_else(|e| e.into_inner());
            let known = &mut tuple.snapshot.entry.shared;
            known.quit_on_leave = quit_on_leave.clone();
            known.own_wake_macs = wake_macs.to_vec();
        }
    }

    /// [`Self::reload_from_store`] for a caller that holds `removal_lock`.
    fn reload_locked(&self) {
        let saved = self.inner.store.all();
        for mut entry in saved {
            if entry.shared.unique_id.is_empty() {
                continue;
            }
            if !entry.has_android_slots() {
                entry.sync_slots_from_shared();
            }
            let uuid = entry.shared.unique_id.clone();
            let quit_on_leave = entry.shared.quit_on_leave.clone();
            let own_wake_macs = entry.shared.own_wake_macs.clone();
            // The desktop's and the TV's own settings of the PC and its games.
            let extra = entry.extra.clone();
            self.upsert_tuple(entry);
            // Not part of the merge above: discovery merges entries that have these empty.
            if let Some(tuple) = self.get_tuple(&uuid) {
                let mut tuple = tuple.lock().unwrap_or_else(|e| e.into_inner());
                let known = &mut tuple.snapshot.entry;
                known.shared.quit_on_leave = quit_on_leave;
                known.shared.own_wake_macs = own_wake_macs;
                known.extra = extra;
            }
        }
    }

    /// Inserts or refreshes a tuple in memory and spawns its poll thread if polling is active.
    pub fn upsert_tuple(&self, mut entry: HostEntry) -> HostSnapshot {
        let uuid = entry.shared.unique_id.clone();
        if entry.has_android_slots() {
            entry.sync_shared_from_slots();
        }
        let alias = self
            .inner
            .meta
            .get_alias(&uuid)
            .or(entry.shared.alias.clone());
        let pinned = self
            .inner
            .meta
            .get_pinned(&uuid)
            .or(entry.pinned_endpoint.clone());
        if pinned.is_some() {
            entry.pinned_endpoint = pinned.clone();
            entry.sync_shared_from_slots();
        }
        let capabilities_json = self.inner.meta.load_capabilities(&uuid);

        let tuple_arc = {
            let mut tuples = self.inner.tuples.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = tuples.get(&uuid) {
                let existing = Arc::clone(existing);
                drop(tuples);
                let mut t = existing.lock().unwrap_or_else(|e| e.into_inner());
                if !t.removal_tombstone {
                    merge_entry_in_memory(&mut t.snapshot.entry, entry);
                    t.snapshot.alias = alias;
                    t.snapshot.pinned_endpoint = pinned.clone();
                    if pinned.is_some() {
                        t.snapshot.active_endpoint = pinned;
                    }
                    if t.snapshot.entry.shared.server_certificate.is_some() {
                        t.snapshot.paired = true;
                    }
                    let reply =
                        parse_internet_reply(t.snapshot.entry.shared.internet_play.as_deref());
                    t.snapshot.internet_path = compute_internet_path(
                        &t.snapshot.entry.shared.unique_id,
                        t.snapshot.active_endpoint.as_ref(),
                        t.snapshot.entry.local_endpoint.as_ref(),
                        t.snapshot.entry.manual_endpoint.as_ref(),
                        reply.as_ref(),
                    );
                    if let Some(caps) = capabilities_json {
                        t.snapshot.capabilities_json = Some(caps);
                    }
                }
                let snap = t.snapshot.clone();
                drop(t);
                self.maybe_start_tuple_thread(&existing);
                return snap;
            }
            let active_endpoint = pinned.clone().or_else(|| entry.local_endpoint.clone());
            let reply = parse_internet_reply(entry.shared.internet_play.as_deref());
            let internet_path = compute_internet_path(
                &entry.shared.unique_id,
                active_endpoint.as_ref(),
                entry.local_endpoint.as_ref(),
                entry.manual_endpoint.as_ref(),
                reply.as_ref(),
            );
            let snap = HostSnapshot {
                paired: entry.shared.server_certificate.is_some(),
                entry,
                state: HostReachState::Unknown,
                active_endpoint,
                another_certificate: false,
                running_game_id: 0,
                running_game_uuid: None,
                external_port: 0,
                unreachable: None,
                capabilities_json,
                alias,
                pinned_endpoint: pinned,
                internet_path,
                needs_vpn_stun: false,
                server_info: None,
            };
            let arc = Arc::new(Mutex::new(ManagedTuple {
                snapshot: snap.clone(),
                poll_state: PollTupleState::default(),
                last_internet_read_ms: None,
                networks_epoch: 0,
                next_stun_retry_ms: 0,
                stun_backoff_ms: 0,
                network_lock: Arc::new(Mutex::new(())),
                poll_signal: Arc::new(PollSignal::new(false)),
                poll_thread: None,
                active_is_background: false,
                active_cancel: None,
                removal_tombstone: false,
            }));
            if snap.entry.server_id() != uuid {
                self.inner.has_siblings.store(true, Ordering::Release);
            }
            tuples.insert(uuid, Arc::clone(&arc));
            arc
        };
        self.maybe_start_tuple_thread(&tuple_arc);
        tuple_arc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .clone()
    }

    pub fn snapshots(&self) -> Vec<HostSnapshot> {
        let tuples = self.inner.tuples.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<HostSnapshot> = tuples
            .values()
            .filter_map(|arc| {
                let t = arc.lock().unwrap_or_else(|e| e.into_inner());
                (!t.removal_tombstone).then(|| t.snapshot.clone())
            })
            .collect();
        out.sort_by(|a, b| a.entry.shared.unique_id.cmp(&b.entry.shared.unique_id));
        out
    }

    pub fn get_snapshot(&self, uuid: &str) -> Option<HostSnapshot> {
        let arc = self
            .inner
            .tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(uuid)
            .cloned()?;
        let t = arc.lock().unwrap_or_else(|e| e.into_inner());
        (!t.removal_tombstone).then(|| t.snapshot.clone())
    }

    /// Starts periodic background polling for all current and future tuples, emitting initial
    /// snapshots after [`PollTupleState::enforce_ttl`].
    pub fn start_polling(&self) {
        self.inner.polling_active.store(true, Ordering::Release);
        let arcs: Vec<_> = self
            .inner
            .tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let now_ms = self.now_ms();
        for arc in arcs {
            let initial_snap = {
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                t.poll_state.enforce_ttl(now_ms);
                if t.poll_state.state == HostReachState::Unknown {
                    t.snapshot.state = HostReachState::Unknown;
                }
                (!t.removal_tombstone).then(|| t.snapshot.clone())
            };
            if let Some(snap) = initial_snap {
                self.emit(&snap);
            }
            self.maybe_start_tuple_thread(&arc);
        }
    }

    /// Signals polling to stop and cancels active poll sockets without blocking on thread joins.
    ///
    /// Call [`Self::wait_for_polling_stopped`] off the UI thread when synchronous join is needed.
    pub fn stop_polling(&self) {
        self.inner.polling_active.store(false, Ordering::Release);
        let arcs: Vec<_> = self
            .inner
            .tuples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let mut handles = Vec::new();
        let mut cancels = Vec::new();
        let mut uuids = Vec::new();
        for arc in arcs {
            let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
            uuids.push(t.snapshot.entry.shared.unique_id.clone());
            t.poll_signal.stop();
            if let Some(h) = t.poll_thread.take() {
                handles.push(h);
            }
            if let Some(c) = t.active_cancel.take() {
                cancels.push(c);
            }
        }
        if !handles.is_empty() {
            let mut stopping = self
                .inner
                .stopping_threads
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            stopping.retain(|h| !h.is_finished());
            stopping.extend(handles);
        }
        self.inner.pool.clear();
        for c in cancels {
            c.cancel();
        }
        // After the cancels: a round that was about to start one finds itself cancelled.
        for uuid in uuids {
            crate::internet::end_beside(&uuid);
        }
    }

    /// Stretches the background cadence for stably online and offline hosts. Values below
    /// the base period are clamped to it: the due gate in `poll_host_inner` would skip
    /// faster passes anyway. Unknown or still-failing hosts keep the base period.
    pub fn set_poll_cadence(&self, online_ms: u64, offline_ms: u64) {
        let mut cadence = self
            .inner
            .poll_cadence
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cadence.online_ms = online_ms.max(SERVERINFO_POLL_PERIOD_MS);
        cadence.offline_ms = offline_ms.max(SERVERINFO_POLL_PERIOD_MS);
    }

    /// Park the background serverinfo workers and cancel only their in-flight
    /// requests. Resume forces one refresh per PC. Manual polls remain available.
    pub fn set_polling_paused(&self, paused: bool) {
        let mut cancels = Vec::new();
        let mut uuids = Vec::new();
        {
            let tuples = self.inner.tuples.lock().unwrap_or_else(|e| e.into_inner());
            if self.inner.polling_paused.swap(paused, Ordering::AcqRel) == paused {
                return;
            }
            for arc in tuples.values() {
                let mut t = arc.lock().unwrap_or_else(|e| e.into_inner());
                t.poll_signal.signal(if paused {
                    PollAction::Paused
                } else {
                    PollAction::Refresh
                });
                if paused {
                    uuids.push(t.snapshot.entry.shared.unique_id.clone());
                }
                if paused
                    && t.active_is_background
                    && let Some(c) = t.active_cancel.take()
                {
                    cancels.push(c);
                }
            }
        }
        for cancel in cancels {
            cancel.cancel();
        }
        for uuid in uuids {
            crate::internet::end_beside(&uuid);
        }
    }

    pub(super) fn next_poll_interval_ms(&self, uuid: &str) -> u64 {
        let cadence = *self
            .inner
            .poll_cadence
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if cadence.online_ms == SERVERINFO_POLL_PERIOD_MS
            && cadence.offline_ms == SERVERINFO_POLL_PERIOD_MS
        {
            return SERVERINFO_POLL_PERIOD_MS;
        }
        let Some(arc) = self.get_tuple(uuid) else {
            return SERVERINFO_POLL_PERIOD_MS;
        };
        let t = arc.lock().unwrap_or_else(|e| e.into_inner());
        match (t.poll_state.state, t.poll_state.offline_count) {
            (HostReachState::Online, 0) => cadence.online_ms,
            (HostReachState::Offline, _) => cadence.offline_ms,
            _ => SERVERINFO_POLL_PERIOD_MS,
        }
    }

    fn maybe_start_tuple_thread(&self, tuple_arc: &Arc<Mutex<ManagedTuple>>) {
        let mut t = tuple_arc.lock().unwrap_or_else(|e| e.into_inner());
        if t.removal_tombstone
            || t.poll_thread.is_some()
            || !self.inner.polling_active.load(Ordering::Acquire)
            || self.inner.shutdown_cancel.is_cancelled()
        {
            return;
        }
        let now_ms = self.now_ms();
        t.poll_state.enforce_ttl(now_ms);
        let signal = Arc::new(PollSignal::new(
            self.inner.polling_paused.load(Ordering::Acquire),
        ));
        t.poll_signal = Arc::clone(&signal);

        let uuid = t.snapshot.entry.shared.unique_id.clone();
        let weak = Arc::downgrade(&self.inner);
        let handle = std::thread::Builder::new()
            .name(format!("nj-host-poll-{uuid}"))
            .spawn(move || {
                let mut delay = Duration::ZERO;
                while let Some(force) = signal.wait_for_pass(delay) {
                    let Some(inner) = weak.upgrade() else {
                        break;
                    };
                    let mgr = HostManager { inner };
                    if !mgr.inner.polling_active.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = mgr.poll_host_inner(&uuid, force, Some(&signal));
                    delay = Duration::from_millis(mgr.next_poll_interval_ms(&uuid));
                }
            })
            .ok();
        t.poll_thread = handle;
    }

    /// Runs a single poll pass for an existing tracked host UUID.
    ///
    /// Returns `true` if visible state or persisted details changed.
    pub fn poll_host(&self, uuid: &str, force: bool) -> bool {
        self.poll_host_inner(uuid, force, None)
    }
}

impl Drop for HostManager {
    fn drop(&mut self) {
        if Arc::strong_count(&self.inner) == 1 {
            self.shutdown();
        }
    }
}
