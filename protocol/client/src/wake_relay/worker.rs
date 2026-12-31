//! Shared in-process wake-relay worker for Desktop Nightjar and Android TV: manages the
//! background thread, owns `wake-relay.json` and its lock, pauses while streaming, backs off
//! on conflicts, re-enrolls, leaves, and exposes status without UI strings.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::driver::{self, Ask, Driver, Outcome, RelayStatus, Status, UdpLan, WakeRelayPeer};
use super::relay::{self, LeaveReport, LeaveStep};
use super::saved::{self, Saved};
use crate::hosts::HostEntry;
use crate::http::ClientIdentity;

pub type Waker = Arc<dyn Fn() + Send + Sync>;

const POLL_TICK: Duration = Duration::from_millis(500);
const CONFLICT_RETRY: Duration = Duration::from_secs(2);
/// How often the paired PCs are read again: one that was removed is not woken any more.
pub const HOSTS_REFRESH: Duration = Duration::from_secs(15);
/// The most [`WakeRelayController::stop_and_join`] waits for the worker.
const STOP_WAIT: Duration = Duration::from_millis(500);

/// A failure the worker surface needs to show in the app's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NoLan,
    Socket(String),
    Text(String),
}

/// Why a Leave ended unsuccessfully, structured so each app can word it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaveFailure {
    Busy,
    Message(String),
    Remove(String),
    Hosts(Vec<LeaveHostFailure>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaveHostFailure {
    NotPaired { name: String },
    Failed { name: String, why: String },
}

/// The relay worker's live state, without translated text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkerStatus {
    pub running: bool,
    pub paused_for_stream: bool,
    pub conflict: bool,
    pub targets: usize,
    pub devices: usize,
    pub refused: usize,
    pub last_wake: Option<(String, u64, Status)>,
    /// Devices on many other networks cannot reach it ([`RelayStatus::hard_to_reach`]).
    pub hard_to_reach: bool,
    pub problem: Option<Problem>,
    pub has_saved: bool,
    pub busy: bool,
}

/// Advisory file lock guarding `wake-relay.json` across GUI Nightjar and `nightjar wake-relay`.
pub struct RelayProcessLock(
    #[allow(dead_code, reason = "holds OS file lock while alive")] std::fs::File,
);

pub fn try_acquire_process_lock(dir: &Path) -> io::Result<Option<RelayProcessLock>> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("wake-relay.lock");
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true);
    // OS intent: restrict wake-relay lock file to owner on POSIX systems.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(RelayProcessLock(file))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

pub trait RelayPeerHandle: Send + Sync {
    fn set_enrollments(&self, enrollments: Vec<super::driver::Enrollment>);
    fn status(&self) -> RelayStatus;
    fn stop(&self);
}

impl RelayPeerHandle for WakeRelayPeer {
    fn set_enrollments(&self, enrollments: Vec<super::driver::Enrollment>) {
        WakeRelayPeer::set_enrollments(self, enrollments);
    }
    fn status(&self) -> RelayStatus {
        WakeRelayPeer::status(self)
    }
    fn stop(&self) {
        WakeRelayPeer::stop(self);
    }
}

pub trait WorkerBackend: Send + Sync + 'static {
    fn try_lock(&self, dir: &Path) -> io::Result<Option<RelayProcessLock>>;
    fn has_lan(&self) -> bool;
    fn start_peer(&self) -> io::Result<Box<dyn RelayPeerHandle>>;
    fn load_saved(&self, dir: &Path) -> io::Result<Saved>;
    fn save_saved(&self, dir: &Path, saved: &Saved) -> io::Result<()>;
    fn paired_hosts(&self, dir: &Path, read_only: bool) -> Vec<HostEntry>;
    fn ask_host(&self, identity: &Arc<ClientIdentity>, host: &HostEntry, asking: Ask) -> Outcome;
    fn leave_hosts(
        &self,
        saved: &Saved,
        identity: &Arc<ClientIdentity>,
        dir: &Path,
        read_only: bool,
    ) -> LeaveReport;
}

/// The default backend: shared LAN helpers, `hosts.json`, `identity.json`, and the Traverse peer.
pub struct LiveBackend {
    pub device_name: String,
    pub second_screen: bool,
}

impl Default for LiveBackend {
    fn default() -> Self {
        Self {
            device_name: "Nightjar".into(),
            second_screen: false,
        }
    }
}

impl WorkerBackend for LiveBackend {
    fn try_lock(&self, dir: &Path) -> io::Result<Option<RelayProcessLock>> {
        try_acquire_process_lock(dir)
    }
    fn has_lan(&self) -> bool {
        !relay::interfaces().is_empty()
    }
    fn start_peer(&self) -> io::Result<Box<dyn RelayPeerHandle>> {
        WakeRelayPeer::start(
            driver::relay_config(),
            Arc::new(UdpLan::new(relay::interfaces)),
        )
        .map(|peer| Box::new(peer) as Box<dyn RelayPeerHandle>)
    }
    fn load_saved(&self, dir: &Path) -> io::Result<Saved> {
        saved::load(dir)
    }
    fn save_saved(&self, dir: &Path, saved: &Saved) -> io::Result<()> {
        saved::save(dir, saved)
    }
    fn paired_hosts(&self, dir: &Path, read_only: bool) -> Vec<HostEntry> {
        relay::paired_entries(dir, read_only)
    }
    fn ask_host(&self, identity: &Arc<ClientIdentity>, host: &HostEntry, asking: Ask) -> Outcome {
        relay::ask(
            identity,
            host,
            asking,
            None,
            &self.device_name,
            self.second_screen,
        )
    }
    fn leave_hosts(
        &self,
        saved: &Saved,
        identity: &Arc<ClientIdentity>,
        dir: &Path,
        read_only: bool,
    ) -> LeaveReport {
        relay::leave_saved(
            saved,
            identity,
            dir,
            read_only,
            &self.device_name,
            self.second_screen,
        )
    }
}

fn has_saved_assignments(dir: &Path) -> bool {
    saved::load(dir).is_ok_and(|s| {
        s.hosts
            .iter()
            .any(|h| h.assignment.is_some() || h.refused.is_some())
    })
}

#[derive(Default)]
struct SharedState {
    enabled: bool,
    streaming: bool,
    shutdown: bool,
    peer: Option<std::sync::Weak<dyn RelayPeerHandle>>,
    worker_done: bool,
    identity: Option<Arc<ClientIdentity>>,
    reenroll_seq: u64,
    seen_reenroll: u64,
    leave_seq: u64,
    seen_leave: u64,
    status: WorkerStatus,
    leave_done: Option<Result<(), LeaveFailure>>,
}

/// Manages the background wake-relay thread when the relay switch is on.
pub struct WakeRelayController {
    store_dir: PathBuf,
    read_only: bool,
    waker: Waker,
    shared: Arc<Mutex<SharedState>>,
    wake: Arc<(Mutex<()>, Condvar)>,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    backend: Arc<dyn WorkerBackend>,
}

impl WakeRelayController {
    pub fn new(store_dir: PathBuf, read_only: bool, waker: Waker) -> Self {
        Self::with_backend(
            store_dir,
            read_only,
            waker,
            Arc::new(LiveBackend::default()),
        )
    }

    pub fn with_device_name(
        store_dir: PathBuf,
        read_only: bool,
        waker: Waker,
        device_name: impl Into<String>,
        second_screen: bool,
    ) -> Self {
        Self::with_backend(
            store_dir,
            read_only,
            waker,
            Arc::new(LiveBackend {
                device_name: device_name.into(),
                second_screen,
            }),
        )
    }

    pub fn with_backend(
        store_dir: PathBuf,
        read_only: bool,
        waker: Waker,
        backend: Arc<dyn WorkerBackend>,
    ) -> Self {
        let has_saved = has_saved_assignments(&store_dir);
        Self {
            store_dir,
            read_only,
            waker,
            shared: Arc::new(Mutex::new(SharedState {
                status: WorkerStatus {
                    has_saved,
                    ..WorkerStatus::default()
                },
                ..SharedState::default()
            })),
            wake: Arc::new((Mutex::new(()), Condvar::new())),
            stop_flag: Arc::new(AtomicBool::new(false)),
            worker: None,
            backend,
        }
    }

    /// Synchronizes desired enabled/streaming/identity state and manages worker lifecycle.
    pub fn sync(&mut self, enabled: bool, streaming: bool, identity: Option<Arc<ClientIdentity>>) {
        let (should_run, worker_done, notify) = {
            let mut st = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let leave_pending = st.leave_seq > st.seen_leave || st.status.busy;
            let effective_enabled = enabled && !leave_pending;
            let was_active = st.enabled
                || st.status.running
                || st.status.paused_for_stream
                || st.status.conflict;
            let changed = st.enabled != effective_enabled
                || st.streaming != streaming
                || st.identity.is_some() != identity.is_some();
            st.enabled = effective_enabled;
            st.streaming = streaming;
            st.identity = identity;
            let should_run = !st.shutdown && (st.enabled || leave_pending);
            if !st.enabled && !leave_pending && was_active {
                st.status.running = false;
                st.status.paused_for_stream = false;
                st.status.conflict = false;
                st.status.problem = None;
            }
            (should_run, st.worker_done, changed)
        };
        if notify {
            self.notify_worker();
        }
        if should_run && (worker_done || self.worker.as_ref().is_none_or(JoinHandle::is_finished)) {
            if let Some(old) = self.worker.take() {
                let _ = old.join();
            }
            self.spawn_worker();
        }
    }

    pub fn reenroll(&mut self) {
        {
            let mut st = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            st.reenroll_seq += 1;
        }
        self.notify_worker();
    }

    pub fn request_leave(&mut self, identity: Option<Arc<ClientIdentity>>) {
        let worker_done = {
            let mut st = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            st.leave_seq += 1;
            st.status.busy = true;
            st.enabled = false;
            if let Some(id) = identity {
                st.identity = Some(id);
            }
            st.worker_done
        };
        self.notify_worker();
        if worker_done || self.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            if let Some(old) = self.worker.take() {
                let _ = old.join();
            }
            self.spawn_worker();
        }
    }

    pub fn take_leave_finished(&mut self) -> Option<Result<(), LeaveFailure>> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .leave_done
            .take()
    }

    pub fn status(&self) -> WorkerStatus {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .clone()
    }

    /// Ends the worker, waiting at most [`STOP_WAIT`]. A worker asking a PC that sleeps hears
    /// nothing for many seconds; one still busy then ends by itself or with the process.
    pub fn stop_and_join(&mut self) {
        // The worker can be waiting for an HTTP reply. Stop the network peer now.
        let peer = {
            let mut st = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            st.shutdown = true;
            st.enabled = false;
            st.peer.take().and_then(|peer| peer.upgrade())
        };
        if let Some(peer) = peer {
            peer.stop();
        }
        self.stop_flag.store(true, Ordering::Release);
        self.notify_worker();
        if let Some(handle) = self.worker.take() {
            let deadline = Instant::now() + STOP_WAIT;
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }

    fn notify_worker(&self) {
        let (lock, cvar) = &*self.wake;
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        cvar.notify_all();
    }

    fn spawn_worker(&mut self) {
        self.stop_flag.store(false, Ordering::Release);
        {
            let mut st = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            st.worker_done = false;
        }
        let shared = self.shared.clone();
        let wake = self.wake.clone();
        let dir = self.store_dir.clone();
        let read_only = self.read_only;
        let waker = self.waker.clone();
        let backend = self.backend.clone();
        let stop_flag = self.stop_flag.clone();
        match std::thread::Builder::new()
            .name("wake-relay".into())
            .spawn(move || {
                run_worker_loop(
                    &dir, read_only, &shared, &wake, &waker, &*backend, &stop_flag,
                );
            }) {
            Ok(handle) => self.worker = Some(handle),
            Err(e) => {
                let mut st = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                st.status.problem = Some(Problem::Text(e.to_string()));
                st.status.busy = false;
                drop(st);
                (self.waker)();
            }
        }
    }
}

impl Drop for WakeRelayController {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

struct ActiveRelay {
    driver: Driver,
    peer: Option<Arc<dyn RelayPeerHandle>>,
    _lock: RelayProcessLock,
    last_hosts_sync: Option<Instant>,
}

fn update_view(shared: &Mutex<SharedState>, waker: &Waker, next: WorkerStatus) {
    let changed = {
        let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
        let differs = st.status != next;
        st.status = next;
        differs
    };
    if changed {
        (waker)();
    }
}

fn wait_for(wake: &(Mutex<()>, Condvar), duration: Duration) {
    let (lock, cvar) = wake;
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let _ = cvar.wait_timeout(guard, duration);
}

fn driver_has_saved(driver: &Driver) -> bool {
    driver
        .hosts()
        .iter()
        .any(|h| h.devices.is_some() || h.refused.is_some() || h.off.is_some())
}

fn build_active_status(
    driver: &Driver,
    peer_status: &RelayStatus,
    paused_for_stream: bool,
) -> WorkerStatus {
    let views = driver.hosts();
    let refused = views.iter().filter(|h| h.refused.is_some()).count();
    let has_saved = views
        .iter()
        .any(|h| h.devices.is_some() || h.refused.is_some() || h.off.is_some());
    let problem = peer_status
        .stun_error
        .as_ref()
        .or(peer_status.dht_error.as_ref())
        .cloned()
        .map(Problem::Text);
    WorkerStatus {
        running: true,
        paused_for_stream,
        conflict: false,
        targets: peer_status.targets,
        devices: peer_status.devices,
        refused,
        last_wake: peer_status.last_wake.clone(),
        hard_to_reach: peer_status.hard_to_reach(),
        problem,
        has_saved,
        busy: false,
    }
}

/// Blocks while streaming is active until `sync` clears streaming, disables/shuts down the worker,
/// or requests Leave. Acquires `wake.0` before checking `shared` so transitions never miss a wake.
fn wait_streaming_wake(
    wake: &(Mutex<()>, Condvar),
    shared: &Mutex<SharedState>,
    stop_flag: &AtomicBool,
) {
    let (lock, cvar) = wake;
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if stop_flag.load(Ordering::Acquire) {
            return;
        }
        {
            let st = shared.lock().unwrap_or_else(|e| e.into_inner());
            if !st.streaming || !st.enabled || st.shutdown || st.leave_seq > st.seen_leave {
                return;
            }
        }
        guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
    }
}

fn run_worker_loop(
    dir: &Path,
    read_only: bool,
    shared: &Mutex<SharedState>,
    wake: &(Mutex<()>, Condvar),
    waker: &Waker,
    backend: &dyn WorkerBackend,
    stop_flag: &AtomicBool,
) {
    let mut active: Option<ActiveRelay> = None;
    let mut last_peer_status = RelayStatus::default();
    loop {
        let (
            enabled,
            streaming,
            shutdown,
            identity,
            reenroll_seq,
            seen_reenroll,
            leave_seq,
            seen_leave,
        ) = {
            let st = shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                st.enabled,
                st.streaming,
                st.shutdown,
                st.identity.clone(),
                st.reenroll_seq,
                st.seen_reenroll,
                st.leave_seq,
                st.seen_leave,
            )
        };
        if shutdown || stop_flag.load(Ordering::Acquire) {
            break;
        }
        if leave_seq > seen_leave {
            if let Some(mut running) = active.take() {
                if let Some(peer) = running.peer.take() {
                    peer.stop();
                }
                if running.driver.take_changed() {
                    let _ = backend.save_saved(dir, &running.driver.saved());
                }
            }
            let outcome = perform_leave(dir, read_only, identity.as_ref(), backend);
            let has_saved = has_saved_assignments(dir);
            {
                let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                st.seen_leave = leave_seq;
                st.enabled = false;
                st.worker_done = true;
                st.leave_done = Some(outcome);
                st.status = WorkerStatus {
                    has_saved,
                    ..WorkerStatus::default()
                };
            }
            (waker)();
            return;
        }
        if !enabled {
            if let Some(mut relay) = active.take() {
                if let Some(peer) = relay.peer.take() {
                    peer.stop();
                }
                if relay.driver.take_changed() {
                    let _ = backend.save_saved(dir, &relay.driver.saved());
                }
            }
            let has_saved = has_saved_assignments(dir);
            let notify_exit = {
                let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                if !st.shutdown
                    && !stop_flag.load(Ordering::Acquire)
                    && (st.leave_seq > st.seen_leave || st.enabled)
                {
                    continue;
                }
                st.worker_done = true;
                let leave_pending = st.leave_seq > st.seen_leave;
                let final_status = WorkerStatus {
                    has_saved,
                    busy: leave_pending,
                    ..WorkerStatus::default()
                };
                let changed = st.status != final_status;
                st.status = final_status;
                changed
            };
            if notify_exit {
                (waker)();
            }
            return;
        }
        if reenroll_seq > seen_reenroll && !streaming {
            if let Some(mut old) = active.take() {
                if let Some(peer) = old.peer.take() {
                    peer.stop();
                }
                if old.driver.take_changed() {
                    let _ = backend.save_saved(dir, &old.driver.saved());
                }
            }
            if !start_active(dir, backend, true, &mut active, shared, waker) {
                wait_for(wake, CONFLICT_RETRY);
                continue;
            }
            let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
            st.seen_reenroll = reenroll_seq;
        }
        if active.is_none() && streaming {
            wait_streaming_wake(wake, shared, stop_flag);
            continue;
        }
        if active.is_none()
            && !streaming
            && !start_active(dir, backend, false, &mut active, shared, waker)
        {
            wait_for(wake, CONFLICT_RETRY);
            continue;
        }
        if let Some(relay) = active.as_mut() {
            if streaming {
                if let Some(peer) = relay.peer.take() {
                    last_peer_status = peer.status();
                    peer.stop();
                }
                let next = build_active_status(&relay.driver, &last_peer_status, true);
                update_view(shared, waker, next);
                wait_streaming_wake(wake, shared, stop_flag);
                continue;
            }
            if !backend.has_lan() {
                if let Some(peer) = relay.peer.take() {
                    last_peer_status = peer.status();
                    peer.stop();
                }
                let next = WorkerStatus {
                    running: false,
                    problem: Some(Problem::NoLan),
                    has_saved: driver_has_saved(&relay.driver),
                    ..WorkerStatus::default()
                };
                update_view(shared, waker, next);
                wait_for(wake, CONFLICT_RETRY);
                continue;
            }
            if relay.peer.is_none() {
                match backend.start_peer() {
                    Ok(peer) => {
                        let peer: Arc<dyn RelayPeerHandle> = peer.into();
                        let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                        if st.shutdown || !st.enabled || st.streaming {
                            drop(st);
                            peer.stop();
                            continue;
                        }
                        st.peer = Some(Arc::downgrade(&peer));
                        relay.last_hosts_sync = None;
                        relay.peer = Some(peer);
                    }
                    Err(e) => {
                        let next = WorkerStatus {
                            running: false,
                            problem: Some(Problem::Socket(e.to_string())),
                            has_saved: driver_has_saved(&relay.driver),
                            ..WorkerStatus::default()
                        };
                        update_view(shared, waker, next);
                        wait_for(wake, CONFLICT_RETRY);
                        continue;
                    }
                }
            }
            if let Some(identity) = identity.as_ref() {
                let hosts_due = relay
                    .last_hosts_sync
                    .is_none_or(|synced| synced.elapsed() >= HOSTS_REFRESH);
                let ask_due = !relay.driver.due(driver::unix_now()).is_empty();
                if hosts_due || ask_due {
                    let records = backend.paired_hosts(dir, read_only);
                    let listed: Vec<(String, String)> = records
                        .iter()
                        .map(|r| (r.shared.unique_id.clone(), relay::display_name(&r.shared)))
                        .collect();
                    let _ = relay.driver.set_hosts(&listed);
                    // Validate saved targets on every start/resume, before an RPC can block.
                    if let Some(peer) = &relay.peer {
                        peer.set_enrollments(relay.driver.enrollments());
                    }
                    relay.last_hosts_sync = Some(Instant::now());
                    for (id, asking) in relay.driver.due(driver::unix_now()) {
                        let st = shared.lock().unwrap_or_else(|e| e.into_inner());
                        if !st.enabled
                            || st.streaming
                            || st.shutdown
                            || st.leave_seq > st.seen_leave
                        {
                            break;
                        }
                        drop(st);
                        let Some(record) = records.iter().find(|r| r.shared.unique_id == id) else {
                            continue;
                        };
                        let outcome = backend.ask_host(identity, record, asking);
                        let _ = relay.driver.on_result(&id, outcome, driver::unix_now());
                    }
                }
            }
            if relay.driver.take_changed() {
                if let Some(peer) = relay.peer.as_ref().filter(|_| identity.is_some()) {
                    peer.set_enrollments(relay.driver.enrollments());
                }
                if let Err(e) = backend.save_saved(dir, &relay.driver.saved()) {
                    eprintln!(
                        "nightjar: wake-relay: {} cannot be saved: {e}",
                        saved::FILE_NAME
                    );
                }
            }
            if let Some(peer) = relay.peer.as_ref() {
                last_peer_status = peer.status();
            }
            let next = build_active_status(&relay.driver, &last_peer_status, false);
            update_view(shared, waker, next);
        }
        wait_for(wake, POLL_TICK);
    }
    if let Some(mut relay) = active.take() {
        if let Some(peer) = relay.peer.take() {
            peer.stop();
        }
        if relay.driver.take_changed() {
            let _ = backend.save_saved(dir, &relay.driver.saved());
        }
    }
    let has_saved = has_saved_assignments(dir);
    let notify_exit = {
        let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
        st.worker_done = true;
        let final_status = WorkerStatus {
            has_saved,
            busy: st.leave_seq > st.seen_leave,
            ..WorkerStatus::default()
        };
        let changed = st.status != final_status;
        st.status = final_status;
        changed
    };
    if notify_exit {
        (waker)();
    }
}

fn start_active(
    dir: &Path,
    backend: &dyn WorkerBackend,
    enroll_again: bool,
    active: &mut Option<ActiveRelay>,
    shared: &Mutex<SharedState>,
    waker: &Waker,
) -> bool {
    let lock = match backend.try_lock(dir) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            update_view(
                shared,
                waker,
                WorkerStatus {
                    conflict: true,
                    has_saved: has_saved_assignments(dir),
                    ..WorkerStatus::default()
                },
            );
            return false;
        }
        Err(e) => {
            update_view(
                shared,
                waker,
                WorkerStatus {
                    problem: Some(Problem::Text(e.to_string())),
                    has_saved: has_saved_assignments(dir),
                    ..WorkerStatus::default()
                },
            );
            return false;
        }
    };
    let saved = match backend.load_saved(dir) {
        Ok(saved) => saved,
        Err(e) => {
            update_view(
                shared,
                waker,
                WorkerStatus {
                    problem: Some(Problem::Text(e.to_string())),
                    has_saved: true,
                    ..WorkerStatus::default()
                },
            );
            return false;
        }
    };
    let driver = Driver::new(saved, enroll_again);
    *active = Some(ActiveRelay {
        driver,
        peer: None,
        _lock: lock,
        last_hosts_sync: None,
    });
    true
}

fn perform_leave(
    dir: &Path,
    read_only: bool,
    identity: Option<&Arc<ClientIdentity>>,
    backend: &dyn WorkerBackend,
) -> Result<(), LeaveFailure> {
    let _lock = match backend.try_lock(dir) {
        Ok(Some(lock)) => lock,
        Ok(None) => return Err(LeaveFailure::Busy),
        Err(e) => return Err(LeaveFailure::Message(e.to_string())),
    };
    let saved = backend
        .load_saved(dir)
        .map_err(|e| LeaveFailure::Message(e.to_string()))?;
    let Some(identity) = identity else {
        let _ = saved::remove(dir);
        return Ok(());
    };
    let report = backend.leave_hosts(&saved, identity, dir, read_only);
    if let Some(err) = report.remove_error {
        return Err(LeaveFailure::Remove(err));
    }
    if report.had_failures {
        let items: Vec<LeaveHostFailure> = report
            .steps
            .into_iter()
            .filter_map(|step| match step {
                LeaveStep::NotPaired { name } => Some(LeaveHostFailure::NotPaired { name }),
                LeaveStep::Failed { name, why } => Some(LeaveHostFailure::Failed { name, why }),
                _ => None,
            })
            .collect();
        if !items.is_empty() {
            return Err(LeaveFailure::Hosts(items));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
