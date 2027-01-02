//! DualSense direct feedback on LG webOS TVs: USB `/dev/hidraw*`, Bluetooth webOS service
//! (`com.webos.service.bluetooth2/hid/internal/sendData`) and Bluetooth `/dev/hidraw*`, with
//! automatic per-feature fallback to SDL's ordinary controller path.
//!
//! All device discovery and HID/Luna writes run on a dedicated per-pad worker thread with a
//! newest-wins state mailbox so the UI, render and input threads never block.
//!
//! Ported in part from Aurora TV (`dualsense_hid.c`, GuiDev1994/aurora-tv, GPL-3.0) and Punktfunk
//! `client-webos` (`src/platform/webos/dualsense.rs`, Copyright (c) 2026 unom - Enrico Bühler,
//! MIT OR Apache-2.0), changed by Rubylight, 2027-01-02: reuses Nightjar's shared DualSense
//! report builders in `nightjar_desktop_config::dualsense_reports`, never blocks the main loop,
//! and reports live routes to both logs and Controller test.

pub mod hidraw;
pub mod ls2;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_desktop_config::dualsense_reports::{OutputState, SONY_VENDOR_ID, is_dualsense_pid};
use nightjar_desktop_config::strings::tr;

use crate::sdl::pad;

use self::hidraw::{BusKind, DiscoveredPad, HidWrite, HidWriteOutcome};
use self::ls2::{LunaBus, SendOutcome};

/// Persistent write failures in a row before declaring a hidraw transport gone and falling back.
const MAX_CONSECUTIVE_ERRORS: u32 = 3;

/// Active transport path for one DualSense controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transport {
    /// Background probe still running; falls back to SDL until ready.
    #[default]
    Probing,
    /// Wired USB `/dev/hidraw*` (`0x02` output reports).
    UsbHidraw,
    /// Bluetooth via `com.webos.service.bluetooth2/hid/internal/sendData` (`0x31` reports).
    BluetoothService,
    /// Bluetooth via `/dev/hidraw*` (`0x31` reports).
    BluetoothHidraw,
    /// Direct path unavailable or failed; ordinary SDL rumble + light bar stay active.
    StandardSdl,
}

/// Live route and capabilities of one DualSense controller, shared between its worker and the UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteStatus {
    pub transport: Transport,
    /// Hardware `(vendor, product)` discovered from hidraw / `/proc/bus/input/devices`.
    pub identity: Option<(u16, u16)>,
    /// Incremented whenever transport or capabilities change so the UI refreshes `PadsView`.
    pub revision: u64,
}

impl RouteStatus {
    /// Whether direct DualSense HID/Luna output is carrying adaptive triggers and lightbar.
    pub fn has_direct_hid(&self) -> bool {
        matches!(
            self.transport,
            Transport::UsbHidraw | Transport::BluetoothService | Transport::BluetoothHidraw
        )
    }

    /// Plain localized description shown in Controller test (no raw paths or protocol codes).
    pub fn controller_test_label(&self) -> Option<String> {
        let text = match self.transport {
            Transport::Probing => return None,
            Transport::UsbHidraw => tr("DualSense over USB: triggers and light"),
            Transport::BluetoothService => {
                tr("DualSense over Bluetooth (TV service): triggers and light")
            }
            Transport::BluetoothHidraw => tr("DualSense over Bluetooth: triggers and light"),
            Transport::StandardSdl => tr("Standard controller path: ordinary vibration and light"),
        };
        Some(text.to_owned())
    }
}

/// Identity information captured on the UI thread when SDL opens a controller.
#[derive(Clone, Debug)]
pub struct PadSpec {
    pub slot: u8,
    pub vendor: u16,
    pub product: u16,
    pub kind: i32,
    pub path: Option<String>,
    pub serial: String,
}

impl PadSpec {
    /// Whether this SDL controller is a Sony DualSense or DualSense Edge.
    pub fn is_dualsense(&self) -> bool {
        self.kind == pad::TYPE_PS5
            || (self.vendor == SONY_VENDOR_ID && is_dualsense_pid(self.product))
    }
}

/// Remembered trigger effects for one controller number so Control Center pause/resume and
/// player-order handovers keep both triggers consistent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TriggerMemory {
    pub left: Option<(u8, [u8; 10])>,
    pub right: Option<(u8, [u8; 10])>,
}

impl TriggerMemory {
    pub fn record(
        &mut self,
        flags: u8,
        type_left: u8,
        type_right: u8,
        left: &[u8; 10],
        right: &[u8; 10],
    ) {
        if flags & 0x08 != 0 {
            self.left = Some((type_left, *left));
        }
        if flags & 0x04 != 0 {
            self.right = Some((type_right, *right));
        }
    }

    pub fn apply_to(&self, state: &mut OutputState) {
        let mut flags = 0u8;
        let (mut type_left, mut left) = (0u8, [0u8; 10]);
        let (mut type_right, mut right) = (0u8, [0u8; 10]);
        if let Some((mode, params)) = self.left {
            flags |= 0x08;
            type_left = mode;
            left = params;
        }
        if let Some((mode, params)) = self.right {
            flags |= 0x04;
            type_right = mode;
            right = params;
        }
        if flags != 0 {
            state.apply_triggers(flags, type_left, type_right, &left, &right);
        }
    }
}

struct MailboxInner {
    pending: Option<OutputState>,
    stop: bool,
    release_on_stop: bool,
}

struct Shared {
    mailbox: Mutex<MailboxInner>,
    wake: Condvar,
    route: Mutex<RouteStatus>,
    alive: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Self {
            mailbox: Mutex::new(MailboxInner {
                pending: None,
                stop: false,
                release_on_stop: false,
            }),
            wake: Condvar::new(),
            route: Mutex::new(RouteStatus::default()),
            alive: AtomicBool::new(true),
        }
    }

    fn post(&self, state: OutputState) {
        let mut m = self.mailbox.lock().unwrap_or_else(|p| p.into_inner());
        if m.stop {
            return;
        }
        // Newest wins: replace any unconsumed state without blocking the caller.
        m.pending = Some(state);
        self.wake.notify_one();
    }

    fn stop(&self, release: bool) {
        let mut m = self.mailbox.lock().unwrap_or_else(|p| p.into_inner());
        m.stop = true;
        m.release_on_stop = release;
        if release {
            let mut off = m.pending.unwrap_or_default();
            off.release_triggers();
            m.pending = Some(off);
        } else {
            m.pending = None;
        }
        self.wake.notify_one();
    }

    fn set_route(&self, transport: Transport, identity: Option<(u16, u16)>) {
        let mut route = self.route.lock().unwrap_or_else(|p| p.into_inner());
        let changed = route.transport != transport || route.identity != identity;
        route.transport = transport;
        if identity.is_some() {
            route.identity = identity;
        }
        if changed {
            route.revision = route.revision.wrapping_add(1);
            drop(route);
            crate::sdl::wake();
        }
    }
}

/// Non-blocking handle to one DualSense controller's background HID/Luna worker.
pub struct DualSensePad {
    shared: Arc<Shared>,
    state: OutputState,
    paused: bool,
    last_revision: u64,
    worker: Option<JoinHandle<()>>,
}

impl DualSensePad {
    /// Spawns a background discovery and output worker for `spec`. Returns immediately without
    /// touching `/dev/hidraw*` or Luna on the caller's thread.
    pub fn spawn(spec: PadSpec) -> Option<Self> {
        if !spec.is_dualsense() {
            return None;
        }
        let shared = Arc::new(Shared::new());
        let worker_shared = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name(format!("ds5-hid-{}", spec.slot))
            .spawn(move || run_live_worker(spec, worker_shared))
            .ok()?;
        Some(Self {
            shared,
            state: OutputState::default(),
            paused: false,
            last_revision: 0,
            worker: Some(worker),
        })
    }

    /// Spawns a worker driven by a caller-supplied backend (for fake-hidraw unit tests).
    #[cfg(test)]
    pub(crate) fn spawn_with_backend(slot: u8, backend: Backend) -> Self {
        let shared = Arc::new(Shared::new());
        let worker_shared = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name(format!("ds5-test-{slot}"))
            .spawn(move || run_worker_with_backend(slot, backend, worker_shared))
            .expect("spawn test worker");
        Self {
            shared,
            state: OutputState::default(),
            paused: false,
            last_revision: 0,
            worker: Some(worker),
        }
    }

    /// Returns a snapshot of the live route status.
    pub fn route(&self) -> RouteStatus {
        self.shared
            .route
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Returns `true` once whenever the worker updated its transport/capabilities since the last
    /// check.
    pub fn take_route_changed(&mut self) -> bool {
        let rev = self
            .shared
            .route
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .revision;
        if rev != self.last_revision {
            self.last_revision = rev;
            true
        } else {
            false
        }
    }

    /// Whether direct HID/Luna output is currently active for triggers and lightbar.
    pub fn has_direct_hid(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire) && self.route().has_direct_hid()
    }

    /// Applies an adaptive trigger update and queues the newest state to the worker.
    pub fn set_adaptive_triggers(
        &mut self,
        flags: u8,
        type_left: u8,
        type_right: u8,
        left: &[u8; 10],
        right: &[u8; 10],
    ) {
        self.state
            .apply_triggers(flags, type_left, type_right, left, right);
        if !self.paused {
            self.shared.post(self.state);
        }
    }

    /// Releases both adaptive triggers back to mode `0x00` (stream end / unplug cleanup).
    pub fn release_triggers(&mut self) {
        self.state.release_triggers();
        self.shared.post(self.state);
    }

    /// Sets the lightbar color through the DualSense output report.
    pub fn set_lightbar(&mut self, rgb: [u8; 3]) {
        self.state.lightbar = Some(rgb);
        self.shared.post(self.state);
    }

    /// Sets the five player indicator LEDs (low 5 bits).
    pub fn set_player_leds(&mut self, bits: u8) {
        self.state.player_leds = Some(bits & 0x1F);
        self.shared.post(self.state);
    }

    /// Pauses adaptive triggers while the Control Center is open or the app is in the background
    /// (sending mode `0x00` so triggers relax), and replays the remembered triggers on resume.
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if paused {
            if self.state.triggers_owned {
                let mut relaxed = self.state;
                relaxed.release_triggers();
                self.shared.post(relaxed);
            }
        } else if self.state.triggers_owned {
            self.shared.post(self.state);
        }
    }

    /// Stops the worker without blocking the caller's thread. When `release` is true, the worker
    /// sends one final report releasing trigger resistance before closing.
    pub fn close(mut self, release: bool) {
        self.shared.stop(release);
        // Intentionally detach on live disconnect so a sleeping Bluetooth link never stalls the
        // UI/render thread.
        self.worker = None;
    }

    /// Stops the worker and joins it (used in unit tests for deterministic assertions).
    #[cfg(test)]
    pub(crate) fn close_and_join(mut self, release: bool) {
        self.shared.stop(release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for DualSensePad {
    fn drop(&mut self) {
        self.shared.stop(false);
    }
}

/// Abstract Bluetooth Luna sender so tests can simulate Luna success, refusal, or stall.
pub(crate) trait BtServiceSend: Send {
    fn send(&mut self, slot: u8, address: &str, report: &[u8]) -> SendOutcome;
}

impl BtServiceSend for LunaBus {
    fn send(&mut self, slot: u8, address: &str, report: &[u8]) -> SendOutcome {
        LunaBus::send(self, slot, address, report)
    }
}

/// Concrete transport owned exclusively by the DualSense worker thread.
pub(crate) enum Backend {
    Usb {
        hid: Box<dyn HidWrite>,
        identity: (u16, u16),
    },
    Bluetooth {
        address: Option<String>,
        service: Option<Box<dyn BtServiceSend>>,
        hid: Option<Box<dyn HidWrite>>,
        identity: (u16, u16),
    },
}

fn run_live_worker(spec: PadSpec, shared: Arc<Shared>) {
    let serial_opt = (!spec.serial.is_empty()).then_some(spec.serial.as_str());
    let Some((discovered, hid_opt)) =
        hidraw::discover_live(spec.path.as_deref(), serial_opt, spec.vendor, spec.product)
    else {
        crate::logf!(
            "dualsense pad {}: direct path unavailable (no hidraw or Bluetooth match); using standard controller path",
            spec.slot
        );
        shared.set_route(Transport::StandardSdl, None);
        shared.alive.store(false, Ordering::Release);
        return;
    };

    let identity = (discovered.vendor, discovered.product);
    let backend = match discovered.bus {
        BusKind::Usb => {
            let Some(hid) = hid_opt else {
                crate::logf!(
                    "dualsense pad {}: USB hidraw unavailable; using standard controller path",
                    spec.slot
                );
                shared.set_route(Transport::StandardSdl, Some(identity));
                shared.alive.store(false, Ordering::Release);
                return;
            };
            crate::logf!(
                "dualsense pad {}: USB via {} (triggers, light)",
                spec.slot,
                hid.path()
            );
            Some(Backend::Usb {
                hid: Box::new(hid),
                identity,
            })
        }
        BusKind::Bluetooth => open_bluetooth_backend(spec.slot, discovered, hid_opt, identity),
    };

    match backend {
        Some(backend) => run_worker_with_backend(spec.slot, backend, shared),
        None => {
            crate::logf!(
                "dualsense pad {}: Bluetooth direct path unavailable; using standard controller path",
                spec.slot
            );
            shared.set_route(Transport::StandardSdl, Some(identity));
            shared.alive.store(false, Ordering::Release);
        }
    }
}

fn open_bluetooth_backend(
    slot: u8,
    discovered: DiscoveredPad,
    hid_opt: Option<hidraw::RealHidraw>,
    identity: (u16, u16),
) -> Option<Backend> {
    let mut service: Option<Box<dyn BtServiceSend>> = None;
    if let Some(addr) = discovered.bt_address.as_deref() {
        match LunaBus::open() {
            Ok(mut bus) => {
                // Probe with a no-op 0x31 report (zero valid flags) so neither rumble nor triggers
                // nor lightbar are disturbed while checking service permission.
                let probe = OutputState::default().bt_report(0);
                match bus.probe(addr, &probe) {
                    Ok(()) => {
                        crate::logf!(
                            "dualsense pad {slot}: Bluetooth via webOS service (triggers, light)"
                        );
                        service = Some(Box::new(bus));
                    }
                    Err(e) => {
                        crate::logf!(
                            "dualsense pad {slot}: Bluetooth service probe declined ({e}); trying hidraw"
                        );
                    }
                }
            }
            Err(e) => {
                crate::logf!(
                    "dualsense pad {slot}: Bluetooth service unavailable ({e}); trying hidraw"
                );
            }
        }
    }

    let hid: Option<Box<dyn HidWrite>> = hid_opt.map(|h| {
        if service.is_none() {
            crate::logf!(
                "dualsense pad {slot}: Bluetooth via {} (triggers, light)",
                h.path()
            );
        }
        Box::new(h) as Box<dyn HidWrite>
    });

    if service.is_none() && hid.is_none() {
        return None;
    }

    Some(Backend::Bluetooth {
        address: discovered.bt_address,
        service,
        hid,
        identity,
    })
}

fn run_worker_with_backend(slot: u8, mut backend: Backend, shared: Arc<Shared>) {
    let (initial_transport, identity) = match &backend {
        Backend::Usb { identity, .. } => (Transport::UsbHidraw, *identity),
        Backend::Bluetooth {
            service: Some(_),
            identity,
            ..
        } => (Transport::BluetoothService, *identity),
        Backend::Bluetooth {
            service: None,
            hid: Some(_),
            identity,
            ..
        } => (Transport::BluetoothHidraw, *identity),
        Backend::Bluetooth { identity, .. } => {
            shared.set_route(Transport::StandardSdl, Some(*identity));
            shared.alive.store(false, Ordering::Release);
            return;
        }
    };
    shared.set_route(initial_transport, Some(identity));

    let mut bt_seq: u8 = 1;
    let mut consecutive_errors: u32 = 0;
    let mut write_fail_logged = false;

    loop {
        let (state, stopping) = {
            let mut m = shared.mailbox.lock().unwrap_or_else(|p| p.into_inner());
            while m.pending.is_none() && !m.stop {
                let (guard, _) = shared
                    .wake
                    .wait_timeout(m, Duration::from_millis(250))
                    .unwrap_or_else(|p| p.into_inner());
                m = guard;
            }
            let state = m.pending.take();
            let stopping = m.stop;
            (state, stopping)
        };

        let Some(state) = state else {
            if stopping {
                break;
            }
            continue;
        };

        let ok = match &mut backend {
            Backend::Usb { hid, .. } => {
                let report = state.usb_report();
                match hid.write_report(&report, 20) {
                    HidWriteOutcome::Written => {
                        consecutive_errors = 0;
                        write_fail_logged = false;
                        true
                    }
                    HidWriteOutcome::Busy => true,
                    HidWriteOutcome::Error(errno) => {
                        consecutive_errors += 1;
                        if !write_fail_logged {
                            write_fail_logged = true;
                            crate::logf!(
                                "dualsense pad {slot}: USB write to {} failed (errno {errno})",
                                hid.path()
                            );
                        }
                        false
                    }
                }
            }
            Backend::Bluetooth {
                address,
                service,
                hid,
                identity,
            } => {
                let report = state.bt_report(bt_seq);
                bt_seq = bt_seq.wrapping_add(1) & 0x0F;
                let mut sent = false;
                if let (Some(svc), Some(addr)) = (service.as_mut(), address.as_deref()) {
                    match svc.send(slot, addr, &report) {
                        SendOutcome::Sent | SendOutcome::Busy => {
                            consecutive_errors = 0;
                            sent = true;
                        }
                        SendOutcome::Failed => {
                            *service = None;
                            if let Some(h) = hid.as_ref() {
                                crate::logf!(
                                    "dualsense pad {slot}: Bluetooth service failed; falling back to {}",
                                    h.path()
                                );
                                shared.set_route(Transport::BluetoothHidraw, Some(*identity));
                            }
                        }
                    }
                }
                if !sent {
                    if let Some(h) = hid.as_mut() {
                        match h.write_report(&report, 20) {
                            HidWriteOutcome::Written => {
                                consecutive_errors = 0;
                                write_fail_logged = false;
                                sent = true;
                            }
                            HidWriteOutcome::Busy => {
                                sent = true;
                            }
                            HidWriteOutcome::Error(errno) => {
                                consecutive_errors += 1;
                                if !write_fail_logged {
                                    write_fail_logged = true;
                                    crate::logf!(
                                        "dualsense pad {slot}: Bluetooth hidraw write to {} failed (errno {errno})",
                                        h.path()
                                    );
                                }
                            }
                        }
                    } else {
                        consecutive_errors = MAX_CONSECUTIVE_ERRORS;
                    }
                }
                sent
            }
        };

        if stopping {
            break;
        }
        if !ok && consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
            crate::logf!(
                "dualsense pad {slot}: direct path stopped after write errors; falling back to standard controller path"
            );
            shared.set_route(Transport::StandardSdl, Some(identity));
            break;
        }
        // Brief pause on transient error so a disconnecting pad never busy-spins.
        if !ok {
            let _ = Instant::now();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    shared.alive.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_desktop_config::dualsense_reports::{
        BT_REPORT_BYTES, DUALSENSE_PRODUCT_ID, USB_REPORT_BYTES, crc32,
    };

    struct FakeHid {
        path: String,
        written: Arc<Mutex<Vec<Vec<u8>>>>,
        fail_after: Option<usize>,
        delay_first: Option<Duration>,
    }

    impl HidWrite for FakeHid {
        fn write_report(&mut self, report: &[u8], _wait_ms: i32) -> HidWriteOutcome {
            if let Some(delay) = self.delay_first.take() {
                std::thread::sleep(delay);
            }
            let mut log = self.written.lock().unwrap();
            if self.fail_after.is_some_and(|limit| log.len() >= limit) {
                return HidWriteOutcome::Error(libc::ENODEV);
            }
            log.push(report.to_vec());
            HidWriteOutcome::Written
        }

        fn path(&self) -> &str {
            &self.path
        }
    }

    struct FakeBtService {
        written: Arc<Mutex<Vec<Vec<u8>>>>,
        fail: bool,
    }

    impl BtServiceSend for FakeBtService {
        fn send(&mut self, _slot: u8, _address: &str, report: &[u8]) -> SendOutcome {
            if self.fail {
                return SendOutcome::Failed;
            }
            self.written.lock().unwrap().push(report.to_vec());
            SendOutcome::Sent
        }
    }

    fn wait_for(predicate: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if predicate() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("condition did not become true within 2s");
    }

    #[test]
    fn usb_worker_sends_triggers_lightbar_pause_and_release_reports() {
        let written = Arc::new(Mutex::new(Vec::new()));
        let mut pad = DualSensePad::spawn_with_backend(
            0,
            Backend::Usb {
                hid: Box::new(FakeHid {
                    path: "/dev/hidraw0".into(),
                    written: Arc::clone(&written),
                    fail_after: None,
                    delay_first: None,
                }),
                identity: (SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID),
            },
        );
        wait_for(|| pad.route().transport == Transport::UsbHidraw);
        assert!(pad.has_direct_hid());
        assert_eq!(
            pad.route().controller_test_label().as_deref(),
            Some("DualSense over USB: triggers and light")
        );

        pad.set_adaptive_triggers(0x0C, 0x02, 0x06, &[3; 10], &[4; 10]);
        wait_for(|| written.lock().unwrap().len() >= 1);
        pad.set_lightbar([0xAA, 0xBB, 0xCC]);
        wait_for(|| written.lock().unwrap().len() >= 2);
        // Opening Control Center or entering background relaxes triggers without losing memory.
        pad.set_paused(true);
        wait_for(|| written.lock().unwrap().len() >= 3);
        pad.set_paused(false);
        wait_for(|| written.lock().unwrap().len() >= 4);
        pad.close_and_join(true);

        let reports = written.lock().unwrap();
        assert!(reports.len() >= 5);
        assert_eq!(reports[0].len(), USB_REPORT_BYTES);
        assert_eq!(reports[0][0], 0x02);
        assert_eq!(reports[0][1], 0x0C);
        assert_eq!(reports[0][11], 0x06);
        assert_eq!(reports[0][22], 0x02);
        // Lightbar report preserves trigger state and sets RGB.
        assert_eq!(&reports[1][45..48], &[0xAA, 0xBB, 0xCC]);
        // Pause sends mode 0x00 on both triggers.
        assert_eq!(reports[2][11], 0x00);
        assert_eq!(reports[2][22], 0x00);
        // Resume replays remembered trigger effects.
        assert_eq!(reports[3][11], 0x06);
        assert_eq!(reports[3][22], 0x02);
        // Close with release relaxes triggers.
        let last = reports.last().unwrap();
        assert_eq!(last[11], 0x00);
        assert_eq!(last[22], 0x00);
    }

    #[test]
    fn bluetooth_service_failure_falls_back_to_hidraw_then_standard_sdl() {
        let svc_log = Arc::new(Mutex::new(Vec::new()));
        let hid_log = Arc::new(Mutex::new(Vec::new()));
        let mut pad = DualSensePad::spawn_with_backend(
            1,
            Backend::Bluetooth {
                address: Some("11:22:33:44:55:66".into()),
                service: Some(Box::new(FakeBtService {
                    written: Arc::clone(&svc_log),
                    fail: true,
                })),
                hid: Some(Box::new(FakeHid {
                    path: "/dev/hidraw2".into(),
                    written: Arc::clone(&hid_log),
                    fail_after: Some(1),
                    delay_first: None,
                })),
                identity: (SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID),
            },
        );
        wait_for(|| pad.route().transport == Transport::BluetoothService);

        // First write fails on service -> falls back to BT hidraw and delivers report 0x31 with valid CRC.
        pad.set_lightbar([1, 2, 3]);
        wait_for(|| pad.route().transport == Transport::BluetoothHidraw);
        {
            let reports = hid_log.lock().unwrap();
            assert_eq!(reports.len(), 1);
            assert_eq!(reports[0].len(), BT_REPORT_BYTES);
            assert_eq!(reports[0][0], 0x31);
            assert_eq!(reports[0][2], 0x10);
            let crc = crc32(crc32(0, &[0xA2]), &reports[0][..74]);
            assert_eq!(
                u32::from_le_bytes(reports[0][74..78].try_into().unwrap()),
                crc
            );
        }

        // Subsequent ENODEV errors on hidraw degrade cleanly to StandardSdl.
        for rgb in [[4, 5, 6], [7, 8, 9], [10, 11, 12]] {
            pad.set_lightbar(rgb);
            std::thread::sleep(Duration::from_millis(25));
        }
        wait_for(|| pad.route().transport == Transport::StandardSdl);
        assert!(!pad.has_direct_hid());
        assert_eq!(
            pad.route().controller_test_label().as_deref(),
            Some("Standard controller path: ordinary vibration and light")
        );
        pad.close_and_join(false);
    }

    #[test]
    fn newest_wins_coalesces_burst_without_blocking_caller() {
        let written = Arc::new(Mutex::new(Vec::new()));
        let mut pad = DualSensePad::spawn_with_backend(
            0,
            Backend::Usb {
                hid: Box::new(FakeHid {
                    path: "/dev/hidraw0".into(),
                    written: Arc::clone(&written),
                    fail_after: None,
                    delay_first: Some(Duration::from_millis(80)),
                }),
                identity: (SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID),
            },
        );
        wait_for(|| pad.route().transport == Transport::UsbHidraw);

        let start = Instant::now();
        for step in 0..50u8 {
            pad.set_lightbar([step, step, step]);
        }
        assert!(
            start.elapsed() < Duration::from_millis(20),
            "caller must never block on slow HID writes"
        );
        wait_for(|| {
            written
                .lock()
                .unwrap()
                .last()
                .is_some_and(|r| r[45..48] == [49, 49, 49])
        });
        assert!(
            written.lock().unwrap().len() < 10,
            "intermediate burst states must coalesce to newest"
        );
        pad.close_and_join(false);
    }
}
