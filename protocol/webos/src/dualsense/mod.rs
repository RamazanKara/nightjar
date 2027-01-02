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
//! Bluetooth `0x31` triggers/lightbar and `0x32`/`0x36` haptics/speaker on one unified worker
//! thread per pad, honors host/player speaker volume without touching TV sound, never blocks the
//! main loop, and reports live routes to both logs and Controller test.

pub mod audio;
pub mod hidraw;
pub mod ls2;
pub mod usb_audio;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_desktop_config::dualsense_reports::{
    HAPTICS_FRAMES, OutputState, PERIOD, REPORT_BYTES, REPORT_FRAMES, SONY_VENDOR_ID,
    SPEAKER_VOLUME_MAX, bt_speaker_volume_and_gain, is_dualsense_pid, report_with_config,
};
use nightjar_desktop_config::strings::tr;

use self::audio::{
    AudioLane, BT_AUDIO_CONFIG_WEBOS, BT_HAP_PRIME_FRAMES, BT_SPEAKER_HOLD, BT_SPEAKER_PREFILL,
    BT_SPEAKER_QUIET, HAP_ACTIVE_HOLD, HAP_MAX_FRAMES, HAP_TARGET_FRAMES, SpeakerEncoder,
    bt_haptic_report_0x32, bt_reports_for_tick, prepare_bt_speaker_mono, pull_bt_haptics,
    spawn_usb_worker,
};
use self::hidraw::{BusKind, DeviceClaim, DiscoveredPad, HidWrite, HidWriteOutcome};
use self::ls2::{LunaBus, SendOutcome};
use self::usb_audio::{AlsaSink, PcmSink};

/// Persistent write failures in a row before turning a transport path off until reconnect.
const MAX_CONSECUTIVE_ERRORS: u32 = 3;
/// Periodic Bluetooth diagnostic counter interval while long audio or haptics play.
const BT_LOG_INTERVAL: Duration = Duration::from_secs(10);

fn worker_counter() -> &'static (Mutex<usize>, Condvar) {
    static WORKERS: OnceLock<(Mutex<usize>, Condvar)> = OnceLock::new();
    WORKERS.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

struct WorkerGuard;

impl WorkerGuard {
    fn acquire() -> Self {
        let (lock, _) = worker_counter();
        let mut n = lock.lock().unwrap_or_else(|p| p.into_inner());
        *n += 1;
        Self
    }
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        let (lock, cv) = worker_counter();
        let mut n = lock.lock().unwrap_or_else(|p| p.into_inner());
        *n = n.saturating_sub(1);
        if *n == 0 {
            cv.notify_all();
        }
    }
}

/// Waits up to `limit` for active DualSense workers to finish releasing triggers and calling
/// `LSUnregister` during app shutdown, without ever blocking indefinitely.
pub fn settle(limit: Duration) {
    let (lock, cv) = worker_counter();
    let deadline = Instant::now() + limit;
    let mut n = lock.lock().unwrap_or_else(|p| p.into_inner());
    while *n > 0 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let (guard, _) = cv.wait_timeout(n, left).unwrap_or_else(|p| p.into_inner());
        n = guard;
    }
}

/// Active transport path for one DualSense controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transport {
    /// Background probe still running; falls back to SDL until ready.
    #[default]
    Probing,
    /// Wired USB `/dev/hidraw*` (`0x02` output reports, optional ALSA `hw:N,0` audio).
    UsbHidraw,
    /// Bluetooth via `com.webos.service.bluetooth2/hid/internal/sendData` (`0x31`/`0x32`/`0x36`).
    BluetoothService,
    /// Bluetooth via `/dev/hidraw*` (`0x31`/`0x32`/`0x36`).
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
    /// Whether the controller speaker (`0x5533` / `0x5602`) is active on this controller.
    pub speaker: bool,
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
        let text = match (self.transport, self.haptics, self.speaker) {
            (Transport::Probing, ..) => return None,
            (Transport::UsbHidraw, true, true) => {
                tr("DualSense over USB: triggers, light, fine vibration, and speaker")
            }
            (Transport::UsbHidraw, true, false) => {
                tr("DualSense over USB: triggers, light, and fine vibration")
            }
            (Transport::UsbHidraw, false, _) => {
                tr("DualSense over USB: triggers and light (ordinary vibration)")
            }
            (Transport::BluetoothService, true, true) => tr(
                "DualSense over Bluetooth (TV service): triggers, light, fine vibration, and speaker",
            ),
            (Transport::BluetoothService, true, false) => {
                tr("DualSense over Bluetooth (TV service): triggers, light, and fine vibration")
            }
            (Transport::BluetoothService, false, _) => {
                tr("DualSense over Bluetooth (TV service): triggers and light (ordinary vibration)")
            }
            (Transport::BluetoothHidraw, true, true) => {
                tr("DualSense over Bluetooth: triggers, light, fine vibration, and speaker")
            }
            (Transport::BluetoothHidraw, true, false) => {
                tr("DualSense over Bluetooth: triggers, light, and fine vibration")
            }
            (Transport::BluetoothHidraw, false, _) => {
                tr("DualSense over Bluetooth: triggers and light (ordinary vibration)")
            }
            (Transport::StandardSdl, ..) => {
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
    pub path: Option<String>,
    pub serial: String,
    /// Number of Sony DualSense controllers currently known to the app (including this one).
    pub known_dualsense_pads: usize,
}

impl PadSpec {
    /// Whether this SDL controller is genuine Sony DualSense or DualSense Edge hardware.
    /// Never matches by SDL's generic PS5 type alone so third-party controllers never receive
    /// Sony DualSense HID or Luna reports.
    pub fn is_dualsense(&self) -> bool {
        self.vendor == SONY_VENDOR_ID && is_dualsense_pid(self.product)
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
    audio_pending: bool,
    stop: bool,
    release_on_stop: bool,
}

struct Shared {
    mailbox: Mutex<MailboxInner>,
    wake: Condvar,
    route: Mutex<RouteStatus>,
    alive: AtomicBool,
    stop_flag: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Self {
            mailbox: Mutex::new(MailboxInner {
                pending: None,
                audio_pending: false,
                stop: false,
                release_on_stop: false,
            }),
            wake: Condvar::new(),
            route: Mutex::new(RouteStatus::default()),
            alive: AtomicBool::new(true),
            stop_flag: AtomicBool::new(false),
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

    /// Sets `audio_pending` under `self.mailbox` before waking the worker so an idle worker can
    /// never miss an audio/haptics/volume wakeup between checking `AudioLane` and waiting.
    fn notify_audio(&self) {
        let mut m = self.mailbox.lock().unwrap_or_else(|p| p.into_inner());
        if m.stop {
            return;
        }
        m.audio_pending = true;
        self.wake.notify_one();
    }

    fn stop(&self, release: bool) {
        self.stop_flag.store(true, Ordering::Release);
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

    fn is_stopping(&self) -> bool {
        self.stop_flag.load(Ordering::Acquire)
    }

    fn set_route(
        &self,
        transport: Transport,
        identity: Option<(u16, u16)>,
        haptics: bool,
        speaker: bool,
    ) {
        let mut route = self.route.lock().unwrap_or_else(|p| p.into_inner());
        let next_identity = identity.or(route.identity);
        let changed = route.transport != transport
            || route.identity != next_identity
            || route.haptics != haptics
            || route.speaker != speaker;
        route.transport = transport;
        route.identity = next_identity;
        route.haptics = haptics;
        route.speaker = speaker;
        if changed {
            route.revision = route.revision.wrapping_add(1);
            drop(route);
            crate::sdl::wake();
        }
    }

    fn set_audio_caps(&self, haptics: bool, speaker: bool) {
        let mut route = self.route.lock().unwrap_or_else(|p| p.into_inner());
        if route.haptics != haptics || route.speaker != speaker {
            route.haptics = haptics;
            route.speaker = speaker;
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
        let wake_shared = Arc::clone(&shared);
        let audio = Arc::new(AudioLane::new(Some(Arc::new(move || {
            wake_shared.notify_audio();
        }))));
        let worker_shared = Arc::clone(&shared);
        let worker_audio = Arc::clone(&audio);
        let guard = WorkerGuard::acquire();
        let worker = std::thread::Builder::new()
            .name(format!("ds5-hid-{}", spec.slot))
            .spawn(move || {
                let _guard = guard;
                run_live_worker(spec, worker_shared, worker_audio);
            })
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
        let wake_shared = Arc::clone(&shared);
        let audio = Arc::new(AudioLane::new(Some(Arc::new(move || {
            wake_shared.notify_audio();
        }))));
        let worker_shared = Arc::clone(&shared);
        let worker_audio = Arc::clone(&audio);
        let guard = WorkerGuard::acquire();
        let worker = std::thread::Builder::new()
            .name(format!("ds5-test-{slot}"))
            .spawn(move || {
                let _guard = guard;
                run_worker_with_backend(slot, backend, worker_shared, worker_audio, None);
            })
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

    /// Whether the controller speaker (`0x5533` / `0x5602`) is available on this controller.
    pub fn has_speaker(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
            && self.audio.speaker_ready()
            && self.route().speaker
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

    /// Pauses adaptive triggers, waveform haptics, and speaker while the Control Center is open
    /// or the app is in the background, and replays remembered triggers on resume.
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if paused {
            self.audio.clear_haptics();
            self.audio.clear_speaker();
            if self.state.triggers_owned {
                let mut relaxed = self.state;
                relaxed.release_triggers();
                self.shared.post(relaxed);
            }
        } else if self.state.triggers_owned {
            self.shared.post(self.state);
        }
    }

    /// Replays remembered trigger effects, lightbar color, and pause state onto a freshly
    /// re-probed DualSense worker so sleep/wake recovery restores the game's current state.
    pub fn replay_memory(&mut self, triggers: TriggerMemory, light: Option<[u8; 3]>, paused: bool) {
        triggers.apply_to(&mut self.state);
        if let Some(rgb) = light {
            self.state.lightbar = Some(rgb);
        }
        self.paused = paused;
        if paused {
            self.audio.clear_haptics();
            self.audio.clear_speaker();
            if self.state.lightbar.is_some() {
                let mut relaxed = self.state;
                relaxed.release_triggers();
                self.shared.post(relaxed);
            }
        } else if self.state.triggers_owned || self.state.lightbar.is_some() {
            self.shared.post(self.state);
        }
    }

    /// Stops the worker without blocking the caller's thread. When `release` is true, the worker
    /// sends one final report releasing trigger resistance before closing.
    pub fn close(mut self, release: bool) {
        self.audio.stop();
        self.shared.stop(release);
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

/// Factory closure opening one USB DualSense ALSA playback sink.
pub(crate) type UsbSinkFactory = Box<dyn FnMut() -> Result<Box<dyn PcmSink>, String> + Send>;

/// Concrete transport owned exclusively by the DualSense worker thread.
pub(crate) enum Backend {
    Usb {
        hid: Box<dyn HidWrite>,
        identity: (u16, u16),
        usb_audio: Option<(String, UsbSinkFactory)>,
    },
    Bluetooth {
        address: Option<String>,
        service: Option<Box<dyn BtServiceSend>>,
        hid: Option<Box<dyn HidWrite>>,
        identity: (u16, u16),
        haptics: bool,
        encoder: Option<Box<dyn SpeakerEncoder>>,
    },
}

fn probe_hidraw_report(hid: &mut dyn HidWrite, report: &[u8]) -> Result<(), i32> {
    let mut last_err = libc::EAGAIN;
    for _ in 0..MAX_CONSECUTIVE_ERRORS {
        match hid.write_report(report, 40) {
            HidWriteOutcome::Written => return Ok(()),
            HidWriteOutcome::Busy => last_err = libc::EAGAIN,
            HidWriteOutcome::Error(errno) => return Err(errno),
        }
    }
    Err(last_err)
}

fn run_live_worker(spec: PadSpec, shared: Arc<Shared>, audio: Arc<AudioLane>) {
    if shared.is_stopping() {
        shared.alive.store(false, Ordering::Release);
        return;
    }
    let serial_opt = (!spec.serial.is_empty()).then_some(spec.serial.as_str());
    let (discovered, hid_opt, mut claim, _diag) = match hidraw::discover_live(
        spec.path.as_deref(),
        serial_opt,
        spec.vendor,
        spec.product,
        spec.known_dualsense_pads.max(1),
    ) {
        Ok(found) => found,
        Err(diag) => {
            crate::logf!(
                "dualsense pad {}: direct path unavailable (hidraw {}, ds_hidraw {}, eacces {}, open_err {}/{}, claimed {}, proc_ok {}, proc_ds {}, pads {}, sdl_path {}, sdl_serial {}, conflict {}); using standard controller path",
                spec.slot,
                diag.hidraw_seen,
                diag.hidraw_dualsense,
                diag.open_eacces,
                diag.open_other_err,
                diag.last_open_errno,
                diag.claimed_skipped,
                diag.proc_readable,
                diag.proc_ds,
                diag.known_dualsense_pads,
                diag.has_sdl_path,
                diag.has_sdl_serial,
                diag.claim_conflict
            );
            shared.set_route(Transport::StandardSdl, None, false, false);
            shared.alive.store(false, Ordering::Release);
            return;
        }
    };

    let identity = (discovered.vendor, discovered.product);
    let backend = match discovered.bus {
        BusKind::Usb => {
            let Some(hid) = hid_opt else {
                crate::logf!(
                    "dualsense pad {}: USB hidraw unavailable; using standard controller path",
                    spec.slot
                );
                shared.set_route(Transport::StandardSdl, Some(identity), false, false);
                shared.alive.store(false, Ordering::Release);
                return;
            };
            let usb_audio = match usb_audio::find_card(
                discovered.usb_path.as_deref(),
                discovered.hidraw_path.as_deref(),
            ) {
                Some(card) => {
                    if !claim.try_claim_alsa_card(card) {
                        crate::logf!(
                            "dualsense pad {}: USB via {} (triggers, light); hw:{card},0 already owned by another pad; ordinary vibration stays on",
                            spec.slot,
                            hid.path()
                        );
                        None
                    } else {
                        match AlsaSink::probe(card) {
                            Ok(()) => {
                                let label = format!("hw:{card},0");
                                crate::logf!(
                                    "dualsense pad {}: USB via {} and {} (triggers, light, fine vibration, speaker)",
                                    spec.slot,
                                    hid.path(),
                                    label
                                );
                                Some((
                                    label,
                                    Box::new(move || {
                                        AlsaSink::open(card)
                                            .map(|s| Box::new(s) as Box<dyn PcmSink>)
                                    })
                                        as Box<
                                            dyn FnMut() -> Result<Box<dyn PcmSink>, String> + Send,
                                        >,
                                ))
                            }
                            Err(e) => {
                                crate::logf!(
                                    "dualsense pad {}: USB via {} (triggers, light); fine vibration and speaker unavailable on hw:{card},0 ({e}); ordinary vibration stays on",
                                    spec.slot,
                                    hid.path()
                                );
                                None
                            }
                        }
                    }
                }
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
        BusKind::Bluetooth => {
            open_bluetooth_backend(spec.slot, discovered, hid_opt, identity, &shared.stop_flag)
        }
    };

    match backend {
        Some(backend) => {
            run_worker_with_backend(spec.slot, backend, shared, audio, Some(claim));
        }
        None => {
            if !shared.is_stopping() {
                crate::logf!(
                    "dualsense pad {}: Bluetooth direct path unavailable; using standard controller path",
                    spec.slot
                );
                shared.set_route(Transport::StandardSdl, Some(identity), false, false);
            }
            shared.alive.store(false, Ordering::Release);
        }
    }
}

fn open_bluetooth_backend(
    slot: u8,
    discovered: DiscoveredPad,
    mut hid_opt: Option<hidraw::RealHidraw>,
    identity: (u16, u16),
    stop: &AtomicBool,
) -> Option<Backend> {
    if stop.load(Ordering::Acquire) {
        return None;
    }
    let mut service: Option<Box<dyn BtServiceSend>> = None;
    let mut haptics = false;

    let mut encoder: Option<Box<dyn SpeakerEncoder>> =
        match crate::opus::StereoEncoder::new_dualsense() {
            Ok(enc) => Some(Box::new(enc)),
            Err(e) => {
                crate::logf!(
                    "dualsense pad {slot}: Opus stereo encoder unavailable ({e}); Bluetooth speaker stays off"
                );
                None
            }
        };

    let silent_haptics = bt_haptic_report_0x32(0, false, &[0u8; HAPTICS_FRAMES * 2]);
    let silent_speaker = encoder.as_mut().and_then(|enc| {
        let opus = enc.encode_480(&[0i16; 960])?;
        Some(report_with_config(
            0,
            0,
            BT_AUDIO_CONFIG_WEBOS,
            SPEAKER_VOLUME_MAX,
            &opus,
            None,
        ))
    });

    if let Some(addr) = discovered.bt_address.as_deref()
        && !stop.load(Ordering::Acquire)
    {
        match LunaBus::open() {
            Ok(mut bus) => {
                let probe_31 = OutputState::default().bt_report(0);
                match bus.probe(addr, &probe_31, stop) {
                    Ok(()) => {
                        if stop.load(Ordering::Acquire) {
                            return None;
                        }
                        if let Some(ref probe_36) = silent_speaker {
                            match bus.probe(addr, probe_36, stop) {
                                Ok(()) => {
                                    haptics = true;
                                    crate::logf!(
                                        "dualsense pad {slot}: Bluetooth via webOS service (triggers, light, fine vibration, speaker)"
                                    );
                                }
                                Err(e) => {
                                    if stop.load(Ordering::Acquire) {
                                        return None;
                                    }
                                    encoder = None;
                                    crate::logf!(
                                        "dualsense pad {slot}: Bluetooth service declined speaker report 0x36 ({e}); trying fine vibration 0x32"
                                    );
                                    match bus.probe(addr, &silent_haptics, stop) {
                                        Ok(()) => {
                                            haptics = true;
                                            crate::logf!(
                                                "dualsense pad {slot}: Bluetooth via webOS service (triggers, light, fine vibration; speaker off)"
                                            );
                                        }
                                        Err(e2) => {
                                            if stop.load(Ordering::Acquire) {
                                                return None;
                                            }
                                            crate::logf!(
                                                "dualsense pad {slot}: Bluetooth service accepted triggers/light but declined fine vibration ({e2}); ordinary vibration stays on"
                                            );
                                        }
                                    }
                                }
                            }
                        } else {
                            match bus.probe(addr, &silent_haptics, stop) {
                                Ok(()) => {
                                    haptics = true;
                                    crate::logf!(
                                        "dualsense pad {slot}: Bluetooth via webOS service (triggers, light, fine vibration)"
                                    );
                                }
                                Err(e) => {
                                    if stop.load(Ordering::Acquire) {
                                        return None;
                                    }
                                    crate::logf!(
                                        "dualsense pad {slot}: Bluetooth service accepted triggers/light but declined fine vibration ({e}); ordinary vibration stays on"
                                    );
                                }
                            }
                        }
                        service = Some(Box::new(bus));
                    }
                    Err(e) => {
                        if stop.load(Ordering::Acquire) {
                            return None;
                        }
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

    if stop.load(Ordering::Acquire) {
        return None;
    }

    if service.is_none()
        && let Some(hid) = hid_opt.as_mut()
    {
        match silent_speaker
            .as_ref()
            .map(|probe_36| probe_hidraw_report(hid, probe_36))
        {
            Some(Ok(())) => {
                haptics = true;
                crate::logf!(
                    "dualsense pad {slot}: Bluetooth via {} (triggers, light, fine vibration, speaker)",
                    hid.path()
                );
            }
            other => {
                if let Some(Err(errno)) = other {
                    encoder = None;
                    crate::logf!(
                        "dualsense pad {slot}: Bluetooth hidraw declined speaker report 0x36 (errno {errno}); trying fine vibration 0x32"
                    );
                }
                if stop.load(Ordering::Acquire) {
                    return None;
                }
                match probe_hidraw_report(hid, &silent_haptics) {
                    Ok(()) => {
                        haptics = true;
                        crate::logf!(
                            "dualsense pad {slot}: Bluetooth via {} (triggers, light, fine vibration; speaker off)",
                            hid.path()
                        );
                    }
                    Err(errno) => {
                        crate::logf!(
                            "dualsense pad {slot}: Bluetooth via {} (triggers, light); fine vibration refused by hidraw (errno {errno}); ordinary vibration stays on",
                            hid.path()
                        );
                    }
                }
            }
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
        encoder,
    })
}

fn run_worker_with_backend(
    slot: u8,
    backend: Backend,
    shared: Arc<Shared>,
    audio: Arc<AudioLane>,
    claim: Option<DeviceClaim>,
) {
    let _claim = claim;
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
            encoder,
        } => run_bt_worker(
            slot, address, service, hid, identity, haptics, encoder, shared, audio,
        ),
    }
}

fn run_usb_worker(
    slot: u8,
    mut hid: Box<dyn HidWrite>,
    identity: (u16, u16),
    usb_audio: Option<(String, UsbSinkFactory)>,
    shared: Arc<Shared>,
    audio: Arc<AudioLane>,
) {
    let mut audio_worker = None;
    let mut has_audio = false;
    if let Some((card_label, open_sink)) = usb_audio {
        let on_lost_shared = Arc::clone(&shared);
        if let Some(handle) = spawn_usb_worker(
            slot,
            card_label,
            Arc::clone(&audio),
            open_sink,
            Box::new(move || on_lost_shared.set_audio_caps(false, false)),
        ) {
            audio_worker = Some(handle);
            has_audio = true;
        }
    }
    shared.set_route(Transport::UsbHidraw, Some(identity), has_audio, has_audio);

    let mut consecutive_errors: u32 = 0;
    let mut sent_ok: u32 = 0;
    let mut total_errors: u32 = 0;
    let mut last_errno: i32 = 0;
    let mut last_state = OutputState::default();
    let mut applied_spk_rev: Option<u64> = None;

    // Route USB internal speaker immediately at attach so ch0/ch1 play through the controller's
    // own speaker rather than waiting for a trigger/lightbar report (never touching TV sound).
    if has_audio {
        let ctrl = audio.speaker_control();
        let init = OutputState {
            usb_audio: Some(ctrl.to_usb_audio_state()),
            mic_led: ctrl.mic_led,
            ..OutputState::default()
        };
        if hid.write_report(&init.usb_report(), 20) == HidWriteOutcome::Written {
            applied_spk_rev = Some(ctrl.revision);
            sent_ok = sent_ok.saturating_add(1);
        }
    }

    loop {
        let spk_ctrl = has_audio.then(|| audio.speaker_control());
        let spk_dirty = spk_ctrl.is_some_and(|c| applied_spk_rev != Some(c.revision));

        let (state, stopping) = {
            let mut m = shared.mailbox.lock().unwrap_or_else(|p| p.into_inner());
            if m.pending.is_none() && !m.stop && !m.audio_pending && !spk_dirty {
                let (guard, _) = shared
                    .wake
                    .wait_timeout(m, Duration::from_millis(250))
                    .unwrap_or_else(|p| p.into_inner());
                m = guard;
            }
            m.audio_pending = false;
            (m.pending.take(), m.stop)
        };

        let spk_ctrl = has_audio.then(|| audio.speaker_control());
        let spk_dirty = spk_ctrl.is_some_and(|c| applied_spk_rev != Some(c.revision));

        let mut to_send = if let Some(s) = state {
            last_state = s;
            Some(s)
        } else if spk_dirty {
            Some(last_state)
        } else {
            None
        };

        let Some(ref mut state) = to_send else {
            if stopping {
                break;
            }
            continue;
        };

        let sent_spk_rev = spk_ctrl.map(|ctrl| {
            state.usb_audio = Some(ctrl.to_usb_audio_state());
            if ctrl.mic_led.is_some() {
                state.mic_led = ctrl.mic_led;
            }
            ctrl.revision
        });

        let report = state.usb_report();
        let outcome = hid.write_report(&report, 20);
        let ok = match outcome {
            HidWriteOutcome::Written => {
                consecutive_errors = 0;
                sent_ok = sent_ok.saturating_add(1);
                if let Some(rev) = sent_spk_rev {
                    applied_spk_rev = Some(rev);
                }
                true
            }
            HidWriteOutcome::Busy => {
                // Leave `applied_spk_rev` unchanged so a Busy write retries the volume update.
                std::thread::sleep(Duration::from_millis(5));
                true
            }
            HidWriteOutcome::Error(errno) => {
                consecutive_errors += 1;
                total_errors = total_errors.saturating_add(1);
                last_errno = errno;
                false
            }
        };

        if stopping {
            break;
        }
        if !ok && consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
            crate::logf!(
                "dualsense pad {slot}: USB direct path stopped on {} after {consecutive_errors} consecutive write errors (errno {last_errno}, ok {sent_ok}, err {total_errors}); falling back to standard controller path",
                hid.path()
            );
            audio.stop();
            shared.set_route(Transport::StandardSdl, Some(identity), false, false);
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
    mut encoder: Option<Box<dyn SpeakerEncoder>>,
    shared: Arc<Shared>,
    audio: Arc<AudioLane>,
) {
    let initial_transport = if service.is_some() {
        Transport::BluetoothService
    } else if hid.is_some() {
        Transport::BluetoothHidraw
    } else {
        shared.set_route(Transport::StandardSdl, Some(identity), false, false);
        shared.alive.store(false, Ordering::Release);
        return;
    };
    let mut speaker_enabled = haptics_enabled && encoder.is_some();
    audio.set_haptics_ready(haptics_enabled);
    audio.set_speaker_ready(speaker_enabled);
    shared.set_route(
        initial_transport,
        Some(identity),
        haptics_enabled,
        speaker_enabled,
    );

    let mut bt_state_seq: u8 = 1;
    let mut bt_audio_report_seq: u8 = 1;
    let mut bt_audio_pkt_seq: u8 = 1;
    let mut consecutive_errors: u32 = 0;
    let mut total_errors: u32 = 0;
    let mut last_errno: i32 = 0;
    let mut sent_state: u32 = 0;

    let mut audio_active = false;
    let mut was_haptics = false;
    let mut spk_was_on = false;
    let mut spk_live = false;
    let mut prefill_left: usize = 0;
    let mut spk_owed: usize = 0;
    let mut pad_playing = false;
    let mut pad_fifo: i32 = 0;
    let mut pad_fifo_min: i32 = 0;
    let mut pad_starved: u32 = 0;
    let mut spk_restarts: u32 = 0;
    let mut waited: u32 = 0;
    let mut caught_up: u32 = 0;
    let mut sent_audio: u32 = 0;
    let mut busy_audio: u32 = 0;
    let mut pending_0x36: Option<[u8; REPORT_BYTES]> = None;

    let mut next_tick: Option<Instant> = None;
    let mut last_log = Instant::now();

    #[allow(clippy::too_many_arguments)]
    let send_bt = |report: &[u8],
                   wait_ms: i32,
                   service: &mut Option<Box<dyn BtServiceSend>>,
                   hid: &mut Option<Box<dyn HidWrite>>,
                   haptics_now: bool,
                   speaker_now: bool,
                   consecutive_errors: &mut u32,
                   total_errors: &mut u32,
                   last_errno: &mut i32|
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
                    *consecutive_errors = 0;
                    if let Some(h) = hid.as_ref() {
                        crate::logf!(
                            "dualsense pad {slot}: Bluetooth service failed; falling back to {}",
                            h.path()
                        );
                        shared.set_route(
                            Transport::BluetoothHidraw,
                            Some(identity),
                            haptics_now,
                            speaker_now,
                        );
                    }
                }
            }
        }
        if let Some(h) = hid.as_mut() {
            match h.write_report(report, wait_ms) {
                HidWriteOutcome::Written => {
                    *consecutive_errors = 0;
                    SendOutcome::Sent
                }
                HidWriteOutcome::Busy => SendOutcome::Busy,
                HidWriteOutcome::Error(errno) => {
                    *consecutive_errors += 1;
                    *total_errors = total_errors.saturating_add(1);
                    *last_errno = errno;
                    SendOutcome::Failed
                }
            }
        } else {
            *consecutive_errors = MAX_CONSECUTIVE_ERRORS;
            *total_errors = total_errors.saturating_add(1);
            SendOutcome::Failed
        }
    };

    #[allow(clippy::too_many_arguments)]
    let log_bt = |why: &str,
                  audio: &AudioLane,
                  sent: &mut u32,
                  busy: &mut u32,
                  waited: &mut u32,
                  caught_up: &mut u32,
                  spk_restarts: &mut u32,
                  pad_fifo: i32,
                  pad_fifo_min: &mut i32,
                  pad_starved: &mut u32,
                  via_service: bool| {
        let mut inner = audio.inner.lock().unwrap_or_else(|p| p.into_inner());
        let (hap_rx, spk_rx, spk_gaps, dropped) = (
            inner.hap.rx_blocks,
            inner.spk.rx_blocks,
            inner.spk.sequence_gaps,
            inner.hap.dropped_blocks
                + inner.hap.trimmed
                + inner.spk.dropped_blocks
                + inner.spk.trimmed,
        );
        inner.hap.rx_blocks = 0;
        inner.spk.rx_blocks = 0;
        inner.spk.sequence_gaps = 0;
        inner.hap.dropped_blocks = 0;
        inner.hap.trimmed = 0;
        inner.spk.dropped_blocks = 0;
        inner.spk.trimmed = 0;
        drop(inner);
        if hap_rx > 0 || spk_rx > 0 || *sent > 0 || *busy > 0 {
            let via = if via_service { "service" } else { "hidraw" };
            crate::logf!(
                "dualsense pad {slot}: BT {why}: spk rx {spk_rx}, hap rx {hap_rx}, sent {}, busy {}, waited {}, catch-up {}, lost {spk_gaps}, restarts {}, pad FIFO min {}, dry {}, dropped {dropped} ({via})",
                *sent,
                *busy,
                *waited,
                *caught_up,
                *spk_restarts,
                *pad_fifo_min,
                *pad_starved
            );
        }
        *sent = 0;
        *busy = 0;
        *waited = 0;
        *caught_up = 0;
        *spk_restarts = 0;
        *pad_starved = 0;
        *pad_fifo_min = pad_fifo;
    };

    loop {
        let has_audio_work = if haptics_enabled || speaker_enabled {
            let inner = audio.inner.lock().unwrap_or_else(|p| p.into_inner());
            audio_active
                || (haptics_enabled && !inner.hap.is_empty())
                || (speaker_enabled && !inner.spk.is_empty())
        } else {
            false
        };

        let (state, stopping) = {
            let mut m = shared.mailbox.lock().unwrap_or_else(|p| p.into_inner());
            if m.pending.is_none() && !m.stop && !m.audio_pending {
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
            m.audio_pending = false;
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
                speaker_enabled,
                &mut consecutive_errors,
                &mut total_errors,
                &mut last_errno,
            );
            if outcome == SendOutcome::Sent {
                sent_state = sent_state.saturating_add(1);
            }
            if stopping {
                break;
            }
            if outcome == SendOutcome::Failed && consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                crate::logf!(
                    "dualsense pad {slot}: Bluetooth direct path stopped after {consecutive_errors} consecutive write errors (errno {last_errno}, state_ok {sent_state}, audio_ok {sent_audio}, err {total_errors}); falling back to standard controller path"
                );
                audio.set_haptics_ready(false);
                audio.set_speaker_ready(false);
                shared.set_route(Transport::StandardSdl, Some(identity), false, false);
                break;
            }
        } else if stopping {
            break;
        }

        if !haptics_enabled && !speaker_enabled {
            continue;
        }

        let now = Instant::now();
        if !audio_active {
            let has_queued = {
                let inner = audio.inner.lock().unwrap_or_else(|p| p.into_inner());
                (haptics_enabled && !inner.hap.is_empty())
                    || (speaker_enabled && !inner.spk.is_empty())
            };
            if !has_queued {
                continue;
            }
            audio_active = true;
            pending_0x36 = None;
            spk_was_on = false;
            spk_live = false;
            prefill_left = 0;
            spk_owed = 0;
            pad_playing = false;
            last_log = now;
            next_tick = Some(now);
            crate::logf!("dualsense pad {slot}: Bluetooth audio started");
        }

        if next_tick.is_some_and(|t| now < t) {
            continue;
        }
        // Whole periods from the last tick preserve the controller's 93.75 Hz phase, capped so a
        // long webOS app freeze never spins or overflows `pad_fifo`.
        let mut skipped: usize = 0;
        if let Some(tick) = next_tick.as_mut() {
            if now.saturating_duration_since(*tick) > Duration::from_secs(1) {
                *tick = now + PERIOD;
                skipped = 0;
            } else {
                let mut ticks = 0usize;
                while *tick <= now {
                    *tick += PERIOD;
                    ticks += 1;
                }
                skipped = ticks.saturating_sub(1);
            }
        }

        let (hap_live, spk_on, spk_queued, spk_burst_on, spk_ctrl) = {
            let mut inner = audio.inner.lock().unwrap_or_else(|p| p.into_inner());
            let hap_live = haptics_enabled && inner.hap.is_active(now, HAP_ACTIVE_HOLD);
            if hap_live {
                inner.hap.trim_if_over(HAP_MAX_FRAMES, HAP_TARGET_FRAMES);
                let flush_short = !inner.hap.is_empty()
                    && inner.hap.last_push.is_some_and(|at| {
                        now.saturating_duration_since(at) >= Duration::from_millis(10)
                    });
                if !inner.hap.primed && (inner.hap.len() >= BT_HAP_PRIME_FRAMES || flush_short) {
                    inner.hap.primed = true;
                }
            } else {
                inner.hap.clear();
            }

            let spk_on = speaker_enabled && inner.spk.is_active(now, BT_SPEAKER_HOLD);
            if spk_was_on && !spk_on {
                inner.spk.clear();
            }
            spk_was_on = spk_on;
            let spk_quiet = inner
                .spk
                .last_push
                .is_some_and(|at| now.saturating_duration_since(at) >= BT_SPEAKER_QUIET);
            if !spk_on {
                spk_live = false;
                prefill_left = 0;
                spk_owed = 0;
                pending_0x36 = None;
            } else if !spk_live
                && (inner.spk.len() >= BT_SPEAKER_PREFILL * REPORT_FRAMES || spk_quiet)
            {
                spk_live = true;
                inner.spk.primed = true;
                prefill_left = BT_SPEAKER_PREFILL - 1;
                spk_restarts = spk_restarts.saturating_add(1);
                pad_playing = false;
                pad_fifo = 0;
                pad_fifo_min = 0;
            }
            (
                hap_live,
                spk_on,
                inner.spk.len(),
                !spk_quiet,
                inner.speaker_control,
            )
        };

        let mut base = 1usize;
        let mut reports_due = 0usize;
        if !spk_live {
            pad_playing = false;
        } else if pad_playing {
            pad_fifo -= 1 + skipped as i32;
            if pad_fifo < 0 {
                pad_starved = pad_starved.saturating_add(1);
                pad_fifo = 0;
            }
            if pad_fifo < pad_fifo_min {
                pad_fifo_min = pad_fifo;
            }
        }
        if spk_live {
            if prefill_left > 0 && spk_queued >= 2 * REPORT_FRAMES {
                prefill_left -= 1;
                base = 2;
            }
            if pending_0x36.is_none() && spk_queued < REPORT_FRAMES && spk_burst_on {
                if spk_owed < BT_SPEAKER_PREFILL {
                    spk_owed += 1;
                }
                waited = waited.saturating_add(1);
            } else {
                reports_due = bt_reports_for_tick(base, skipped + spk_owed, spk_queued);
            }
        }

        let prev_haptics = was_haptics;
        was_haptics = hap_live;
        audio_active = hap_live || spk_on;

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum BtAudioKind {
            None,
            Speaker0x36,
            Haptics0x32,
        }

        let mut last_outcome = SendOutcome::Sent;
        let mut sent_kind = BtAudioKind::None;
        if spk_live {
            for i in 0..reports_due {
                if last_outcome != SendOutcome::Sent {
                    break;
                }
                if pending_0x36.is_none() {
                    let (speaker_frames, hap_samples) = {
                        let mut inner = audio.inner.lock().unwrap_or_else(|p| p.into_inner());
                        let hap_samples =
                            hap_live.then(|| pull_bt_haptics(&mut inner.hap, hap_live));
                        let mut spk_buf = [[0i16; 2]; REPORT_FRAMES];
                        inner.spk.pull_stereo(&mut spk_buf);
                        (spk_buf, hap_samples)
                    };
                    let (hw_vol, pcm_gain) =
                        bt_speaker_volume_and_gain(spk_ctrl.volume, spk_ctrl.muted);
                    let resampled = prepare_bt_speaker_mono(&speaker_frames, pcm_gain);
                    if let Some(enc) = encoder.as_mut()
                        && let Some(opus) = enc.encode_480(&resampled)
                    {
                        let rpt = report_with_config(
                            bt_audio_report_seq,
                            bt_audio_pkt_seq,
                            BT_AUDIO_CONFIG_WEBOS,
                            hw_vol,
                            &opus,
                            hap_samples.as_ref(),
                        );
                        bt_audio_report_seq = bt_audio_report_seq.wrapping_add(1);
                        bt_audio_pkt_seq = bt_audio_pkt_seq.wrapping_add(1);
                        pending_0x36 = Some(rpt);
                    }
                }
                if let Some(ref rpt) = pending_0x36 {
                    sent_kind = BtAudioKind::Speaker0x36;
                    last_outcome = send_bt(
                        rpt,
                        3,
                        &mut service,
                        &mut hid,
                        haptics_enabled,
                        speaker_enabled,
                        &mut consecutive_errors,
                        &mut total_errors,
                        &mut last_errno,
                    );
                    match last_outcome {
                        SendOutcome::Sent => {
                            pending_0x36 = None;
                            sent_audio = sent_audio.saturating_add(1);
                            pad_fifo += 1;
                            pad_playing = true;
                            if i >= base {
                                caught_up = caught_up.saturating_add(1);
                                spk_owed = spk_owed.saturating_sub(1);
                            }
                        }
                        SendOutcome::Busy => {
                            busy_audio = busy_audio.saturating_add(1);
                        }
                        SendOutcome::Failed => {}
                    }
                }
            }
        } else if hap_live || prev_haptics {
            let samples = {
                let mut inner = audio.inner.lock().unwrap_or_else(|p| p.into_inner());
                pull_bt_haptics(&mut inner.hap, hap_live)
            };
            let seq = bt_audio_report_seq;
            bt_audio_report_seq = bt_audio_report_seq.wrapping_add(1);
            let report = bt_haptic_report_0x32(seq, speaker_enabled, &samples);
            sent_kind = BtAudioKind::Haptics0x32;
            last_outcome = send_bt(
                &report,
                3,
                &mut service,
                &mut hid,
                haptics_enabled,
                speaker_enabled,
                &mut consecutive_errors,
                &mut total_errors,
                &mut last_errno,
            );
            match last_outcome {
                SendOutcome::Sent => {
                    sent_audio = sent_audio.saturating_add(1);
                }
                SendOutcome::Busy => {
                    busy_audio = busy_audio.saturating_add(1);
                }
                SendOutcome::Failed => {}
            }
        }

        if last_outcome == SendOutcome::Failed && consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
            // If hidraw rejected 398-byte `0x36` speaker reports (e.g. after a mid-stream fallback
            // from Luna), step down to 142-byte `0x32` haptics first instead of turning off both.
            if sent_kind == BtAudioKind::Speaker0x36
                && service.is_none()
                && hid.is_some()
                && speaker_enabled
                && haptics_enabled
            {
                speaker_enabled = false;
                encoder = None;
                audio.set_speaker_ready(false);
                audio.clear_speaker();
                spk_live = false;
                spk_was_on = false;
                prefill_left = 0;
                spk_owed = 0;
                pending_0x36 = None;
                consecutive_errors = 0;
                crate::logf!(
                    "dualsense pad {slot}: Bluetooth speaker 0x36 stopped after {MAX_CONSECUTIVE_ERRORS} consecutive errors (errno {last_errno}, audio_ok {sent_audio}, err {total_errors}); keeping fine vibration 0x32"
                );
                shared.set_audio_caps(haptics_enabled, false);
                continue;
            }

            haptics_enabled = false;
            speaker_enabled = false;
            audio.set_haptics_ready(false);
            audio.set_speaker_ready(false);
            audio.clear_all();
            audio_active = false;
            was_haptics = false;
            spk_live = false;
            pending_0x36 = None;
            next_tick = None;
            if service.is_none() && hid.is_none() {
                crate::logf!(
                    "dualsense pad {slot}: Bluetooth direct path stopped after {consecutive_errors} consecutive errors (errno {last_errno}, state_ok {sent_state}, audio_ok {sent_audio}, err {total_errors}); falling back to standard controller path"
                );
                shared.set_route(Transport::StandardSdl, Some(identity), false, false);
                break;
            }
            crate::logf!(
                "dualsense pad {slot}: Bluetooth audio stopped after {consecutive_errors} consecutive errors (errno {last_errno}, audio_ok {sent_audio}, err {total_errors}); ordinary vibration stays on"
            );
            consecutive_errors = 0;
            shared.set_audio_caps(false, false);
            continue;
        }

        if !audio_active {
            next_tick = None;
            log_bt(
                "idle",
                &audio,
                &mut sent_audio,
                &mut busy_audio,
                &mut waited,
                &mut caught_up,
                &mut spk_restarts,
                pad_fifo,
                &mut pad_fifo_min,
                &mut pad_starved,
                service.is_some(),
            );
        } else if now.saturating_duration_since(last_log) >= BT_LOG_INTERVAL {
            log_bt(
                "running",
                &audio,
                &mut sent_audio,
                &mut busy_audio,
                &mut waited,
                &mut caught_up,
                &mut spk_restarts,
                pad_fifo,
                &mut pad_fifo_min,
                &mut pad_starved,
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
        &mut waited,
        &mut caught_up,
        &mut spk_restarts,
        pad_fifo,
        &mut pad_fifo_min,
        &mut pad_starved,
        service.is_some(),
    );
    audio.set_haptics_ready(false);
    audio.set_speaker_ready(false);
    shared.alive.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::control::haptics::Pcm;
    use nightjar_desktop_config::dualsense_reports::{
        BT_REPORT_BYTES, DUALSENSE_PRODUCT_ID, OPUS_BYTES, OPUS_FRAMES, PAIR_BYTES, REPORT_BYTES,
        USB_REPORT_BYTES, crc32,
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

    struct FakeEncoder {
        seen_samples: Arc<Mutex<Vec<i16>>>,
    }

    impl SpeakerEncoder for FakeEncoder {
        fn encode_480(&mut self, pcm: &[i16; OPUS_FRAMES * 2]) -> Option<[u8; OPUS_BYTES]> {
            self.seen_samples.lock().unwrap().push(pcm[0]);
            let mut packet = [0xA5u8; OPUS_BYTES];
            packet[0] = (pcm[0] >> 8) as u8;
            Some(packet)
        }
    }

    struct FakeSink;

    impl PcmSink for FakeSink {
        fn write_period(
            &mut self,
            _interleaved: &[i16],
            _stop: &AtomicBool,
        ) -> Result<usb_audio::WriteOutcome, String> {
            std::thread::sleep(Duration::from_millis(2));
            Ok(usb_audio::WriteOutcome::Written)
        }

        fn drop_pending(&mut self) {}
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

    fn make_pcm(seq: u32, frames: usize, sample: [i16; 2]) -> Pcm {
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
        assert!(!pad.has_speaker());
        assert_eq!(
            pad.route().controller_test_label().as_deref(),
            Some("DualSense over USB: triggers and light (ordinary vibration)")
        );

        pad.set_adaptive_triggers(0x0C, 0x02, 0x06, &[3; 10], &[4; 10]);
        wait_for(|| !written.lock().unwrap().is_empty());
        pad.set_lightbar([0xAA, 0xBB, 0xCC]);
        wait_for(|| written.lock().unwrap().len() >= 2);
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
    fn usb_worker_routes_internal_speaker_and_updates_volume_via_audio_control() {
        let written = Arc::new(Mutex::new(Vec::new()));
        let pad = DualSensePad::spawn_with_backend(
            0,
            Backend::Usb {
                hid: Box::new(FakeHid {
                    path: "/dev/hidraw0".into(),
                    written: Arc::clone(&written),
                    fail_after: None,
                    delay_first: None,
                }),
                identity: (SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID),
                usb_audio: Some((
                    "hw:3,0".into(),
                    Box::new(|| Ok(Box::new(FakeSink) as Box<dyn PcmSink>)),
                )),
            },
        );
        wait_for(|| pad.has_speaker() && pad.has_haptics());
        assert_eq!(
            pad.route().controller_test_label().as_deref(),
            Some("DualSense over USB: triggers, light, fine vibration, and speaker")
        );
        // Initial USB 0x02 routes internal speaker (0x30) at full volume (0x64).
        wait_for(|| !written.lock().unwrap().is_empty());
        {
            let r = &written.lock().unwrap()[0];
            assert_eq!(r[0], 0x02);
            assert_eq!(r[6], 0x64);
            assert_eq!(r[8], 0x30);
        }

        // Host lowers speaker volume to 0x35 via ControllerAudioControl (0x5535).
        let lane = pad.audio_lane();
        lane.apply_audio_control(&audio::AudioControlUpdate {
            controller: 0,
            speaker_volume: Some(0x35),
            speaker_muted: Some(false),
            mic_led: None,
        });
        wait_for(|| {
            written
                .lock()
                .unwrap()
                .iter()
                .any(|r| r[6] == 0x35 && r[8] == 0x30)
        });
        pad.close_and_join(false);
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
                encoder: None,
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
                encoder: None,
            },
        );
        wait_for(|| pad.route().transport == Transport::BluetoothService && pad.has_haptics());
        assert!(!pad.has_speaker());
        assert_eq!(
            pad.route().controller_test_label().as_deref(),
            Some("DualSense over Bluetooth (TV service): triggers, light, and fine vibration")
        );

        let lane = pad.audio_lane();
        pad.set_adaptive_triggers(0x04, 0x00, 0x02, &[0; 10], &[7; 10]);
        for seq in 1..=5u32 {
            lane.push_haptics(&make_pcm(seq, 240, [16_384, -16_384]));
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
    fn bluetooth_worker_sends_0x36_speaker_reports_with_player_volume_and_crc32() {
        let svc_log = Arc::new(Mutex::new(Vec::new()));
        let seen_samples = Arc::new(Mutex::new(Vec::new()));
        let pad = DualSensePad::spawn_with_backend(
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
                encoder: Some(Box::new(FakeEncoder {
                    seen_samples: Arc::clone(&seen_samples),
                })),
            },
        );
        wait_for(|| pad.has_speaker() && pad.has_haptics());
        assert_eq!(
            pad.route().controller_test_label().as_deref(),
            Some(
                "DualSense over Bluetooth (TV service): triggers, light, fine vibration, and speaker"
            )
        );

        let lane = pad.audio_lane();
        // Set player/host speaker volume to 0x4E (within BT firmware's native hardware range).
        lane.apply_audio_control(&audio::AudioControlUpdate {
            controller: 0,
            speaker_volume: Some(0x4E),
            speaker_muted: Some(false),
            mic_led: None,
        });
        // Feed 10 reports (5120 frames = 22 blocks of 240 frames) to satisfy pre-fill immediately.
        for seq in 1..=22u32 {
            lane.push_speaker(&make_pcm(seq, 240, [4_000, 6_000]));
        }

        wait_for(|| {
            svc_log
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.len() == REPORT_BYTES && r[0] == 0x36)
        });
        pad.close_and_join(false);

        let log = svc_log.lock().unwrap();
        let spk = log
            .iter()
            .find(|r| r.len() == REPORT_BYTES && r[0] == 0x36)
            .expect("expected 0x36 speaker report");
        // Audio config = 64 (webOS verified), speaker volume = 0x4E, routing = 0x30 (internal speaker).
        assert_eq!(&spk[2..10], &[0x91, 7, 0xFE, 64, 64, 64, 64, 64]);
        assert_eq!(spk[18], 0x4E);
        assert_eq!(spk[20], 0x30);
        // Valid 0xA2 CRC-32 across 394 body bytes.
        let crc = crc32(crc32(0, &[0xA2]), &spk[..394]);
        assert_eq!(u32::from_le_bytes(spk[394..398].try_into().unwrap()), crc);
        // Mono average of (4000, 6000) = 5000 passed into encoder.
        assert!(seen_samples.lock().unwrap().contains(&5_000));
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

    #[test]
    fn non_sony_ps5_type_pad_never_spawns_dualsense_worker() {
        let third_party = PadSpec {
            slot: 0,
            vendor: 0x1532,
            product: 0x1008,
            path: None,
            serial: "aa:bb:cc:dd:ee:ff".into(),
            known_dualsense_pads: 1,
        };
        assert!(!third_party.is_dualsense());
        assert!(DualSensePad::spawn(third_party).is_none());

        let unknown_vendor = PadSpec {
            slot: 0,
            vendor: 0,
            product: 0,
            path: None,
            serial: String::new(),
            known_dualsense_pads: 1,
        };
        assert!(!unknown_vendor.is_dualsense());
        assert!(DualSensePad::spawn(unknown_vendor).is_none());
    }

    struct Reject0x36Hid {
        path: String,
        written: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    impl HidWrite for Reject0x36Hid {
        fn write_report(&mut self, report: &[u8], _wait_ms: i32) -> HidWriteOutcome {
            if report.first() == Some(&0x36) {
                return HidWriteOutcome::Error(libc::EINVAL);
            }
            self.written.lock().unwrap().push(report.to_vec());
            HidWriteOutcome::Written
        }

        fn path(&self) -> &str {
            &self.path
        }
    }

    #[test]
    fn bluetooth_luna_to_hidraw_step_down_keeps_0x32_haptics_when_0x36_rejected() {
        let svc_log = Arc::new(Mutex::new(Vec::new()));
        let hid_log = Arc::new(Mutex::new(Vec::new()));
        let seen_samples = Arc::new(Mutex::new(Vec::new()));
        let pad = DualSensePad::spawn_with_backend(
            0,
            Backend::Bluetooth {
                address: Some("aa:bb:cc:dd:ee:ff".into()),
                service: Some(Box::new(FakeBtService {
                    written: Arc::clone(&svc_log),
                    fail: true,
                })),
                hid: Some(Box::new(Reject0x36Hid {
                    path: "/dev/hidraw3".into(),
                    written: Arc::clone(&hid_log),
                })),
                identity: (SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID),
                haptics: true,
                encoder: Some(Box::new(FakeEncoder {
                    seen_samples: Arc::clone(&seen_samples),
                })),
            },
        );
        wait_for(|| pad.has_speaker() && pad.has_haptics());

        let lane = pad.audio_lane();
        // Feed speaker (triggers Luna fail -> hidraw switch -> 3x 0x36 EINVAL -> step-down to 0x32)
        // alongside live haptics so 0x32 keeps running after speaker drops.
        for seq in 1..=25u32 {
            lane.push_speaker(&make_pcm(seq, 240, [4_000, 4_000]));
            lane.push_haptics(&make_pcm(seq, 240, [16_384, -16_384]));
        }

        wait_for(|| {
            pad.route().transport == Transport::BluetoothHidraw
                && !pad.has_speaker()
                && pad.has_haptics()
        });

        // Keep feeding haptics and confirm 0x32 reports arrive over hidraw.
        for seq in 26..=35u32 {
            lane.push_haptics(&make_pcm(seq, 240, [16_384, -16_384]));
        }
        wait_for(|| {
            hid_log
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.len() == PAIR_BYTES && r[0] == 0x32)
        });
        assert!(pad.has_haptics());
        assert!(!pad.has_speaker());
        pad.close_and_join(false);
    }

    #[test]
    fn bluetooth_short_pulse_wakes_idle_worker_promptly_without_250ms_stall() {
        let svc_log = Arc::new(Mutex::new(Vec::new()));
        let pad = DualSensePad::spawn_with_backend(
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
                encoder: None,
            },
        );
        wait_for(|| pad.has_haptics());
        // Let the worker settle into its idle wait.
        std::thread::sleep(Duration::from_millis(20));

        let lane = pad.audio_lane();
        let started = Instant::now();
        // Short 2-block (10 ms) pulse: would expire if the worker missed the wake and slept 250 ms.
        lane.push_haptics(&make_pcm(1, 240, [16_384, -16_384]));
        lane.push_haptics(&make_pcm(2, 240, [16_384, -16_384]));

        wait_for(|| {
            svc_log
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.len() == PAIR_BYTES && r[0] == 0x32 && r[13] == 64)
        });
        assert!(
            started.elapsed() < Duration::from_millis(120),
            "idle BT worker woke too slowly ({:?})",
            started.elapsed()
        );
        pad.close_and_join(false);
    }

    struct BusyOnceHid {
        path: String,
        written: Arc<Mutex<Vec<Vec<u8>>>>,
        busy_next: Arc<AtomicBool>,
    }

    impl HidWrite for BusyOnceHid {
        fn write_report(&mut self, report: &[u8], _wait_ms: i32) -> HidWriteOutcome {
            if self.busy_next.swap(false, Ordering::AcqRel) {
                return HidWriteOutcome::Busy;
            }
            self.written.lock().unwrap().push(report.to_vec());
            HidWriteOutcome::Written
        }

        fn path(&self) -> &str {
            &self.path
        }
    }

    #[test]
    fn usb_busy_write_retries_pending_speaker_volume_update() {
        let written = Arc::new(Mutex::new(Vec::new()));
        let busy_next = Arc::new(AtomicBool::new(false));
        let pad = DualSensePad::spawn_with_backend(
            0,
            Backend::Usb {
                hid: Box::new(BusyOnceHid {
                    path: "/dev/hidraw0".into(),
                    written: Arc::clone(&written),
                    busy_next: Arc::clone(&busy_next),
                }),
                identity: (SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID),
                usb_audio: Some((
                    "hw:3,0".into(),
                    Box::new(|| Ok(Box::new(FakeSink) as Box<dyn PcmSink>)),
                )),
            },
        );
        wait_for(|| !written.lock().unwrap().is_empty());

        // Make the next write return Busy, then push a speaker volume change to 0x22.
        busy_next.store(true, Ordering::Release);
        pad.audio_lane()
            .apply_audio_control(&audio::AudioControlUpdate {
                controller: 0,
                speaker_volume: Some(0x22),
                speaker_muted: Some(false),
                mic_led: None,
            });

        wait_for(|| written.lock().unwrap().iter().any(|r| r[6] == 0x22));
        pad.close_and_join(false);
    }

    #[test]
    fn replay_memory_restores_triggers_lightbar_and_pause_state_on_reprobe() {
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

        let mut mem = TriggerMemory::default();
        mem.record(0x0C, 0x02, 0x06, &[3; 10], &[4; 10]);
        pad.replay_memory(mem, Some([0x12, 0x34, 0x56]), false);
        wait_for(|| {
            written
                .lock()
                .unwrap()
                .iter()
                .any(|r| r[11] == 0x06 && r[22] == 0x02 && r[45..48] == [0x12, 0x34, 0x56])
        });
        pad.close_and_join(false);
    }
}
