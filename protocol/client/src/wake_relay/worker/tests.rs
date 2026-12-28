//! Shared wake-relay worker decisions: start, streaming pause/resume, toggle-off, lock conflict,
//! re-enroll, leave cleanup, and no disk reads while polling or paused.

use super::*;
use crate::http::native_api::wake_relay::RelayAssignment;
use std::sync::atomic::AtomicUsize;

struct MockPeer {
    enrollments: Mutex<Vec<Vec<super::super::driver::Enrollment>>>,
    stopped: AtomicUsize,
}

struct MockPeerHandle(Arc<MockPeer>);

impl RelayPeerHandle for MockPeerHandle {
    fn set_enrollments(&self, enrollments: Vec<super::super::driver::Enrollment>) {
        self.0.enrollments.lock().unwrap().push(enrollments);
    }
    fn status(&self) -> RelayStatus {
        RelayStatus {
            targets: 1,
            devices: 2,
            last_wake: Some(("Gaming PC".into(), 100, Status::HostAwake)),
            ..RelayStatus::default()
        }
    }
    fn stop(&self) {
        self.0.stopped.fetch_add(1, Ordering::SeqCst);
    }
}

struct FakeBackend {
    lock_blocked: AtomicBool,
    has_lan: AtomicBool,
    starts: AtomicUsize,
    leaves: AtomicUsize,
    asked: AtomicUsize,
    paired: Mutex<Vec<HostEntry>>,
    enroll_outcome: Mutex<Option<Outcome>>,
    ask_takes: Mutex<Duration>,
    loads: AtomicUsize,
    peer: Arc<MockPeer>,
}

impl FakeBackend {
    fn new(lock_blocked: bool) -> Arc<Self> {
        Arc::new(Self {
            lock_blocked: AtomicBool::new(lock_blocked),
            has_lan: AtomicBool::new(true),
            starts: AtomicUsize::new(0),
            leaves: AtomicUsize::new(0),
            asked: AtomicUsize::new(0),
            paired: Mutex::new(Vec::new()),
            enroll_outcome: Mutex::new(None),
            ask_takes: Mutex::new(Duration::ZERO),
            loads: AtomicUsize::new(0),
            peer: Arc::new(MockPeer {
                enrollments: Mutex::new(Vec::new()),
                stopped: AtomicUsize::new(0),
            }),
        })
    }
}

fn entry(uuid: &str, name: &str, address: &str) -> HostEntry {
    let mut entry = HostEntry::default();
    entry.shared.unique_id = uuid.into();
    entry.shared.name = name.into();
    entry.shared.address = address.into();
    entry
}

impl WorkerBackend for FakeBackend {
    fn try_lock(&self, dir: &Path) -> io::Result<Option<RelayProcessLock>> {
        if self.lock_blocked.load(Ordering::Acquire) {
            Ok(None)
        } else {
            try_acquire_process_lock(dir)
        }
    }
    fn has_lan(&self) -> bool {
        self.has_lan.load(Ordering::Acquire)
    }
    fn start_peer(&self) -> io::Result<Box<dyn RelayPeerHandle>> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(MockPeerHandle(self.peer.clone())))
    }
    fn load_saved(&self, dir: &Path) -> io::Result<Saved> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        saved::load(dir)
    }
    fn save_saved(&self, dir: &Path, saved: &Saved) -> io::Result<()> {
        saved::save(dir, saved)
    }
    fn paired_hosts(&self, _dir: &Path, _read_only: bool) -> Vec<HostEntry> {
        self.paired.lock().unwrap().clone()
    }
    fn ask_host(
        &self,
        _identity: &Arc<ClientIdentity>,
        _host: &HostEntry,
        _asking: Ask,
    ) -> Outcome {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let takes = *self.ask_takes.lock().unwrap();
        std::thread::sleep(takes);
        self.enroll_outcome
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| Outcome::Unreachable("offline".into()))
    }
    fn leave_hosts(
        &self,
        _saved: &Saved,
        _identity: &Arc<ClientIdentity>,
        dir: &Path,
        _read_only: bool,
    ) -> LeaveReport {
        self.leaves.fetch_add(1, Ordering::SeqCst);
        let _ = saved::remove(dir);
        LeaveReport {
            steps: Vec::new(),
            remove_error: None,
            had_failures: false,
        }
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nightjar-relay-worker-{tag}-{}-{}",
        std::process::id(),
        driver::unix_now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn wait_until(mut pred: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if pred() {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(pred(), "timed out waiting for wake relay worker transition");
}

fn assignment(target_id: &str) -> RelayAssignment {
    RelayAssignment {
        target_id: target_id.into(),
        target_name: "Gaming PC".into(),
        epoch: 1,
        secret: "a".repeat(64),
        macs: vec!["aa:bb:cc:dd:ee:ff".into()],
        broadcasts: vec!["192.168.1.255".into()],
        address: Some("192.168.1.50".into()),
        http_port: 47989,
        devices: vec!["c".repeat(64)],
        refresh_seconds: 300,
    }
}

#[test]
fn worker_starts_pauses_while_streaming_resumes_and_leaves_cleanly() {
    let dir = temp_dir("lifecycle");
    let id = Some(Arc::new(ClientIdentity::generate().expect("a key")));
    let backend = FakeBackend::new(false);
    let mut ctrl =
        WakeRelayController::with_backend(dir.clone(), false, Arc::new(|| {}), backend.clone());

    ctrl.sync(true, false, id.clone());
    wait_until(|| ctrl.status().running && backend.starts.load(Ordering::SeqCst) == 1);
    assert!(!ctrl.status().paused_for_stream);
    assert_eq!(ctrl.status().targets, 1);
    assert_eq!(ctrl.status().devices, 2);

    ctrl.sync(true, true, id.clone());
    wait_until(|| {
        ctrl.status().paused_for_stream && backend.peer.stopped.load(Ordering::SeqCst) == 1
    });

    ctrl.sync(true, false, id.clone());
    wait_until(|| !ctrl.status().paused_for_stream && backend.starts.load(Ordering::SeqCst) == 2);

    ctrl.sync(false, false, id.clone());
    wait_until(|| !ctrl.status().running && backend.peer.stopped.load(Ordering::SeqCst) == 2);

    ctrl.request_leave(id);
    wait_until(|| ctrl.take_leave_finished().is_some());
    assert_eq!(backend.leaves.load(Ordering::SeqCst), 1);

    let again_id = Some(Arc::new(ClientIdentity::generate().expect("a key")));
    for _ in 0..5 {
        ctrl.sync(false, false, again_id.clone());
    }
    std::thread::sleep(Duration::from_millis(40));
    assert!(ctrl.take_leave_finished().is_none());
    assert_eq!(backend.leaves.load(Ordering::SeqCst), 1);

    ctrl.stop_and_join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reenroll_waits_for_stream_and_retains_request_across_conflict_retry() {
    let dir = temp_dir("reenroll-guard");
    let id = Some(Arc::new(ClientIdentity::generate().expect("a key")));
    let backend = FakeBackend::new(false);
    *backend.paired.lock().unwrap() = vec![entry("pc-uid-2", "Gaming PC", "192.168.1.50")];
    let mut saved = Saved::default();
    saved.hosts.push(saved::SavedHost {
        host: "pc-uid-2".into(),
        name: "Gaming PC".into(),
        assignment: None,
        refused: Some("removed".into()),
    });
    saved::save(&dir, &saved).unwrap();

    let mut ctrl =
        WakeRelayController::with_backend(dir.clone(), false, Arc::new(|| {}), backend.clone());
    ctrl.sync(true, true, id.clone());
    ctrl.reenroll();
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(backend.starts.load(Ordering::SeqCst), 0);

    backend.lock_blocked.store(true, Ordering::Release);
    ctrl.sync(true, false, id.clone());
    wait_until(|| ctrl.status().conflict);
    assert_eq!(backend.starts.load(Ordering::SeqCst), 0);

    backend.lock_blocked.store(false, Ordering::Release);
    wait_until(|| {
        backend.asked.load(Ordering::SeqCst) >= 1 && backend.starts.load(Ordering::SeqCst) == 1
    });

    ctrl.request_leave(id);
    wait_until(|| ctrl.take_leave_finished().is_some());
    assert_eq!(backend.leaves.load(Ordering::SeqCst), 1);

    ctrl.stop_and_join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn initial_empty_saved_enrolls_paired_hosts_and_no_lan_stays_not_running() {
    let dir = temp_dir("initial-enroll");
    let id = Some(Arc::new(ClientIdentity::generate().expect("a key")));
    let backend = FakeBackend::new(false);
    *backend.paired.lock().unwrap() = vec![entry("pc-uid-1", "Gaming PC", "192.168.1.50")];
    *backend.enroll_outcome.lock().unwrap() =
        Some(Outcome::Assigned(Box::new(assignment("pc-uid-1"))));

    let mut ctrl =
        WakeRelayController::with_backend(dir.clone(), false, Arc::new(|| {}), backend.clone());
    ctrl.sync(true, false, id.clone());
    wait_until(|| {
        backend.asked.load(Ordering::SeqCst) >= 1
            && !backend
                .peer
                .enrollments
                .lock()
                .unwrap()
                .last()
                .is_none_or(Vec::is_empty)
    });
    assert_eq!(backend.asked.load(Ordering::SeqCst), 1);

    let dir_no_lan = temp_dir("no-lan");
    let backend_no_lan = FakeBackend::new(false);
    backend_no_lan.has_lan.store(false, Ordering::Release);
    let mut ctrl2 = WakeRelayController::with_backend(
        dir_no_lan.clone(),
        false,
        Arc::new(|| {}),
        backend_no_lan.clone(),
    );
    ctrl2.sync(true, false, id);
    wait_until(|| ctrl2.status().problem.is_some());
    assert!(!ctrl2.status().running);

    ctrl2.stop_and_join();
    ctrl.stop_and_join();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir_no_lan);
}

#[test]
fn losing_the_lan_stops_the_peer_cleanly_and_it_returns_with_the_lan() {
    let dir = temp_dir("lan-loss");
    let id = Some(Arc::new(ClientIdentity::generate().expect("a key")));
    let backend = FakeBackend::new(false);
    *backend.paired.lock().unwrap() = vec![entry("pc-uid-4", "Gaming PC", "192.168.1.50")];
    *backend.enroll_outcome.lock().unwrap() =
        Some(Outcome::Assigned(Box::new(assignment("pc-uid-4"))));
    let mut ctrl =
        WakeRelayController::with_backend(dir.clone(), false, Arc::new(|| {}), backend.clone());
    ctrl.sync(true, false, id);
    wait_until(|| ctrl.status().running && backend.starts.load(Ordering::SeqCst) == 1);

    backend.has_lan.store(false, Ordering::Release);
    wait_until(|| {
        ctrl.status().problem == Some(Problem::NoLan)
            && backend.peer.stopped.load(Ordering::SeqCst) >= 1
    });
    assert!(!ctrl.status().running);

    backend.has_lan.store(true, Ordering::Release);
    wait_until(|| ctrl.status().running && backend.starts.load(Ordering::SeqCst) >= 2);

    ctrl.stop_and_join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn worker_surfaces_lock_conflict_when_cli_holds_lock() {
    let dir = temp_dir("conflict");
    let _cli_lock = try_acquire_process_lock(&dir)
        .unwrap()
        .expect("acquired lock");
    let backend = FakeBackend::new(true);
    let mut ctrl =
        WakeRelayController::with_backend(dir.clone(), false, Arc::new(|| {}), backend.clone());
    ctrl.sync(true, false, None);
    wait_until(|| ctrl.status().conflict);
    assert!(!ctrl.status().running);
    assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
    ctrl.stop_and_join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quitting_does_not_wait_for_a_pc_that_does_not_answer() {
    let dir = temp_dir("quit-while-asking");
    let backend = FakeBackend::new(false);
    *backend.ask_takes.lock().unwrap() = Duration::from_secs(10);
    *backend.paired.lock().unwrap() = vec![entry("pc-uid-3", "Gaming PC", "192.168.1.50")];
    let id = Some(Arc::new(ClientIdentity::generate().expect("a key")));
    let mut ctrl =
        WakeRelayController::with_backend(dir.clone(), false, Arc::new(|| {}), backend.clone());
    ctrl.sync(true, false, id);
    wait_until(|| backend.asked.load(Ordering::SeqCst) == 1);

    let started = std::time::Instant::now();
    ctrl.stop_and_join();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the worker waited {:?} for the PC",
        started.elapsed()
    );
    assert!(backend.peer.stopped.load(Ordering::SeqCst) > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saved_target_is_never_published_after_unpairing() {
    let dir = temp_dir("unpaired");
    let backend = FakeBackend::new(false);
    let id = Some(Arc::new(ClientIdentity::generate().expect("a key")));
    let mut ctrl =
        WakeRelayController::with_backend(dir.clone(), false, Arc::new(|| {}), backend.clone());
    *backend.paired.lock().unwrap() = vec![entry("pc", "PC", "desktop.local")];
    *backend.enroll_outcome.lock().unwrap() = Some(Outcome::Assigned(Box::new(assignment("pc"))));
    ctrl.sync(true, false, id.clone());
    wait_until(|| ctrl.status().has_saved);
    ctrl.sync(true, true, id.clone());
    wait_until(|| ctrl.status().paused_for_stream);
    backend.paired.lock().unwrap().clear();
    backend.peer.enrollments.lock().unwrap().clear();
    ctrl.sync(true, false, id);
    wait_until(|| !ctrl.status().paused_for_stream);
    ctrl.stop_and_join();
    assert!(
        backend
            .peer
            .enrollments
            .lock()
            .unwrap()
            .iter()
            .all(Vec::is_empty)
    );
    assert!(saved::load(&dir).unwrap().hosts.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn active_and_streaming_views_use_memory_and_park_on_condvar_without_disk_reads() {
    let dir = temp_dir("nodisk");
    let seed = Saved {
        hosts: vec![saved::SavedHost {
            host: "01".repeat(32),
            name: "Living Room".into(),
            assignment: Some(assignment(&"01".repeat(32))),
            refused: None,
        }],
    };
    saved::save(&dir, &seed).unwrap();

    let host_id = "01".repeat(32);
    let mut drv = Driver::new(seed, false);
    let _ = drv.set_hosts(&[(host_id.clone(), "Living Room".into())]);
    let _ = drv.on_result(&host_id, Outcome::NotOffered("off on PC".into()), 1);
    assert!(
        drv.hosts()
            .iter()
            .all(|h| h.devices.is_none() && h.off.is_some())
    );
    let status = build_active_status(&drv, &RelayStatus::default(), false);
    assert!(status.has_saved);

    let backend = FakeBackend::new(false);
    let mut ctrl =
        WakeRelayController::with_backend(dir.clone(), false, Arc::new(|| {}), backend.clone());
    ctrl.sync(true, false, None);
    wait_until(|| ctrl.status().running);
    assert_eq!(backend.loads.load(Ordering::SeqCst), 1);

    let _ = std::fs::remove_file(dir.join(saved::FILE_NAME));
    ctrl.sync(true, true, None);
    wait_until(|| ctrl.status().paused_for_stream);
    assert!(ctrl.status().has_saved);
    assert_eq!(backend.loads.load(Ordering::SeqCst), 1);

    let started_resume = std::time::Instant::now();
    ctrl.sync(true, false, None);
    wait_until(|| !ctrl.status().paused_for_stream && backend.starts.load(Ordering::SeqCst) >= 2);
    assert!(started_resume.elapsed() < POLL_TICK);

    ctrl.stop_and_join();
    let _ = std::fs::remove_dir_all(&dir);
}
