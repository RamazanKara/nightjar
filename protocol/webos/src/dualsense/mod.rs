//! DualSense direct feedback on LG webOS TVs: USB `/dev/hidraw*` + ALSA `hw:N,0`, Bluetooth
//! webOS service (`com.webos.service.bluetooth2/hid/internal/sendData`), and Bluetooth
//! `/dev/hidraw*`, with automatic per-feature fallback to SDL's ordinary controller path.
//!
//! All device discovery, HID/Luna writes, and USB ALSA playback run on dedicated background worker
//! threads so the UI, render and input threads never block.
//!
//! Ported in part from Aurora TV (`dualsense_hid.c`, `dualsense_audio.c`, GuiDev1994/aurora-tv,
//! GPL-3.0) and Punktfunk `client-webos` (`src/platform/webos/dualsense.rs`, Copyright (c) 2026
//! unom - Enrico Bühler, MIT OR Apache-2.0), changed by Rubylight, 2027-01-02: reuses Nightjar's
//! shared DualSense report builders in `nightjar_desktop_config::dualsense_reports`, runs
//! Bluetooth `0x31` triggers/lightbar and `0x32` waveform haptics on one unified worker thread
//! per pad, never blocks the main loop, and reports live routes to both logs and Controller test.

pub mod audio;
pub mod hidraw;
pub mod ls2;
pub mod usb_audio;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_desktop_config::dualsense_reports::{
    HAPTICS_FRAMES, OutputState, PERIOD, SONY_VENDOR_ID, is_dualsense_pid,
};
use nightjar_desktop_config::strings::tr;

use crate::sdl::pad;

use self::audio::{
    AudioLane, BT_HAP_PRIME_FRAMES, HAP_ACTIVE_HOLD, HAP_MAX_FRAMES, HAP_TARGET_FRAMES,
    bt_haptic_report_0x32, pull_bt_haptics, spawn_usb_worker,
};
use self::hidraw::{BusKind, DiscoveredPad, HidWrite, HidWriteOutcome};
use self::ls2::{LunaBus, SendOutcome};
use self::usb_audio::{AlsaSink, PcmSink};

/// Persistent write failures in a row before declaring a hidraw transport gone and falling back.
const MAX_CONSECUTIVE_ERRORS: u32 = 3;
/// Periodic Bluetooth haptics diagnostic counter interval while a long effect plays.
const BT_LOG_INTERVAL: Duration = Duration::from_secs(10);

/// Active transport path for one DualSense controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transport {
    /// Background probe still running; falls back to SDL until ready.
    #[default]
    Probing,
    /// Wired USB `/dev/hidraw*` (`0x02` output reports, optional ALSA `hw:N,0` audio).
    UsbHidraw,
    /// Bluetooth via `com.webos.service.bluetooth2/hid/internal/sendData` (`0x31` / `0x32`).
    BluetoothService,
    /// Bluetooth via `/dev/hidraw*` (`0x31` / `0x32`).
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
    /// Whether fine vibration (waveform haptics `0x5601`) is active on this controller.
    pub haptics: bool,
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
        let text = match (self.transport, self.haptics) {
            (Transport::Probing, _) => return None,
            (Transport::UsbHidraw, true) => {
                tr("DualSense over USB: triggers, light, and fine vibration")
            }
            (Transport::UsbHidraw, false) => {
                tr("DualSense over USB: triggers and light (ordinary vibration)")
            }
            (Transport::BluetoothService, true) => {
                tr("DualSense over Bluetooth (TV service): triggers, light, and fine vibration")
            }
            (Transport::BluetoothService, false) => {
                tr("DualSense over Bluetooth (TV service): triggers and light (ordinary vibration)")
            }
            (Transport::BluetoothHidraw, true) => {
                tr("DualSense over Bluetooth: triggers, light, and fine vibration")
            }
            (Transport::BluetoothHidraw, false) => {
                tr("DualSense over Bluetooth: triggers and light (ordinary vibration)")
            }
            (Transport::StandardSdl, _) => {
                tr("Standard controller path: ordinary vibration and light")
            }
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
    wake: Arc<Condvar>,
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
            wake: Arc::new(Condvar::new()),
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

    fn set_route(&self, transport: Transport, identity: Option<(u16, u16)>, haptics: bool) {
        let mut route = self.route.lock().unwrap_or_else(|p| p.into_inner());
        let next_identity = identity.or(route.identity);
        let changed = route.transport != transport
            || route.identity != next_identity
            || route.haptics != haptics;
        route.transport = transport;
        route.identity = next_identity;
        route.haptics = haptics;
        if changed {
            route.revision = route.revision.wrapping_add(1);
            drop(route);
            crate::sdl::wake();
        }
    }

    fn set_haptics(&self, haptics: bool) {
        let mut route = self.route.lock().unwrap_or_else(|p| p.into_inner());
        if route.haptics != haptics {
            route.haptics = haptics;
            route.revision = route.revision.wrapping_add(1);
            drop(route);
            crate::sdl::wake();
        }
    }
}

/// Non-blocking handle to one DualSense controller's background HID/Luna/audio worker.
pub struct DualSensePad {
    shared: Arc<Shared>,
    audio: Arc<AudioLane>,
    state: OutputState,
    paused: bool,
    last_revision: u64,
    worker: Option<JoinHandle<()>>,
}

impl DualSensePad {
    /// Spawns a background discovery and output worker for `spec`. Returns immediately without
    /// touching `/dev/hidraw*`, ALSA, or Luna on the caller's thread.
    pub fn spawn(spec: PadSpec) -> Option<Self> {
        if !spec.is_dualsense() {
            return None;
        }
        let shared = Arc::new(Shared::new());
        let audio = Arc::new(AudioLane::new(Some(Arc::clone(&shared.wake))));
        let worker_shared = Arc::clone(&shared);
        let worker_audio = Arc::clone(&audio);
        let worker = std::thread::Builder::new()
            .name(format!("ds5-hid-{}", spec.slot))
            .spawn(move || run_live_worker(spec, worker_shared, worker_audio))
            .ok()?;
        Some(Self {
            shared,
            audio,
            state: OutputState::default(),
            paused: false,
            last_revision: 0,
            worker: Some(worker),
        })
    }

    /// Spawns a worker driven by a caller-supplied backend (for fake-hidraw / fake-Luna tests).
    #[cfg(test)]
    pub(crate) fn spawn_with_backend(slot: u8, backend: Backend) -> Self {
        let shared = Arc::new(Shared::new());
        let audio = Arc::new(AudioLane::new(Some(Arc::clone(&shared.wake))));
        let worker_shared = Arc::clone(&shared);
        let worker_audio = Arc::clone(&audio);
        let worker = std::thread::Builder::new()
            .name(format!("ds5-test-{slot}"))
            .spawn(move || run_worker_with_backend(slot, backend, worker_shared, worker_audio))
            .expect("spawn test worker");
        Self {
            shared,
            audio,
            state: OutputState::default(),
            paused: false,
            last_revision: 0,
            worker: Some(worker),
        }
    }

    /// Returns the shared audio lane handle for registration in `DualSenseHub`.
    pub fn audio_lane(&self) -> Arc<AudioLane> {
        Arc::clone(&self.audio)
    }

    /// Returns a snapshot of the live route status.
    pub fn route(&self) -> RouteStatus {
        self.shared
            .route
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Returns `true` once whenever the worker updated its transport or capabilities since the
    /// last check.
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

    /// Whether fine waveform haptics (`0x5601`) are available on this controller.
    pub fn has_haptics(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
            && self.audio.haptics_ready()
            && self.route().haptics
    }

    /// Whether live waveform haptics currently own this pad's actuators (suppressing SDL rumble).
    pub fn haptics_active(&self) -> bool {
        self.has_haptics() && self.audio.haptics_active(Instant::now())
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

    /// Pauses adaptive triggers and waveform haptics while the Control Center is open or the app
    /// is in the background, and replays remembered triggers on resume.
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if paused {
            self.audio.clear_haptics();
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
        self.audio.stop();
        self.shared.stop(release);
        // Intentionally detach on live disconnect so a sleeping Bluetooth link never stalls the
        // UI/render thread.
        self.worker = None;
    }

    /// Stops the worker and joins it (used in unit tests for deterministic assertions).
    #[cfg(test)]
    pub(crate) fn close_and_join(mut self, release: bool) {
        self.audio.stop();
        self.shared.stop(release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for DualSensePad {
    fn drop(&mut self) {
        self.audio.stop();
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
        usb_audio: Option<(
            String,
            Box<dyn FnMut() -> Result<Box<dyn PcmSink>, String> + Send>,
        )>,
    },
    Bluetooth {
        address: Option<String>,
        service: Option<Box<dyn BtServiceSend>>,
        hid: Option<Box<dyn HidWrite>>,
        identity: (u16, u16),
        haptics: bool,
    },
}

fn probe_hidraw_report(hid: &mut dyn HidWrite, report: &[u8]) -> bool {
    for _ in 0..5 {
        match hid.write_report(report, 40) {
            HidWriteOutcome::Written => return true,
            HidWriteOutcome::Busy => continue,
            HidWriteOutcome::Error(_) => return false,
        }
    }
    false
}

fn run_live_worker(spec: PadSpec, shared: Arc<Shared>, audio: Arc<AudioLane>) {
    let serial_opt = (!spec.serial.is_empty()).then_some(spec.serial.as_str());
    let Some((discovered, hid_opt)) =
        hidraw::discover_live(spec.path.as_deref(), serial_opt, spec.vendor, spec.product)
    else {
        crate::logf!(
            "dualsense pad {}: direct path unavailable (no hidraw or Bluetooth match); using standard controller path",
            spec.slot
        );
        shared.set_route(Transport::StandardSdl, None, false);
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
                shared.set_route(Transport::StandardSdl, Some(identity), false);
                shared.alive.store(false, Ordering::Release);
                return;
            };
            let usb_audio = match usb_audio::find_card(
                discovered.usb_path.as_deref(),
                discovered.hidraw_path.as_deref(),
            ) {
                Some(card) => match AlsaSink::probe(card) {
                    Ok(()) => {
                        let label = format!("hw:{card},0");
                        crate::logf!(
                            "dualsense pad {}: USB via {} and {} (triggers, light, fine vibration)",
                            spec.slot,
                            hid.path(),
                            label
                        );
                        Some((
                            label,
                            Box::new(move || {
                                AlsaSink::open(card).map(|s| Box::new(s) as Box<dyn PcmSink>)
                            })
                                as Box<dyn FnMut() -> Result<Box<dyn PcmSink>, String> + Send>,
                        ))
                    }
                    Err(e) => {
                        crate::logf!(
                            "dualsense pad {}: USB via {} (triggers, light); fine vibration unavailable on hw:{card},0 ({e}); ordinary vibration stays on",
                            spec.slot,
                            hid.path()
                        );
                        None
                    }
                },
                None => {
                    crate::logf!(
                        "dualsense pad {}: USB via {} (triggers, light); no matching DualSense ALSA card; ordinary vibration stays on",
                        spec.slot,
                        hid.path()
                    );
                    None
                }
            };
            Some(Backend::Usb {
                hid: Box::new(hid),
                identity,
                usb_audio,
            })
        }
        BusKind::Bluetooth => open_bluetooth_backend(spec.slot, discovered, hid_opt, identity),
    };

    match backend {
        Some(backend) => run_worker_with_backend(spec.slot, backend, shared, audio),
        None => {
            crate::logf!(
                "dualsense pad {}: Bluetooth direct path unavailable; using standard controller path",
                spec.slot
            );
            shared.set_route(Transport::StandardSdl, Some(identity), false);
            shared.alive.store(false, Ordering::Release);
        }
    }
}

fn open_bluetooth_backend(
    slot: u8,
    discovered: DiscoveredPad,
    mut hid_opt: Option<hidraw::RealHidraw>,
    identity: (u16, u16),
) -> Option<Backend> {
    let mut service: Option<Box<dyn BtServiceSend>> = None;
    let mut haptics = false;
    let silent_haptics = bt_haptic_report_0x32(0, false, &[0u8; HAPTICS_FRAMES * 2]);

    if let Some(addr) = discovered.bt_address.as_deref() {
        match LunaBus::open() {
            Ok(mut bus) => {
                // Probe with a no-op 0x31 report (zero valid flags) first.
                let probe_31 = OutputState::default().bt_report(0);
                match bus.probe(addr, &probe_31) {
                    Ok(()) => {
                        match bus.probe(addr, &silent_haptics) {
                            Ok(()) => {
                                haptics = true;
                                crate::logf!(
                                    "dualsense pad {slot}: Bluetooth via webOS service (triggers, light, fine vibration)"
                                );
                            }
                            Err(e) => {
                                crate::logf!(
                                    "dualsense pad {slot}: Bluetooth service accepted triggers/light but declined fine vibration ({e}); ordinary vibration stays on"
                                );
                            }
                        }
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

    if service.is_none()
        && let Some(hid) = hid_opt.as_mut()
    {
        if probe_hidraw_report(hid, &silent_haptics) {
            haptics = true;
            crate::logf!(
                "dualsense pad {slot}: Bluetooth via {} (triggers, light, fine vibration)",
                hid.path()
            );
        } else {
            crate::logf!(
                "dualsense pad {slot}: Bluetooth via {} (triggers, light); fine vibration refused by hidraw; ordinary vibration stays on",
                hid.path()
            );
        }
    }

    let hid: Option<Box<dyn HidWrite>> = hid_opt.map(|h| Box::new(h) as Box<dyn HidWrite>);
    if service.is_none() && hid.is_none() {
        return None;
    }

    Some(Backend::Bluetooth {
        address: discovered.bt_address,
        service,
        hid,
        identity,
        haptics,
    })
}

fn run_worker_with_backend(slot: u8, backend: Backend, shared: Arc<Shared>, audio: Arc<AudioLane>) {
    match backend {
        Backend::Usb {
            hid,
            identity,
            usb_audio,
        } => run_usb_worker(slot, hid, identity, usb_audio, shared, audio),
        Backend::Bluetooth {
            address,
            service,
            hid,
            identity,
            haptics,
        } => run_bt_worker(
            slot, address, service, hid, identity, haptics, shared, audio,
        ),
    }
}

fn run_usb_worker(
    slot: u8,
    mut hid: Box<dyn HidWrite>,
    identity: (u16, u16),
    usb_audio: Option<(
        String,
        Box<dyn FnMut() -> Result<Box<dyn PcmSink>, String> + Send>,
    )>,
    shared: Arc<Shared>,
    audio: Arc<AudioLane>,
) {
    let mut audio_worker = None;
    let mut has_haptics = false;
    if let Some((card_label, open_sink)) = usb_audio {
        let on_lost_shared = Arc::clone(&shared);
        if let Some(handle) = spawn_usb_worker(
            slot,
            card_label,
            Arc::clone(&audio),
            open_sink,
            Box::new(move || on_lost_shared.set_haptics(false)),
        ) {
            audio_worker = Some(handle);
            has_haptics = true;
        }
    }
    shared.set_route(Transport::UsbHidraw, Some(identity), has_haptics);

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
            (m.pending.take(), m.stop)
        };

        let Some(state) = state else {
            if stopping {
                break;
            }
            continue;
        };

        let report = state.usb_report();
        let ok = match hid.write_report(&report, 20) {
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
        };

        if stopping {
            break;
        }
        if !ok && consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
            crate::logf!(
                "dualsense pad {slot}: USB direct path stopped after write errors; falling back to standard controller path"
            );
            audio.stop();
            shared.set_route(Transport::StandardSdl, Some(identity), false);
            break;
        }
        if !ok {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    audio.stop();
    if let Some(handle) = audio_worker {
        let _ = handle.join();
    }
    shared.alive.store(false, Ordering::Release);
}

#[allow(clippy::too_many_arguments)]
fn run_bt_worker(
    slot: u8,
    address: Option<String>,
    mut service: Option<Box<dyn BtServiceSend>>,
    mut hid: Option<Box<dyn HidWrite>>,
    identity: (u16, u16),
    mut haptics_enabled: bool,
    shared: Arc<Shared>,
    audio: Arc<AudioLane>,
) {
    let initial_transport = if service.is_some() {
        Transport::BluetoothService
    } else if hid.is_some() {
        Transport::BluetoothHidraw
    } else {
        shared.set_route(Transport::StandardSdl, Some(identity), false);
        shared.alive.store(false, Ordering::Release);
        return;
    };
    audio.set_haptics_ready(haptics_enabled);
    shared.set_route(initial_transport, Some(identity), haptics_enabled);

    let mut bt_state_seq: u8 = 1;
    let mut bt_hap_seq: u8 = 1;
    let mut consecutive_errors: u32 = 0;
    let mut write_fail_logged = false;

    let mut audio_active = false;
    let mut was_haptics = false;
    let mut next_tick: Option<Instant> = None;
    let mut last_log = Instant::now();
    let mut sent_audio: u32 = 0;
    let mut busy_audio: u32 = 0;

    let send_bt = |report: &[u8],
                       wait_ms: i32,
                       service: &mut Option<Box<dyn BtServiceSend>>,
                       hid: &mut Option<Box<dyn HidWrite>>,
                       haptics_now: bool,
                       consecutive_errors: &mut u32,
                       write_fail_logged: &mut bool|
     -> SendOutcome {
        if let (Some(svc), Some(addr)) = (service.as_mut(), address.as_deref()) {
            match svc.send(slot, addr, report) {
                SendOutcome::Sent => {
                    *consecutive_errors = 0;
                    return SendOutcome::Sent;
                }
                SendOutcome::Busy => {
                    *consecutive_errors = 0;
                    return SendOutcome::Busy;
                }
                SendOutcome::Failed => {
                    *service = None;
                    if let Some(h) = hid.as_ref() {
                        crate::logf!(
                            "dualsense pad {slot}: Bluetooth service failed; falling back to {}",
                            h.path()
                        );
                        shared.set_route(Transport::BluetoothHidraw, Some(identity), haptics_now);
                    }
                }
            }
        }
        if let Some(h) = hid.as_mut() {
            match h.write_report(report, wait_ms) {
                HidWriteOutcome::Written => {
                    *consecutive_errors = 0;
                    *write_fail_logged = false;
                    SendOutcome::Sent
                }
                HidWriteOutcome::Busy => SendOutcome::Busy,
                HidWriteOutcome::Error(errno) => {
                    *consecutive_errors += 1;
                    if !*write_fail_logged {
                        *write_fail_logged = true;
                        crate::logf!(
                            "dualsense pad {slot}: Bluetooth hidraw write to {} failed (errno {errno})",
                            h.path()
                        );
                    }
                    SendOutcome::Failed
                }
            }
        } else {
            *consecutive_errors = MAX_CONSECUTIVE_ERRORS;
            SendOutcome::Failed
        }
    };

    let log_bt = |why: &str,
                  audio: &AudioLane,
                  sent: &mut u32,
                  busy: &mut u32,
                  via_service: bool| {
        let mut inner = audio.inner.lock().unwrap_or_else(|p| p.into_inner());
        let (rx, dropped, trimmed) = (
            inner.hap.rx_blocks,
            inner.hap.dropped_blocks,
            inner.hap.trimmed,
        );
        inner.hap.rx_blocks = 0;
        inner.hap.dropped_blocks = 0;
        inner.hap.trimmed = 0;
        drop(inner);
        if rx > 0 || *sent > 0 || *busy > 0 {
            let via = if via_service { "service" } else { "hidraw" };
            crate::logf!(
                "dualsense pad {slot}: BT {why}: hap rx {rx}, sent {}, busy {}, dropped {} ({via})",
                *sent,
                *busy,
                dropped + trimmed
            );
        }
        *sent = 0;
        *busy = 0;
    };

    loop {
        let has_audio_work = if haptics_enabled {
            let inner = audio.inner.lock().unwrap_or_else(|p| p.into_inner());
            audio_active || !inner.hap.is_empty()
        } else {
            false
        };

        let (state, stopping) = {
            let mut m = shared.mailbox.lock().unwrap_or_else(|p| p.into_inner());
            if m.pending.is_none() && !m.stop {
                if !has_audio_work {
                    let (guard, _) = shared
                        .wake
                        .wait_timeout(m, Duration::from_millis(250))
                        .unwrap_or_else(|p| p.into_inner());
                    m = guard;
                } else if let Some(deadline) = next_tick {
                    let wait = deadline.saturating_duration_since(Instant::now());
                    if !wait.is_zero() {
                        let (guard, _) = shared
                            .wake
                            .wait_timeout(m, wait)
                            .unwrap_or_else(|p| p.into_inner());
                        m = guard;
                    }
                }
            }
            (m.pending.take(), m.stop)
        };

        // Always deliver pending 0x31 trigger/lightbar state promptly.
        if let Some(state) = state {
            let report = state.bt_report(bt_state_seq);
            bt_state_seq = bt_state_seq.wrapping_add(1) & 0x0F;
            let outcome = send_bt(
                &report,
                20,
                &mut service,
                &mut hid,
                haptics_enabled,
                &mut consecutive_errors,
                &mut write_fail_logged,
            );
            if stopping {
                break;
            }
            if outcome == SendOutcome::Failed && consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                crate::logf!(
                    "dualsense pad {slot}: Bluetooth direct path stopped after write errors; falling back to standard controller path"
                );
                audio.set_haptics_ready(false);
                shared.set_route(Transport::StandardSdl, Some(identity), false);
                break;
            }
        } else if stopping {
            break;
        }

        if !haptics_enabled {
            continue;
        }

        let now = Instant::now();
        if !audio_active {
            let has_queued = !audio
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .hap
                .is_empty();
            if !has_queued {
                continue;
            }
            audio_active = true;
            last_log = now;
            next_tick = Some(now);
            crate::logf!("dualsense pad {slot}: Bluetooth fine vibration started");
        }

        if next_tick.is_some_and(|t| now < t) {
            continue;
        }
        // Keep exact phase relative to the pad's 93.75 Hz (10.667 ms) report clock.
        if let Some(tick) = next_tick.as_mut() {
            while *tick <= now {
                *tick += PERIOD;
            }
        }

        let (hap_live, samples) = {
            let mut inner = audio.inner.lock().unwrap_or_else(|p| p.into_inner());
            let hap_live = inner.hap.is_active(now, HAP_ACTIVE_HOLD);
            if hap_live {
                inner.hap.trim_if_over(HAP_MAX_FRAMES, HAP_TARGET_FRAMES);
                let flush_short = !inner.hap.is_empty()
                    && inner.last_push.is_some_and(|at| {
                        now.saturating_duration_since(at) >= Duration::from_millis(10)
                    });
                if !inner.hap.primed && (inner.hap.len() >= BT_HAP_PRIME_FRAMES || flush_short) {
                    inner.hap.primed = true;
                }
            } else {
                inner.hap.clear();
            }
            let samples = if hap_live || was_haptics {
                Some(pull_bt_haptics(&mut inner.hap, hap_live))
            } else {
                None
            };
            (hap_live, samples)
        };

        let send_haptics = hap_live || was_haptics;
        was_haptics = hap_live;
        audio_active = hap_live;

        if send_haptics && let Some(samples) = samples {
            let report = bt_haptic_report_0x32(bt_hap_seq, false, &samples);
            bt_hap_seq = bt_hap_seq.wrapping_add(1);
            match send_bt(
                &report,
                3,
                &mut service,
                &mut hid,
                haptics_enabled,
                &mut consecutive_errors,
                &mut write_fail_logged,
            ) {
                SendOutcome::Sent => {
                    sent_audio = sent_audio.saturating_add(1);
                }
                SendOutcome::Busy => {
                    busy_audio = busy_audio.saturating_add(1);
                }
                SendOutcome::Failed if consecutive_errors >= MAX_CONSECUTIVE_ERRORS => {
                    haptics_enabled = false;
                    audio.set_haptics_ready(false);
                    audio.clear_haptics();
                    audio_active = false;
                    was_haptics = false;
                    next_tick = None;
                    if service.is_none() && hid.is_none() {
                        crate::logf!(
                            "dualsense pad {slot}: Bluetooth direct path stopped after write errors; falling back to standard controller path"
                        );
                        shared.set_route(Transport::StandardSdl, Some(identity), false);
                        break;
                    }
                    crate::logf!(
                        "dualsense pad {slot}: Bluetooth fine vibration stopped after write errors; ordinary vibration stays on"
                    );
                    shared.set_haptics(false);
                    continue;
                }
                SendOutcome::Failed => {}
            }
        }

        if !audio_active {
            next_tick = None;
            log_bt(
                "idle",
                &audio,
                &mut sent_audio,
                &mut busy_audio,
                service.is_some(),
            );
        } else if now.saturating_duration_since(last_log) >= BT_LOG_INTERVAL {
            log_bt(
                "running",
                &audio,
                &mut sent_audio,
                &mut busy_audio,
                service.is_some(),
            );
            last_log = now;
        }
    }

    log_bt(
        "closed",
        &audio,
        &mut sent_audio,
        &mut busy_audio,
        service.is_some(),
    );
    audio.set_haptics_ready(false);
    shared.alive.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::control::haptics::Pcm;
    use nightjar_desktop_config::dualsense_reports::{
        BT_REPORT_BYTES, DUALSENSE_PRODUCT_ID, PAIR_BYTES, USB_REPORT_BYTES, crc32,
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

    fn make_haptics_pcm(seq: u32, frames: usize, sample: [i16; 2]) -> Pcm {
        let mut samples = Vec::with_capacity(frames * 4);
        for _ in 0..frames {
            samples.extend_from_slice(&sample[0].to_le_bytes());
            samples.extend_from_slice(&sample[1].to_le_bytes());
        }
        Pcm {
            controller: 0,
            sequence: seq,
            samples,
        }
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
                usb_audio: None,
            },
        );
        wait_for(|| pad.route().transport == Transport::UsbHidraw);
        assert!(pad.has_direct_hid());
        assert!(!pad.has_haptics());
        assert_eq!(
            pad.route().controller_test_label().as_deref(),
            Some("DualSense over USB: triggers and light (ordinary vibration)")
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
        assert_eq!(&reports[1][45..48], &[0xAA, 0xBB, 0xCC]);
        assert_eq!(reports[2][11], 0x00);
        assert_eq!(reports[2][22], 0x00);
        assert_eq!(reports[3][11], 0x06);
        assert_eq!(reports[3][22], 0x02);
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
                haptics: false,
            },
        );
        wait_for(|| pad.route().transport == Transport::BluetoothService);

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

        // Subsequent hidraw failures hit MAX_CONSECUTIVE_ERRORS and fall back cleanly to SDL.
        for i in 0..MAX_CONSECUTIVE_ERRORS + 2 {
            pad.set_lightbar([i as u8, 2, 3]);
            std::thread::sleep(Duration::from_millis(15));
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
    fn bluetooth_worker_sends_0x32_haptics_alongside_0x31_triggers() {
        let svc_log = Arc::new(Mutex::new(Vec::new()));
        let mut pad = DualSensePad::spawn_with_backend(
            0,
            Backend::Bluetooth {
                address: Some("aa:bb:cc:dd:ee:ff".into()),
                service: Some(Box::new(FakeBtService {
                    written: Arc::clone(&svc_log),
                    fail: false,
                })),
                hid: None,
                identity: (SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID),
                haptics: true,
            },
        );
        wait_for(|| pad.route().transport == Transport::BluetoothService && pad.has_haptics());
        assert_eq!(
            pad.route().controller_test_label().as_deref(),
            Some("DualSense over Bluetooth (TV service): triggers, light, and fine vibration")
        );

        let lane = pad.audio_lane();
        // Queue 1024 frames (two 512-frame reports) of non-zero actuator PCM + a trigger update.
        pad.set_adaptive_triggers(0x04, 0x00, 0x02, &[0; 10], &[7; 10]);
        for seq in 1..=5u32 {
            lane.push_haptics(&make_haptics_pcm(seq, 240, [16_384, -16_384]));
        }
        assert!(pad.haptics_active());

        wait_for(|| {
            let log = svc_log.lock().unwrap();
            log.iter()
                .any(|r| r.len() == BT_REPORT_BYTES && r[0] == 0x31)
                && log
                    .iter()
                    .any(|r| r.len() == PAIR_BYTES && r[0] == 0x32 && r[13] == 64)
        });
        pad.close_and_join(false);

        let log = svc_log.lock().unwrap();
        let hap = log
            .iter()
            .find(|r| r.len() == PAIR_BYTES && r[0] == 0x32 && r[13] == 64)
            .expect("expected 0x32 haptics report");
        assert_eq!(hap[13] as i8, 64);
        assert_eq!(hap[14] as i8, -64);
        let crc = crc32(crc32(0, &[0xA2]), &hap[..138]);
        assert_eq!(u32::from_le_bytes(hap[138..142].try_into().unwrap()), crc);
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
                usb_audio: None,
            },
        );
        wait_for(|| pad.route().transport == Transport::UsbHidraw);

        let started = Instant::now();
        for b in 0u8..50 {
            pad.set_lightbar([b, b, b]);
        }
        assert!(
            started.elapsed() < Duration::from_millis(30),
            "posting 50 updates must never block the UI/input thread"
        );
        wait_for(|| {
            written
                .lock()
                .unwrap()
                .last()
                .is_some_and(|r| r[45..48] == [49, 49, 49])
        });
        let count = written.lock().unwrap().len();
        assert!(
            count < 10,
            "newest-wins mailbox should coalesce burst (wrote {count})"
        );
        pad.close_and_join(false);
    }
}
