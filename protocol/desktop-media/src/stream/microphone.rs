//! Desktop microphone capture, DSP/echo-cancellation integration, and Opus encoding.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use sdl3_sys::everything::*;

use super::mic_channels::{self, ChannelPlan};
use super::mic_dsp::{Choice, MicDsp};
use super::pipeline::{Notice, Shared};
use crate::config::MicEcho;
use crate::strings::tr;

unsafe extern "C" {
    fn opus_encoder_create(
        rate: i32,
        channels: i32,
        application: i32,
        error: *mut i32,
    ) -> *mut c_void;
    fn opus_encoder_destroy(encoder: *mut c_void);
    fn opus_encoder_ctl(encoder: *mut c_void, request: i32, ...) -> i32;
    fn opus_encode_float(
        encoder: *mut c_void,
        pcm: *const f32,
        samples: i32,
        data: *mut u8,
        length: i32,
    ) -> i32;
}

struct Encoder(NonNull<c_void>);

// SAFETY: an Opus encoder is plain memory, used by one thread at a time.
unsafe impl Send for Encoder {}

/// The microphone's encoder settings, Android's (`android_microphone.c`): speech at 64 kb/s with
/// in-band FEC for 10 % loss, so the PC recovers a lost packet from the next one (issue 56).
const BITRATE: i32 = 64_000;
const PACKET_LOSS_PERCENT: i32 = 10;
const OPUS_SET_BITRATE: i32 = 4002;
const OPUS_SET_INBAND_FEC: i32 = 4012;
const OPUS_SET_PACKET_LOSS_PERC: i32 = 4014;
const OPUS_SET_SIGNAL: i32 = 4024;
const OPUS_SIGNAL_VOICE: i32 = 3001;

/// Fixed-size encoded Opus microphone packet (up to RFC 6716 max 1275 bytes), avoiding
/// per-frame heap allocations on the real-time capture callback threads.
#[derive(Clone, Copy)]
pub struct EncodedPacket {
    bytes: [u8; 1275],
    len: usize,
}

impl std::ops::Deref for EncodedPacket {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl AsRef<[u8]> for EncodedPacket {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl Encoder {
    /// A mono VoIP encoder taking 10 ms frames at `rate` (48 kHz from SDL, 16 kHz from Windows'
    /// echo canceller); the PC's decoder runs at 48 kHz whatever rate the packets were made at.
    fn new(rate: i32) -> Result<Self, String> {
        let mut error = 0;
        // SAFETY: `&mut error` is a valid writable out-pointer for the duration of the FFI call.
        let raw = unsafe { opus_encoder_create(rate, 1, 2048, &mut error) };
        let encoder = NonNull::new(raw)
            .map(Self)
            .ok_or_else(|| format!("Microphone encoder failed ({error})."))?;
        for (request, value) in [
            (OPUS_SET_BITRATE, BITRATE),
            (OPUS_SET_SIGNAL, OPUS_SIGNAL_VOICE),
            (OPUS_SET_INBAND_FEC, 1),
            (OPUS_SET_PACKET_LOSS_PERC, PACKET_LOSS_PERCENT),
        ] {
            // SAFETY: `encoder.0` is a live `OpusEncoder` and every `OPUS_SET_*` request takes a
            // single `i32` (`opus_int32`) variadic argument matching libopus's ABI.
            let result = unsafe { opus_encoder_ctl(encoder.0.as_ptr(), request, value) };
            if result != 0 {
                return Err(format!(
                    "Microphone encoder setting {request} failed ({result})."
                ));
            }
        }
        Ok(encoder)
    }

    fn encode(&mut self, samples: &[f32]) -> Result<EncodedPacket, String> {
        let mut bytes = [0u8; 1275];
        // SAFETY: `self.0` is a live mono `OpusEncoder`; `samples` and `bytes` are valid buffers
        // for their passed lengths.
        let length = unsafe {
            opus_encode_float(
                self.0.as_ptr(),
                samples.as_ptr(),
                samples.len() as i32,
                bytes.as_mut_ptr(),
                bytes.len() as i32,
            )
        };
        if length < 0 {
            return Err(format!("Microphone encoding failed ({length})."));
        }
        let len = (length as usize).min(bytes.len());
        Ok(EncodedPacket { bytes, len })
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: `self.0` was allocated by `opus_encoder_create` and is freed once on drop.
        unsafe { opus_encoder_destroy(self.0.as_ptr()) };
    }
}

struct Capture {
    encoder: Encoder,
    sender: SyncSender<EncodedPacket>,
    shared: Arc<Shared>,
    failed: bool,
    /// Noise suppression and automatic gain, when either is on (`mic_dsp`).
    dsp: Option<MicDsp>,
    /// "Microphone gain" in percent ([`apply_gain`]).
    gain: u32,
    /// Captured input channel count and selection plan (pre-allocated buffer for multi-input mics).
    input_channels: usize,
    channel_plan: ChannelPlan,
    interleaved: Vec<f32>,
}

/// "Microphone gain" at its default: the samples go to Opus as recorded.
const UNITY_GAIN: u32 = 100;

/// Scales recorded samples by "Microphone gain" (`percent`) before Opus, held to full scale so a
/// raised gain clips instead of wrapping. At 100 % it does nothing.
fn apply_gain(samples: &mut [f32], percent: u32) {
    if percent == UNITY_GAIN {
        return;
    }
    let gain = percent as f32 / UNITY_GAIN as f32;
    for sample in samples {
        *sample = (*sample * gain).clamp(-1.0, 1.0);
    }
}

/// A recorded 10 ms frame on its way to Opus: noise suppression and automatic gain first (after
/// the system's echo cancellation, which comes before SDL hands the frame over), then
/// "Microphone gain", last as on Android, where the system's effects run before Nightjar's gain.
fn clean(samples: &mut [f32], dsp: Option<&mut MicDsp>, gain: u32) -> Result<(), String> {
    if let Some(dsp) = dsp {
        dsp.process(samples)?;
    }
    apply_gain(samples, gain);
    Ok(())
}

unsafe extern "C" fn record(userdata: *mut c_void, stream: *mut SDL_AudioStream, _: i32, _: i32) {
    // SAFETY: SDL serializes callbacks and DestroyAudioStream waits for the current one.
    let capture = unsafe { &mut *userdata.cast::<Capture>() };
    if capture.failed {
        return;
    }
    let mut samples = [0f32; 480];
    let channels = capture.input_channels.max(1);
    let bytes = (480 * channels * std::mem::size_of::<f32>()) as i32;
    let fast_mono = channels == 1 && matches!(capture.channel_plan, ChannelPlan::Single(0));
    // SAFETY: `stream` is the live SDL audio stream passed to this callback.
    while unsafe { SDL_GetAudioStreamAvailable(stream) } >= bytes {
        let read_result = if fast_mono {
            // SAFETY: `stream` is live and `samples` is a writable buffer of `bytes` bytes.
            unsafe { SDL_GetAudioStreamData(stream, samples.as_mut_ptr().cast(), bytes) }
        } else {
            let needed = 480 * channels;
            if capture.interleaved.len() != needed {
                capture.interleaved.resize(needed, 0.0);
            }
            // SAFETY: `stream` is live and `capture.interleaved` holds `needed` f32 values.
            unsafe {
                SDL_GetAudioStreamData(stream, capture.interleaved.as_mut_ptr().cast(), bytes)
            }
        };
        let result = if read_result != bytes {
            Err(format!(
                "Microphone capture failed: {}",
                crate::sdl::error()
            ))
        } else {
            if !fast_mono {
                mic_channels::extract_mono(
                    &capture.interleaved,
                    channels,
                    &capture.channel_plan,
                    &mut samples,
                );
            }
            clean(&mut samples, capture.dsp.as_mut(), capture.gain)
                .and_then(|()| capture.encoder.encode(&samples))
        };
        match result {
            Ok(packet) => {
                if capture.sender.try_send(packet).is_ok() {
                    capture.shared.wake();
                }
            }
            Err(error) => {
                capture.failed = true;
                capture.shared.notify(Notice::MicrophoneFailed(error));
                break;
            }
        }
    }
}

/// Where the microphone's audio comes from (`plan`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The default recording device as it is.
    Default,
    /// Windows' Voice Capture DSP: the default microphone with the default speakers' sound taken
    /// out (`voice_capture`).
    VoiceCapture,
    /// The recording device at this index, which PipeWire's or PulseAudio's echo-cancel module
    /// made: the default microphone with the default output's sound taken out.
    EchoCanceller(usize),
}

/// Whether a recording device is an echo-cancel module's source: PipeWire's is "Echo-Cancel
/// Source", PulseAudio's "… (echo cancelled with …)".
fn is_echo_cancel_source(name: &str) -> bool {
    let name = name.to_lowercase();
    ["echo-cancel", "echo cancel"]
        .iter()
        .any(|mark| name.contains(mark))
}

/// The capture for `echo_wanted` (`MicEcho::wanted`): Windows' echo canceller there, elsewhere an
/// echo-cancel source among the `recording` devices, else the default device without one (the
/// caller says so in the log).
pub fn plan(echo_wanted: bool, windows: bool, recording: &[String]) -> Source {
    if !echo_wanted {
        Source::Default
    } else if windows {
        Source::VoiceCapture
    } else {
        recording
            .iter()
            .position(|name| is_echo_cancel_source(name))
            .map_or(Source::Default, Source::EchoCanceller)
    }
}

/// SDL's recording devices and their names.
fn recording_devices() -> Vec<(SDL_AudioDeviceID, String)> {
    let mut count = 0;
    // SAFETY: SDL returns an array of `count` ids or null; it is freed below.
    unsafe {
        let ids = SDL_GetAudioRecordingDevices(&mut count);
        if ids.is_null() {
            return Vec::new();
        }
        let devices = std::slice::from_raw_parts(ids, count.max(0) as usize)
            .iter()
            .map(|&id| {
                let name = SDL_GetAudioDeviceName(id);
                (
                    id,
                    if name.is_null() {
                        String::new()
                    } else {
                        std::ffi::CStr::from_ptr(name)
                            .to_string_lossy()
                            .into_owned()
                    },
                )
            })
            .collect();
        SDL_free(ids.cast());
        devices
    }
}

/// The System Settings pane for the microphone TCC grant, opened from the denial toast path.
#[cfg(any(target_os = "macos", test))]
pub(crate) const MACOS_MICROPHONE_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// The actionable denial text shared by the pre-open gate, async TCC poll failure, and an SDL
/// open failure under a denied TCC status.
#[cfg(any(target_os = "macos", test))]
fn macos_microphone_denied(reason: &str) -> String {
    crate::strings::trf(
        "Microphone blocked by macOS: allow Nightjar in System Settings › Privacy & Security › Microphone, then turn the microphone on again. ({reason})",
        &[&reason],
    )
}

/// Token-guarded main-loop wake slot shared between an asynchronous macOS TCC prompt and the
/// active [`Microphone`]. Holds only a `Waker` (never `Microphone` or `Shared` pointers):
/// cancelling a token on drop clears only its own registration so a late TCC completion callback
/// after mute or stream teardown cannot wake or touch a closed microphone.
#[cfg(any(target_os = "macos", test))]
pub(super) struct PendingWakeSlot {
    next_token: std::sync::atomic::AtomicU64,
    slot: std::sync::Mutex<Option<(u64, crate::hosts::Waker)>>,
}

#[cfg(any(target_os = "macos", test))]
impl PendingWakeSlot {
    pub(super) const fn new() -> Self {
        Self {
            next_token: std::sync::atomic::AtomicU64::new(1),
            slot: std::sync::Mutex::new(None),
        }
    }

    pub(super) fn register(&self, waker: crate::hosts::Waker) -> u64 {
        let token = self.next_token.fetch_add(1, Ordering::Relaxed);
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some((token, waker));
        token
    }

    pub(super) fn cancel(&self, token: u64) {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|(active, _)| *active == token) {
            *slot = None;
        }
    }

    pub(super) fn fire(&self) {
        let waker = self
            .slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .map(|(_, waker)| waker);
        if let Some(waker) = waker {
            waker();
        }
    }
}

/// Cross-platform mirror of macOS `AVAuthorizationStatus` for microphone capture so the
/// non-blocking TCC opening/polling state machine compiles and is unit-tested on every OS.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MacosPermissionStatus {
    NotDetermined,
    Restricted,
    Denied,
    Authorized,
}

#[cfg(target_os = "macos")]
impl From<super::macos_activity::MicrophoneAccess> for MacosPermissionStatus {
    fn from(access: super::macos_activity::MicrophoneAccess) -> Self {
        match access {
            super::macos_activity::MicrophoneAccess::NotDetermined => Self::NotDetermined,
            super::macos_activity::MicrophoneAccess::Restricted => Self::Restricted,
            super::macos_activity::MicrophoneAccess::Denied => Self::Denied,
            super::macos_activity::MicrophoneAccess::Authorized => Self::Authorized,
        }
    }
}

/// Action produced by [`MacosPermission::begin`] or [`MacosPermission::poll`].
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PermissionStep {
    /// Async TCC prompt is still awaiting the user's answer; do not open SDL audio yet.
    Pending,
    /// Permission is granted; open SDL audio capture now.
    OpenNow,
    /// Already open or already terminal-blocked; nothing more to do on poll.
    Idle,
    /// Permission is denied or restricted; open Settings and surface the denial error.
    Blocked(&'static str),
}

/// Non-blocking macOS microphone TCC state machine, matching Windows' `Voice::Opening` pattern
/// so `Microphone::open` never blocks the AppKit/SDL main thread and never treats
/// `NotDetermined` as granted.
#[cfg(any(target_os = "macos", test))]
enum MacosPermission<W> {
    Ready,
    Pending(W),
    Blocked,
}

#[cfg(any(target_os = "macos", test))]
impl<W> MacosPermission<W> {
    fn is_pending(&self) -> bool {
        matches!(self, Self::Pending(_))
    }

    fn begin(
        check: impl FnOnce() -> MacosPermissionStatus,
        request: impl FnOnce() -> (MacosPermissionStatus, Option<W>),
    ) -> (Self, PermissionStep) {
        match check() {
            MacosPermissionStatus::Authorized => (Self::Ready, PermissionStep::OpenNow),
            MacosPermissionStatus::Denied => (
                Self::Blocked,
                PermissionStep::Blocked("macOS denied microphone access"),
            ),
            MacosPermissionStatus::Restricted => (
                Self::Blocked,
                PermissionStep::Blocked("macOS restricted microphone access"),
            ),
            MacosPermissionStatus::NotDetermined => {
                let (after, wait) = request();
                match after {
                    MacosPermissionStatus::Authorized => (Self::Ready, PermissionStep::OpenNow),
                    MacosPermissionStatus::Denied => (
                        Self::Blocked,
                        PermissionStep::Blocked("macOS denied microphone access"),
                    ),
                    MacosPermissionStatus::Restricted => (
                        Self::Blocked,
                        PermissionStep::Blocked("macOS restricted microphone access"),
                    ),
                    MacosPermissionStatus::NotDetermined => match wait {
                        Some(wait) => (Self::Pending(wait), PermissionStep::Pending),
                        None => (
                            Self::Blocked,
                            PermissionStep::Blocked(
                                "macOS microphone permission could not be requested",
                            ),
                        ),
                    },
                }
            }
        }
    }

    fn poll(&mut self, check: impl FnOnce() -> MacosPermissionStatus) -> PermissionStep {
        if !matches!(self, Self::Pending(_)) {
            return PermissionStep::Idle;
        }
        match check() {
            MacosPermissionStatus::NotDetermined => PermissionStep::Pending,
            MacosPermissionStatus::Authorized => {
                *self = Self::Ready;
                PermissionStep::OpenNow
            }
            MacosPermissionStatus::Denied => {
                *self = Self::Blocked;
                PermissionStep::Blocked("macOS denied microphone access")
            }
            MacosPermissionStatus::Restricted => {
                *self = Self::Blocked;
                PermissionStep::Blocked("macOS restricted microphone access")
            }
        }
    }
}

/// Applies one step of [`MacosPermission`]: opens SDL capture only on `OpenNow`, stays quiet
/// while `Pending`/`Idle`, and on `Blocked` best-effort opens the Microphone pane in System
/// Settings and returns the actionable denial message.
#[cfg(any(target_os = "macos", test))]
fn apply_permission_step(
    step: PermissionStep,
    open_stream: impl FnOnce() -> Result<(), String>,
    open_settings: impl FnOnce(&str),
) -> Result<(), String> {
    match step {
        PermissionStep::Pending | PermissionStep::Idle => Ok(()),
        PermissionStep::OpenNow => open_stream(),
        PermissionStep::Blocked(reason) => {
            eprintln!("nightjar: microphone blocked by macOS TCC ({reason})");
            open_settings(MACOS_MICROPHONE_SETTINGS_URL);
            Err(macos_microphone_denied(reason))
        }
    }
}

/// Unique non-empty recording device names in SDL's order for the settings picker.
pub fn recording_device_names() -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    recording_devices()
        .into_iter()
        .map(|(_, name)| name)
        .filter(|name| !name.is_empty() && seen.insert(name.clone()))
        .collect()
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn nj_macos_input_device_id(name_utf8: *const std::ffi::c_char) -> u32;
    fn nj_macos_input_channel_count(device_id: u32) -> u32;
    fn nj_macos_input_device_name(
        device_id: u32,
        name_buf: *mut std::ffi::c_char,
        name_buf_len: usize,
    ) -> bool;
    fn nj_macos_input_channel_info(
        device_id: u32,
        index_1based: u32,
        name_buf: *mut std::ffi::c_char,
        name_buf_len: usize,
        out_label: *mut u32,
    ) -> bool;
}

/// CoreAudio input channels for `device_name` (empty = OS default input) on macOS; empty elsewhere.
#[cfg(target_os = "macos")]
pub fn recording_device_channels(device_name: &str) -> Vec<mic_channels::InputChannel> {
    let trimmed = device_name.trim();
    let c_name = if trimmed.is_empty() {
        None
    } else {
        std::ffi::CString::new(trimmed).ok()
    };
    let device_ptr = c_name
        .as_ref()
        .map_or(std::ptr::null(), |name| name.as_ptr());
    // SAFETY: CoreAudio bridge reads optional NUL-terminated UTF-8 name and writes into valid buffers.
    unsafe {
        let id = nj_macos_input_device_id(device_ptr);
        if id == 0 {
            return Vec::new();
        }
        let mut dev_buf = [0u8; 256];
        let resolved_name = if nj_macos_input_device_name(
            id,
            dev_buf.as_mut_ptr().cast(),
            dev_buf.len(),
        ) {
            std::ffi::CStr::from_ptr(dev_buf.as_ptr().cast())
                .to_string_lossy()
                .into_owned()
        } else {
            trimmed.to_owned()
        };
        let count = nj_macos_input_channel_count(id);
        let mut raw = Vec::with_capacity(count as usize);
        for index in 1..=count {
            let mut ch_buf = [0u8; 256];
            let mut label = 0u32;
            if nj_macos_input_channel_info(
                id,
                index,
                ch_buf.as_mut_ptr().cast(),
                ch_buf.len(),
                &mut label,
            ) {
                let name = std::ffi::CStr::from_ptr(ch_buf.as_ptr().cast())
                    .to_string_lossy()
                    .into_owned();
                raw.push(mic_channels::RawChannel { index, name, label });
            }
        }
        mic_channels::classify_channels(&resolved_name, raw)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn recording_device_channels(_device_name: &str) -> Vec<mic_channels::InputChannel> {
    Vec::new()
}

/// Matches a saved recording device name against `devices`.
pub fn resolve_recording_device(
    wanted: &str,
    devices: &[(SDL_AudioDeviceID, String)],
) -> Option<SDL_AudioDeviceID> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return None;
    }
    devices
        .iter()
        .find(|(_, name)| name == wanted)
        .map(|(id, _)| *id)
}

/// Whether recording from the chosen device `chosen` loses the echo cancellation `echo` asks
/// for: a named device is recorded as-is (Windows' Voice Capture DSP and Linux's echo-cancel
/// module are bypassed), unless the chosen device is itself an echo-cancel source. Never silent:
/// the caller says so with [`without_echo_cancellation`].
fn named_device_loses_echo(chosen: &str, echo: MicEcho) -> bool {
    let chosen = chosen.trim();
    !chosen.is_empty() && echo.wanted(false) && !is_echo_cancel_source(chosen)
}

/// Says, once a stream, that the microphone is sent without the echo cancellation that was asked
/// for: a toast, besides the log line.
fn without_echo_cancellation(shared: &Shared, text: String) {
    if !shared.echo_cancel_noted.swap(true, Ordering::Relaxed) {
        shared.notify(Notice::EchoCancelOff(text));
    }
}

/// The echo cancellation a microphone runs with: none for Microphone only, where nothing plays on
/// this device to echo (Windows' canceller would only add a way to fail), else the setting.
pub fn echo_for(mic_only: bool, setting: MicEcho) -> MicEcho {
    if mic_only { MicEcho::Off } else { setting }
}

/// The echo canceller failed while running: `poll` reopens the plain microphone. A microphone
/// already gone has nothing to reopen.
#[cfg_attr(not(windows), allow(dead_code))]
fn canceller_failed(fail: &std::sync::mpsc::Sender<String>, shared: &Shared, error: String) {
    if fail.send(error).is_ok() {
        shared.wake();
    }
}

/// How long the background Windows microphone opener (`nightjar-mic-open`) waits for a retiring
/// `nightjar-voice-capture` thread to release `CLSID_CWMAUDIOAEC` and `IMMNotificationClient`
/// before falling back to plain SDL capture. Never waited on the main UI thread (nightjar#376).
#[cfg(any(windows, test))]
const VOICE_RETIRE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Lightweight completion signal used so `VoiceCapture::drop` never blocks the main UI thread on
/// `thread.join()` while a background `nightjar-mic-open` thread can still wait (bounded) for the
/// previous capture thread's COM teardown before opening a new DSP (nightjar#376).
#[cfg(any(windows, test))]
#[derive(Clone)]
pub(super) struct CompletionSignal(Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);

#[cfg(any(windows, test))]
impl CompletionSignal {
    pub(super) fn new() -> Self {
        Self(Arc::new((
            std::sync::Mutex::new(false),
            std::sync::Condvar::new(),
        )))
    }

    pub(super) fn finish(&self) {
        let mut done = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        *done = true;
        self.0.1.notify_all();
    }

    pub(super) fn is_finished(&self) -> bool {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn wait_timeout(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut done = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        while !*done {
            let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
                return false;
            };
            if remaining.is_zero() {
                return false;
            }
            let (guard, result) = self
                .0
                .1
                .wait_timeout(done, remaining)
                .unwrap_or_else(|e| e.into_inner());
            done = guard;
            if result.timed_out() && !*done {
                return false;
            }
        }
        true
    }
}

/// RAII guard that fires [`CompletionSignal::finish`] on drop (even on early return or panic),
/// declared first in the worker thread so it runs after COM objects and watchers drop.
#[cfg(any(windows, test))]
pub(super) struct CompletionGuard(CompletionSignal);

#[cfg(any(windows, test))]
impl CompletionGuard {
    pub(super) fn new(signal: CompletionSignal) -> Self {
        Self(signal)
    }
}

#[cfg(any(windows, test))]
impl Drop for CompletionGuard {
    fn drop(&mut self) {
        self.0.finish();
    }
}

/// Tracks the most recent retiring `VoiceCapture` thread so `VoiceCapture::drop` stays
/// non-blocking on the main thread while `nightjar-mic-open` serializes COM teardown off-thread.
#[cfg(any(windows, test))]
struct RetireSlot(std::sync::Mutex<Option<CompletionSignal>>);

#[cfg(any(windows, test))]
impl RetireSlot {
    const fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    fn register(&self, signal: CompletionSignal) {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(signal);
    }

    fn wait_previous(&self, timeout: std::time::Duration) -> bool {
        let pending = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(signal) = pending else {
            return true;
        };
        let finished = signal.wait_timeout(timeout);
        if finished {
            let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if slot
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(&cur.0, &signal.0))
            {
                *slot = None;
            }
        }
        finished
    }
}

#[cfg(windows)]
static VOICE_RETIRE: RetireSlot = RetireSlot::new();

/// Records an unfinished `nightjar-voice-capture` thread from `VoiceCapture::drop` without
/// blocking the caller (main UI) thread.
#[cfg(windows)]
pub(super) fn note_voice_retiring(signal: CompletionSignal) {
    VOICE_RETIRE.register(signal);
}

/// Consumes `reopen_requested` only when no asynchronous microphone open is currently in flight,
/// so rapid multi-event audio hotplug bursts coalesce into a single reopen after the active open
/// settles instead of spawning overlapping opener threads (nightjar#376).
fn take_reopen_when_ready(opening: bool, reopen_requested: &std::sync::atomic::AtomicBool) -> bool {
    if opening {
        return false;
    }
    reopen_requested.swap(false, Ordering::AcqRel)
}

/// Windows: what opening the echo canceller came to, on its own thread.
#[cfg(windows)]
enum Opened {
    /// Running, with what says why if it fails later.
    Voice(super::voice_capture::VoiceCapture, Receiver<String>),
    /// The plain microphone instead: echo cancellation not wanted (headphones), or, with the
    /// reason, it could not run.
    Plain(Option<String>),
}

#[cfg(windows)]
enum Voice {
    None,
    /// Asking Windows about the speakers and opening the DSP take a moment; this answers.
    Opening(Receiver<Opened>),
    /// Runs until dropped, or until it fails while running: `failed` then says why and
    /// [`Microphone::poll`] goes on with the plain microphone.
    Running {
        _capture: super::voice_capture::VoiceCapture,
        failed: Receiver<String>,
    },
}

pub struct Microphone {
    stream: Option<NonNull<SDL_AudioStream>>,
    _capture: Option<Box<Capture>>,
    #[cfg(windows)]
    voice: Voice,
    #[cfg(windows)]
    _default_watch: Option<super::voice_capture::DefaultAudioWatch>,
    #[cfg(target_os = "macos")]
    permission: MacosPermission<super::macos_activity::MicrophoneAccessWait>,
    shared: Arc<Shared>,
    sender: SyncSender<EncodedPacket>,
    pub packets: Receiver<EncodedPacket>,
    /// "Microphone gain" in percent, for whichever capture runs.
    gain: u32,
    /// Noise suppression and automatic gain, for whichever capture runs: sonora's on SDL's
    /// frames, the Voice Capture DSP's own with Windows' echo cancellation.
    cleanup: Choice,
    /// Echo cancellation mode and chosen device name/channel, used to decide whether hotplug should reopen.
    echo: MicEcho,
    input_device: String,
    input_channel: u32,
    /// Set by `IMMNotificationClient` or SDL audio hotplug events when capture should reopen.
    reopen_requested: Arc<std::sync::atomic::AtomicBool>,
}

/// Whether an audio device / route change should reopen the active microphone capture stream.
/// On iOS, `AVAudioSession` route changes, interruption recovery, and media-services resets leave
/// SDL's CoreAudio recording stream stopped or stale without detaching it, so every route change
/// reopens recording regardless of `echo` mode (including `MicEcho::Off` / Microphone-only mode).
fn should_reopen_on_device_change(
    ios: bool,
    detached: bool,
    input_device: &str,
    input_channel: u32,
    echo: MicEcho,
) -> bool {
    ios || detached || !input_device.is_empty() || input_channel > 0 || echo != MicEcho::Off
}

impl Microphone {
    fn new(
        shared: Arc<Shared>,
        gain: u32,
        cleanup: Choice,
        echo: MicEcho,
        input_device: &str,
        input_channel: u32,
    ) -> Self {
        let (sender, packets) = sync_channel(4);
        Self {
            stream: None,
            _capture: None,
            #[cfg(windows)]
            voice: Voice::None,
            #[cfg(windows)]
            _default_watch: None,
            #[cfg(target_os = "macos")]
            permission: MacosPermission::Ready,
            shared,
            sender,
            packets,
            gain,
            cleanup,
            echo,
            input_device: input_device.trim().to_owned(),
            input_channel,
            reopen_requested: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Marks the microphone for reopen after an SDL audio hotplug event when it uses a named
    /// device, an explicit input channel, `MicEcho::Auto`/AEC, or its active SDL stream became detached.
    pub fn note_audio_devices_changed(&mut self) {
        #[cfg(target_os = "macos")]
        if self.permission.is_pending() {
            return;
        }
        let detached = self.stream.is_some_and(|s| {
            // SAFETY: `s` is a live SDL audio stream owned by `self`.
            unsafe { SDL_GetAudioStreamDevice(s.as_ptr()).0 == 0 }
        });
        if should_reopen_on_device_change(
            cfg!(target_os = "ios"),
            detached,
            &self.input_device,
            self.input_channel,
            self.echo,
        ) {
            self.reopen_requested.store(true, Ordering::Release);
        }
    }

    /// Returns whether audio endpoint hotplug asked to reopen this microphone.
    pub fn take_reopen_requested(&self) -> bool {
        #[cfg(windows)]
        let opening = matches!(self.voice, Voice::Opening(_));
        #[cfg(not(windows))]
        let opening = false;
        take_reopen_when_ready(opening, &self.reopen_requested)
    }

    /// Opens the microphone with echo cancellation as `echo` asks, where this system has it. On
    /// Windows the echo canceller opens on a thread of its own, and on macOS a `NotDetermined`
    /// TCC permission prompt runs asynchronously, so the caller (the main/render thread) never
    /// blocks waiting on it: [`Self::poll`] takes the answer. `gain` is "Microphone gain" in
    /// percent; `cleanup` is Noise suppression and Automatic gain.
    pub fn open(
        shared: Arc<Shared>,
        echo: MicEcho,
        gain: u32,
        cleanup: Choice,
        input_device: &str,
        input_channel: u32,
    ) -> Result<Self, String> {
        let chosen = input_device.trim();
        #[cfg(target_os = "macos")]
        {
            // macOS TCC choke point: every microphone open checks AVFoundation without blocking
            // the AppKit/SDL main thread. While a TCC prompt is pending, keep `Microphone` in
            // `MacosPermission::Pending` and open SDL capture from `Microphone::poll` once granted.
            let mut microphone = Self::new(shared, gain, cleanup, echo, chosen, input_channel);
            let waker = microphone.shared.waker();
            let (permission, step) = MacosPermission::begin(
                || super::macos_activity::microphone_access().into(),
                || {
                    let (status, wait) =
                        super::macos_activity::request_microphone_access_async(waker);
                    (status.into(), wait)
                },
            );
            microphone.permission = permission;
            apply_permission_step(
                step,
                || microphone.open_sdl_capture(),
                |url| {
                    let _ = crate::sdl::open_url(url);
                },
            )?;
            Ok(microphone)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut microphone = Self::new(shared, gain, cleanup, echo, chosen, input_channel);
            if microphone.try_open_named_device()? {
                return Ok(microphone);
            }
            #[cfg(windows)]
            if echo != MicEcho::Off {
                return Self::open_voice(
                    microphone.shared.clone(),
                    echo,
                    gain,
                    cleanup,
                    chosen,
                    input_channel,
                );
            }
            microphone.open_default_sdl_capture()?;
            Ok(microphone)
        }
    }

    /// Opens `self.input_device` when configured and present; returns `Ok(false)` to fall back
    /// to the system default microphone.
    fn try_open_named_device(&mut self) -> Result<bool, String> {
        if self.input_device.is_empty() {
            return Ok(false);
        }
        let devices = recording_devices();
        if let Some(id) = resolve_recording_device(&self.input_device, &devices) {
            eprintln!(
                "nightjar: the microphone records from chosen device {:?}",
                self.input_device
            );
            self.start_sdl(id)?;
            if named_device_loses_echo(&self.input_device, self.echo) {
                eprintln!(
                    "nightjar: the microphone records from chosen device {:?} as-is: no echo cancellation on a named device",
                    self.input_device
                );
                without_echo_cancellation(&self.shared, tr("No echo cancellation: a chosen microphone device is recorded as-is. Choose the system default microphone to have echo cancellation where this system offers it.").to_owned());
            }
            return Ok(true);
        }
        eprintln!(
            "nightjar: microphone {:?} not found; falling back to system default",
            self.input_device
        );
        Ok(false)
    }

    /// Opens the chosen recording device or system default through SDL (used on macOS once TCC
    /// authorization is granted, either immediately in `open` or asynchronously in `poll`).
    #[cfg(target_os = "macos")]
    fn open_sdl_capture(&mut self) -> Result<(), String> {
        if self.try_open_named_device()? {
            return Ok(());
        }
        self.open_default_sdl_capture()
    }

    fn open_default_sdl_capture(&mut self) -> Result<(), String> {
        let wanted = cfg!(target_os = "linux") && self.echo.wanted(false);
        let devices = if wanted {
            recording_devices()
        } else {
            Vec::new()
        };
        let names: Vec<String> = devices.iter().map(|(_, name)| name.clone()).collect();
        match plan(wanted, false, &names) {
            Source::EchoCanceller(index) => {
                let (id, name) = &devices[index];
                eprintln!("nightjar: the microphone records from {name:?}, the echo-cancel source");
                self.start_sdl(*id)?;
                return Ok(());
            }
            Source::Default if wanted => {
                eprintln!(
                    "nightjar: the microphone is sent without echo cancellation: no echo-cancel source (PipeWire's libpipewire-module-echo-cancel or PulseAudio's module-echo-cancel)"
                );
                without_echo_cancellation(&self.shared, tr("No echo cancellation: this system has no echo-cancel source. Load PipeWire’s or PulseAudio’s echo-cancel module to have one.").to_owned());
            }
            Source::Default if self.echo.wanted(false) => {
                // No system echo canceller on this platform (macOS): the default microphone is
                // recorded as-is, and that is said, never silent (Android's AEC3 has no desktop
                // equivalent here yet: it needs the playout as its reference).
                eprintln!(
                    "nightjar: the microphone is sent without echo cancellation: this platform has no system echo canceller for the default microphone"
                );
                without_echo_cancellation(&self.shared, tr("No echo cancellation: the default microphone is recorded as-is on this system.").to_owned());
            }
            Source::Default | Source::VoiceCapture => {}
        }
        self.start_sdl(SDL_AUDIO_DEVICE_DEFAULT_RECORDING)
    }

    /// Takes the answer of an asynchronous open (Windows' echo canceller or macOS's microphone
    /// TCC prompt): capture runs from now on, or an error ends the microphone. Call before
    /// reading `packets`.
    pub fn poll(&mut self) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            let step = self
                .permission
                .poll(|| super::macos_activity::microphone_access().into());
            apply_permission_step(
                step,
                || self.open_sdl_capture(),
                |url| {
                    let _ = crate::sdl::open_url(url);
                },
            )?;
        }
        #[cfg(windows)]
        if let Voice::Opening(answer) = &self.voice {
            match answer.try_recv() {
                Ok(Opened::Voice(voice, failed)) => {
                    if self.reopen_requested.load(Ordering::Acquire) {
                        // Another audio device change arrived while this capture was opening:
                        // retire it non-blockingly and let `route_microphones` perform one clean
                        // reopen against the settled default devices.
                        self.voice = Voice::None;
                        drop(voice);
                        self.shared.wake();
                    } else {
                        self.voice = Voice::Running {
                            _capture: voice,
                            failed,
                        };
                    }
                }
                Ok(Opened::Plain(why)) => {
                    self.voice = Voice::None;
                    if self.reopen_requested.load(Ordering::Acquire) {
                        self.shared.wake();
                    } else {
                        if let Some(why) = why {
                            without_echo_cancellation(
                                &self.shared,
                                crate::strings::trf(
                                    "Echo cancellation could not start: {}. The microphone is sent without it.",
                                    &[&why],
                                ),
                            );
                        } else if self.echo == MicEcho::Auto && self._default_watch.is_none() {
                            self._default_watch = super::voice_capture::DefaultAudioWatch::start(
                                self.reopen_requested.clone(),
                                self.shared.waker(),
                            );
                        }
                        self.start_sdl(SDL_AUDIO_DEVICE_DEFAULT_RECORDING)?;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.voice = Voice::None;
                    return Err(
                        "The microphone's echo cancellation ended before it started.".into(),
                    );
                }
            }
        }
        #[cfg(windows)]
        if let Voice::Running { failed, .. } = &self.voice
            && let Ok(error) = failed.try_recv()
        {
            // Windows' canceller can fail long after it opened (0x87CC000A): the plain
            // microphone goes on, and the toast says the echo cancellation is gone.
            eprintln!(
                "nightjar: Windows' echo cancellation stopped ({error}); the microphone is sent without it"
            );
            self.voice = Voice::None;
            self.shared
                .notify(Notice::EchoCancelOff(crate::strings::trf(
                    "Echo cancellation stopped: {}. The microphone is sent without it.",
                    &[&error],
                )));
            self.start_sdl(SDL_AUDIO_DEVICE_DEFAULT_RECORDING)?;
        }
        Ok(())
    }

    #[cfg(windows)]
    fn open_voice(
        shared: Arc<Shared>,
        echo: MicEcho,
        gain: u32,
        cleanup: Choice,
        chosen: &str,
        input_channel: u32,
    ) -> Result<Self, String> {
        let mut microphone = Self::new(shared.clone(), gain, cleanup, echo, chosen, input_channel);
        let (answer, opening) = std::sync::mpsc::channel();
        let sender = microphone.sender.clone();
        let reopen_requested = microphone.reopen_requested.clone();
        let spawned = std::thread::Builder::new().name("nightjar-mic-open".into()).spawn(move || {
            let wanted = echo.wanted(echo == MicEcho::Auto && super::voice_capture::private_output());
            let opened = if plan(wanted, true, &[]) == Source::VoiceCapture {
                if !VOICE_RETIRE.wait_previous(VOICE_RETIRE_TIMEOUT) {
                    let error = format!(
                        "the previous echo canceller did not close within {} s",
                        VOICE_RETIRE_TIMEOUT.as_secs()
                    );
                    eprintln!("nightjar: Windows' echo cancellation cannot reopen ({error}); the microphone is sent without it");
                    Opened::Plain(Some(error))
                } else {
                    match Self::start_voice(shared.clone(), sender, gain, cleanup, reopen_requested) {
                        Ok((voice, failed)) => Opened::Voice(voice, failed),
                        Err(error) => {
                            eprintln!("nightjar: Windows' echo cancellation cannot run ({error}); the microphone is sent without it");
                            Opened::Plain(Some(error))
                        }
                    }
                }
            } else {
                Opened::Plain(None)
            };
            // A microphone turned off meanwhile is gone: its capture stops with this answer.
            if answer.send(opened).is_ok() {
                shared.wake();
            }
        });
        match spawned {
            Ok(_) => microphone.voice = Voice::Opening(opening),
            Err(error) => {
                eprintln!(
                    "nightjar: Windows' echo cancellation cannot start a thread ({error}); the microphone is sent without it"
                );
                without_echo_cancellation(
                    &microphone.shared,
                    crate::strings::trf(
                        "Echo cancellation could not start: {}. The microphone is sent without it.",
                        &[&error],
                    ),
                );
                microphone.start_sdl(SDL_AUDIO_DEVICE_DEFAULT_RECORDING)?;
            }
        }
        Ok(microphone)
    }

    /// Windows' echo canceller, with its own noise suppression and AGC as `cleanup` says: they run
    /// after its echo cancellation, so sonora's would only suppress the same frame twice.
    #[cfg(windows)]
    fn start_voice(
        shared: Arc<Shared>,
        sender: SyncSender<EncodedPacket>,
        gain: u32,
        cleanup: Choice,
        reopen_requested: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(super::voice_capture::VoiceCapture, Receiver<String>), String> {
        let mut encoder = Encoder::new(super::voice_capture::RATE as i32)?;
        let frames_shared = shared.clone();
        // The canceller lends its samples: a gain other than 100 % scales a copy.
        let mut scaled = Vec::new();
        let frames = move |samples: &[f32]| {
            let samples = if gain == UNITY_GAIN {
                samples
            } else {
                scaled.clear();
                scaled.extend_from_slice(samples);
                apply_gain(&mut scaled, gain);
                &scaled[..]
            };
            match encoder.encode(samples) {
                Ok(packet) => match sender.try_send(packet) {
                    Ok(()) => {
                        frames_shared.wake();
                        true
                    }
                    Err(std::sync::mpsc::TrySendError::Full(_)) => true,
                    Err(std::sync::mpsc::TrySendError::Disconnected(_)) => false,
                },
                Err(error) => {
                    frames_shared.notify(Notice::MicrophoneFailed(error));
                    false
                }
            }
        };
        let (fail, failed) = std::sync::mpsc::channel();
        let rebind_shared = shared.clone();
        let voice = super::voice_capture::VoiceCapture::start(
            cleanup,
            frames,
            move || {
                eprintln!("nightjar: Windows default audio device changed; reopening microphone");
                reopen_requested.store(true, Ordering::Release);
                rebind_shared.wake();
            },
            move |error| canceller_failed(&fail, &shared, error),
        )?;
        eprintln!(
            "nightjar: the microphone runs through Windows' echo cancellation (its noise suppression {}, its automatic gain {})",
            if cleanup.noise_suppression {
                "on"
            } else {
                "off"
            },
            if cleanup.auto_gain { "on" } else { "off" },
        );
        Ok((voice, failed))
    }

    /// Records `device` through SDL into `packets`.
    fn start_sdl(&mut self, device: SDL_AudioDeviceID) -> Result<(), String> {
        #[cfg(target_os = "ios")]
        self.shared.changing_microphone();
        let dsp = MicDsp::new(self.cleanup, 48000);
        if dsp.is_some() {
            eprintln!(
                "nightjar: the microphone runs with{}{}{} (adds {:.2} ms)",
                if self.cleanup.noise_suppression {
                    " noise suppression"
                } else {
                    ""
                },
                if self.cleanup.noise_suppression && self.cleanup.auto_gain {
                    " and"
                } else {
                    ""
                },
                if self.cleanup.auto_gain {
                    " automatic gain"
                } else {
                    ""
                },
                super::mic_dsp::delay_samples(self.cleanup) as f64 / 48.0,
            );
        }
        #[cfg(target_os = "macos")]
        let (input_channels, channel_plan) = {
            let channel_device = if device == SDL_AUDIO_DEVICE_DEFAULT_RECORDING {
                ""
            } else {
                &self.input_device
            };
            let channels = recording_device_channels(channel_device);
            let resolved = mic_channels::resolve_plan(self.input_channel, &channels);
            if let Some(missing) = resolved.fell_back_from {
                eprintln!(
                    "nightjar: microphone input {missing} not present on active device; falling back to automatic safe selection"
                );
            }
            if resolved.explicit_loopback {
                eprintln!(
                    "nightjar: microphone input {} is labelled as loopback and was chosen explicitly",
                    self.input_channel
                );
            }
            if matches!(resolved.plan, ChannelPlan::NoSafeInput) {
                eprintln!(
                    "nightjar: all inputs on this microphone device are labelled as loopback; sending silence"
                );
                self.shared.notify(Notice::MicrophoneFailed(
                    tr("No microphone audio sent: all inputs on this device are labelled as loopback. Choose a microphone input in Settings if needed.").to_owned(),
                ));
            }
            (channels.len().max(1), resolved.plan)
        };
        #[cfg(not(target_os = "macos"))]
        let (input_channels, channel_plan) = (1usize, ChannelPlan::Single(0));
        let interleaved = if input_channels > 1 {
            vec![0.0f32; 480 * input_channels]
        } else {
            Vec::new()
        };
        let mut capture = Box::new(Capture {
            encoder: Encoder::new(48000)?,
            sender: self.sender.clone(),
            shared: self.shared.clone(),
            failed: false,
            dsp,
            gain: self.gain,
            input_channels,
            channel_plan,
            interleaved,
        });
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_F32,
            channels: input_channels as i32,
            freq: 48000,
        };
        // SAFETY: `spec` is valid for the call; `capture` is heap-pinned in a `Box` stored in
        // `self._capture` and outlives `stream` because `Drop` destroys `stream` first.
        let stream = crate::sdl::with_default_audio_category(|| unsafe {
            SDL_OpenAudioDeviceStream(
                device,
                &spec,
                Some(record),
                (&mut *capture as *mut Capture).cast(),
            )
        });
        let stream = NonNull::new(stream).ok_or_else(|| {
            #[cfg(target_os = "macos")]
            if super::macos_activity::microphone_access().is_blocked() {
                let _ = crate::sdl::open_url(MACOS_MICROPHONE_SETTINGS_URL);
                return macos_microphone_denied(&crate::sdl::error());
            }
            format!("Could not open the microphone: {}", crate::sdl::error())
        })?;
        // Kept before resuming: Drop destroys the stream whatever happens next.
        (self.stream, self._capture) = (Some(stream), Some(capture));
        // SAFETY: `stream` is a live non-null `SDL_AudioStream` opened above.
        if !unsafe { SDL_ResumeAudioStreamDevice(stream.as_ptr()) } {
            return Err(format!(
                "Could not start the microphone: {}",
                crate::sdl::error()
            ));
        }
        Ok(())
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        if let Some(stream) = self.stream {
            #[cfg(target_os = "ios")]
            self.shared.changing_microphone();
            // SAFETY: `stream` is owned by `self`; destroying it drains any active `record`
            // callback before `self._capture` is dropped.
            unsafe { SDL_DestroyAudioStream(stream.as_ptr()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_packets_decode_as_ten_milliseconds_of_mono_audio() {
        let mut encoder = Encoder::new(48000).unwrap();
        let mut decoder = crate::media::OpusDecoder::new(1, 1, 0, &[0]).unwrap();
        let samples: [f32; 480] = std::array::from_fn(|i| (i as f32 * 0.04).sin() * 0.1);
        let packet = encoder.encode(&samples).unwrap();
        let mut decoded = [0.0; 480];
        assert_eq!(decoder.decode(Some(&packet), &mut decoded), 480);
        assert!(decoded.iter().all(|sample| sample.is_finite()));
    }

    /// "Microphone gain": 100 % leaves the samples as recorded, 200 % doubles them and holds them
    /// to full scale, 25 % quarters them.
    #[test]
    fn microphone_gain_scales_the_samples_and_clips_at_full_scale() {
        let recorded = [0.0f32, 0.25, -0.25, 0.75, -0.8, 1.0];
        let mut unity = recorded;
        apply_gain(&mut unity, 100);
        assert_eq!(unity, recorded);
        let mut doubled = recorded;
        apply_gain(&mut doubled, 200);
        assert_eq!(doubled, [0.0, 0.5, -0.5, 1.0, -1.0, 1.0]);
        let mut quartered = recorded;
        apply_gain(&mut quartered, 25);
        assert_eq!(quartered, [0.0, 0.0625, -0.0625, 0.1875, -0.2, 0.25]);
    }

    /// Noise suppression and automatic gain run on the recorded frame before "Microphone gain":
    /// what goes to Opus is the processor's output scaled, never the processor run on a scaled
    /// frame. Off, the frame is only scaled.
    #[test]
    fn noise_suppression_and_automatic_gain_run_before_the_microphone_gain() {
        let choice = Choice {
            noise_suppression: true,
            auto_gain: true,
        };
        let (mut sent, mut twin) = (
            MicDsp::new(choice, 48000).unwrap(),
            MicDsp::new(choice, 48000).unwrap(),
        );
        let mut seed = 1u32;
        for frame in 0..100 {
            let recorded: [f32; 480] = std::array::from_fn(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let t = (frame * 480 + i) as f32 / 48000.0;
                (std::f32::consts::TAU * 220.0 * t).sin() * 0.05
                    + ((seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0) * 0.01
            });
            let mut cleaned = recorded;
            clean(&mut cleaned, Some(&mut sent), 150).unwrap();
            let mut expected = recorded;
            twin.process(&mut expected).unwrap();
            apply_gain(&mut expected, 150);
            assert_eq!(cleaned, expected, "frame {frame}");
        }
        let recorded: [f32; 480] = std::array::from_fn(|i| (i as f32 * 0.05).sin() * 0.2);
        let mut plain = recorded;
        clean(&mut plain, None, 100).unwrap();
        assert_eq!(
            plain, recorded,
            "both off: the frame goes to Opus as recorded"
        );
        clean(&mut plain, None, 200).unwrap();
        let mut doubled = recorded;
        apply_gain(&mut doubled, 200);
        assert_eq!(plain, doubled);
    }

    #[test]
    fn a_processor_failure_ends_the_frame_before_opus() {
        let mut dsp = MicDsp::new(
            Choice {
                noise_suppression: true,
                auto_gain: false,
            },
            16000,
        )
        .unwrap();
        // A 48 kHz frame given to a 16 kHz processor: an error the capture reports, not a frame
        // sent half processed.
        let mut samples = [0.1f32; 480];
        assert!(clean(&mut samples, Some(&mut dsp), 200).is_err());
        assert_eq!(samples, [0.1; 480], "nothing scaled");
    }

    unsafe extern "C" {
        fn opus_packet_get_bandwidth(data: *const u8) -> i32;
    }

    fn setting(encoder: &Encoder, request: i32) -> i32 {
        let mut value = 0i32;
        assert_eq!(
            unsafe { opus_encoder_ctl(encoder.0.as_ptr(), request, &mut value as *mut i32) },
            0
        );
        value
    }

    #[test]
    fn microphone_sends_64_kbps_full_band_speech_with_fec_as_android_does() {
        // Issue 56: the default (no FEC, about 53 kb/s at 48 kHz, 21 kb/s at 16 kHz) measured
        // far worse with 5 % loss. Both of the encoder's rates get Android's settings.
        for rate in [48000, 16000] {
            let encoder = Encoder::new(rate).unwrap();
            // The OPUS_GET_* requests follow their OPUS_SET_* ones.
            assert_eq!(setting(&encoder, OPUS_SET_BITRATE + 1), 64_000);
            assert_eq!(setting(&encoder, OPUS_SET_SIGNAL + 1), OPUS_SIGNAL_VOICE);
            assert_eq!(setting(&encoder, OPUS_SET_INBAND_FEC + 1), 1);
            assert_eq!(setting(&encoder, OPUS_SET_PACKET_LOSS_PERC + 1), 10);
        }
        // A voice-like buzz with overtones to 16 kHz keeps its full band at 64 kb/s.
        let mut encoder = Encoder::new(48000).unwrap();
        let (mut bytes, mut full_band) = (0, 0);
        for frame in 0..100 {
            let samples: [f32; 480] = std::array::from_fn(|i| {
                let t = (frame * 480 + i) as f32 / 48000.0;
                (1..=100)
                    .map(|k| (std::f32::consts::TAU * 160.0 * k as f32 * t).sin() * 0.05 / k as f32)
                    .sum()
            });
            let packet = encoder.encode(&samples).unwrap();
            bytes += packet.len();
            full_band += usize::from(unsafe { opus_packet_get_bandwidth(packet.as_ptr()) } == 1105);
        }
        // 64 kb/s is 80 bytes a 10 ms packet.
        assert!(bytes / 100 > 60, "{} bytes a packet", bytes / 100);
        assert!(full_band > 90, "{full_band} of 100 packets full band");
    }

    #[test]
    fn echo_cancelled_sixteen_kilohertz_packets_decode_as_ten_milliseconds_at_48_khz() {
        let mut encoder = Encoder::new(16000).unwrap();
        let mut decoder = crate::media::OpusDecoder::new(1, 1, 0, &[0]).unwrap();
        let samples: [f32; 160] = std::array::from_fn(|i| (i as f32 * 0.12).sin() * 0.1);
        let packet = encoder.encode(&samples).unwrap();
        assert!((1..=1275).contains(&packet.len()));
        assert_eq!(packet.as_ref().len(), packet.len());
        let mut decoded = [0.0; 480];
        assert_eq!(decoder.decode(Some(&packet), &mut decoded), 480);
    }

    #[test]
    fn echo_cancellation_picks_the_system_canceller_or_says_there_is_none() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let plain = names(&["Built-in Audio Analog Stereo", "USB Microphone"]);
        let pipewire = names(&["Built-in Audio Analog Stereo", "Echo-Cancel Source"]);
        let pulse = names(&[
            "Built-in Audio Analog Stereo (echo cancelled with Built-in Audio Analog Stereo)",
        ]);
        assert_eq!(
            plan(true, true, &[]),
            Source::VoiceCapture,
            "Windows: the Voice Capture DSP"
        );
        assert_eq!(
            plan(false, true, &[]),
            Source::Default,
            "off, or automatic with headphones"
        );
        assert_eq!(plan(true, false, &pipewire), Source::EchoCanceller(1));
        assert_eq!(plan(true, false, &pulse), Source::EchoCanceller(0));
        assert_eq!(
            plan(true, false, &plain),
            Source::Default,
            "no echo-cancel source: none, said in the log"
        );
        assert_eq!(
            plan(false, false, &pipewire),
            Source::Default,
            "off records the default device as it is"
        );
    }

    #[test]
    fn a_microphone_without_the_asked_echo_cancellation_says_so_once_a_stream() {
        let shared = Shared::new(Arc::new(|| {}), 2);
        without_echo_cancellation(&shared, "first".into());
        without_echo_cancellation(
            &shared,
            "again, the microphone turned on a second time".into(),
        );
        let notices = std::mem::take(&mut *shared.notices.lock().unwrap());
        assert!(
            matches!(&notices[..], [Notice::EchoCancelOff(text)] if text == "first"),
            "one toast a stream"
        );
        let next = Shared::new(Arc::new(|| {}), 2);
        without_echo_cancellation(&next, "next stream".into());
        assert_eq!(
            next.notices.lock().unwrap().len(),
            1,
            "the next stream says it again"
        );
    }

    #[test]
    fn a_named_microphone_that_is_no_echo_cancel_source_loses_the_asked_echo_cancellation() {
        assert!(named_device_loses_echo("USB Microphone", MicEcho::On));
        assert!(named_device_loses_echo("USB Microphone", MicEcho::Auto));
        assert!(
            !named_device_loses_echo("USB Microphone", MicEcho::Off),
            "off asks for none"
        );
        assert!(
            !named_device_loses_echo("Echo-Cancel Source", MicEcho::On),
            "the chosen echo-cancel source cancels"
        );
        assert!(
            !named_device_loses_echo("", MicEcho::On),
            "the default device takes the system path"
        );
    }

    #[test]
    fn microphone_only_runs_without_echo_cancellation_whatever_the_setting() {
        for setting in [MicEcho::Auto, MicEcho::On, MicEcho::Off] {
            assert_eq!(echo_for(true, setting), MicEcho::Off, "{setting:?}");
            assert_eq!(
                echo_for(false, setting),
                setting,
                "a stream keeps the setting"
            );
        }
    }

    #[test]
    fn a_canceller_failing_while_it_runs_is_handed_to_poll_not_ended_as_a_microphone_failure() {
        let shared = Shared::new(Arc::new(|| {}), 2);
        let (fail, failed) = std::sync::mpsc::channel();
        canceller_failed(&fail, &shared, "0x87CC000A".into());
        assert_eq!(failed.try_recv().as_deref(), Ok("0x87CC000A"));
        assert!(
            shared.notices.lock().unwrap().is_empty(),
            "no MicrophoneFailed: poll reopens the plain microphone"
        );
        drop(failed);
        canceller_failed(&fail, &shared, "after the microphone went".into());
    }

    #[test]
    fn automatic_echo_cancellation_stays_off_only_for_headphones() {
        assert_eq!(
            MicEcho::default(),
            MicEcho::Auto,
            "on by default with the microphone, as on Android"
        );
        assert!(MicEcho::Auto.wanted(false) && !MicEcho::Auto.wanted(true));
        assert!(MicEcho::On.wanted(true) && !MicEcho::Off.wanted(false));
    }

    struct TestWakeGuard {
        slot: Arc<PendingWakeSlot>,
        token: u64,
        dropped: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Drop for TestWakeGuard {
        fn drop(&mut self) {
            self.slot.cancel(self.token);
            self.dropped.store(true, Ordering::Release);
        }
    }

    #[test]
    fn macos_permission_not_determined_stays_pending_then_opens_once_when_granted() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let slot = Arc::new(PendingWakeSlot::new());
        let woke = Arc::new(AtomicUsize::new(0));
        let waker: crate::hosts::Waker = {
            let woke = woke.clone();
            Arc::new(move || {
                woke.fetch_add(1, Ordering::AcqRel);
            })
        };
        let guard_dropped = Arc::new(AtomicBool::new(false));
        let mut status = MacosPermissionStatus::NotDetermined;
        let mut requests = 0usize;
        let mut opened = 0usize;
        let mut settings_opened = Vec::<String>::new();

        let (mut permission, step) = MacosPermission::begin(
            || status,
            || {
                requests += 1;
                let token = slot.register(waker.clone());
                (
                    MacosPermissionStatus::NotDetermined,
                    Some(TestWakeGuard {
                        slot: slot.clone(),
                        token,
                        dropped: guard_dropped.clone(),
                    }),
                )
            },
        );
        assert_eq!(requests, 1);
        assert_eq!(step, PermissionStep::Pending);
        assert!(permission.is_pending());
        assert!(
            apply_permission_step(
                step,
                || {
                    opened += 1;
                    Ok(())
                },
                |url| settings_opened.push(url.to_owned()),
            )
            .is_ok()
        );
        assert_eq!(opened, 0, "Pending must never open SDL audio early");
        assert!(settings_opened.is_empty());
        assert!(!guard_dropped.load(Ordering::Acquire));

        // Repeated polls while TCC is still unresolved must not open the stream.
        for _ in 0..3 {
            let step = permission.poll(|| status);
            assert_eq!(step, PermissionStep::Pending);
            assert!(permission.is_pending());
            assert!(
                apply_permission_step(
                    step,
                    || {
                        opened += 1;
                        Ok(())
                    },
                    |url| settings_opened.push(url.to_owned()),
                )
                .is_ok()
            );
            assert_eq!(opened, 0);
        }

        // Simulate the async TCC completion handler granting permission and waking the loop.
        status = MacosPermissionStatus::Authorized;
        slot.fire();
        assert_eq!(woke.load(Ordering::Acquire), 1);

        let step = permission.poll(|| status);
        assert_eq!(step, PermissionStep::OpenNow);
        assert!(!permission.is_pending());
        assert!(guard_dropped.load(Ordering::Acquire));
        assert!(
            apply_permission_step(
                step,
                || {
                    opened += 1;
                    Ok(())
                },
                |url| settings_opened.push(url.to_owned()),
            )
            .is_ok()
        );
        assert_eq!(opened, 1, "Authorized opens the capture stream once");
        assert!(settings_opened.is_empty());

        // Subsequent polls are idle and do not re-query TCC or re-open SDL.
        let mut queried = false;
        let step = permission.poll(|| {
            queried = true;
            status
        });
        assert_eq!(step, PermissionStep::Idle);
        assert!(!queried);
        assert!(
            apply_permission_step(
                step,
                || {
                    opened += 1;
                    Ok(())
                },
                |url| settings_opened.push(url.to_owned()),
            )
            .is_ok()
        );
        assert_eq!(opened, 1);
    }

    #[test]
    fn macos_permission_not_determined_to_denied_or_restricted_emits_notice_and_never_opens() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        for (terminal, expected_reason) in [
            (
                MacosPermissionStatus::Denied,
                "macOS denied microphone access",
            ),
            (
                MacosPermissionStatus::Restricted,
                "macOS restricted microphone access",
            ),
        ] {
            let slot = Arc::new(PendingWakeSlot::new());
            let woke = Arc::new(AtomicUsize::new(0));
            let shared = Shared::new(
                {
                    let woke = woke.clone();
                    Arc::new(move || {
                        woke.fetch_add(1, Ordering::AcqRel);
                    })
                },
                2,
            );
            let guard_dropped = Arc::new(AtomicBool::new(false));
            let mut status = MacosPermissionStatus::NotDetermined;
            let mut opened = 0usize;
            let mut settings_opened = Vec::<String>::new();

            let (mut permission, step) = MacosPermission::begin(
                || status,
                || {
                    let token = slot.register(shared.waker());
                    (
                        MacosPermissionStatus::NotDetermined,
                        Some(TestWakeGuard {
                            slot: slot.clone(),
                            token,
                            dropped: guard_dropped.clone(),
                        }),
                    )
                },
            );
            assert_eq!(step, PermissionStep::Pending);
            assert!(
                apply_permission_step(
                    step,
                    || {
                        opened += 1;
                        Ok(())
                    },
                    |url| settings_opened.push(url.to_owned()),
                )
                .is_ok()
            );
            assert_eq!(opened, 0);

            // Simulate async TCC completion reporting Denied or Restricted.
            status = terminal;
            slot.fire();
            let step = permission.poll(|| status);
            assert_eq!(step, PermissionStep::Blocked(expected_reason));
            assert!(!permission.is_pending());
            assert!(guard_dropped.load(Ordering::Acquire));

            let err = apply_permission_step(
                step,
                || {
                    opened += 1;
                    Ok(())
                },
                |url| settings_opened.push(url.to_owned()),
            )
            .expect_err("denied/restricted TCC must surface an actionable error");
            assert!(err.contains("Microphone blocked by macOS"), "{err}");
            assert!(err.contains(expected_reason), "{err}");
            assert_eq!(opened, 0, "blocked TCC must never open SDL audio");
            assert_eq!(settings_opened, vec![MACOS_MICROPHONE_SETTINGS_URL]);

            // Mirror `Streaming::pump`: returning `Err` from `Microphone::poll` notifies the UI.
            shared.notify(Notice::MicrophoneFailed(err.clone()));
            let notices = std::mem::take(&mut *shared.notices.lock().unwrap());
            assert!(
                matches!(&notices[..], [Notice::MicrophoneFailed(text)] if text == &err),
                "user-facing MicrophoneFailed notice must be queued"
            );
            assert!(woke.load(Ordering::Acquire) >= 2);

            // A second poll before `drain_notices` drops the microphone must be a no-op.
            let step = permission.poll(|| status);
            assert_eq!(step, PermissionStep::Idle);
            assert!(
                apply_permission_step(
                    step,
                    || {
                        opened += 1;
                        Ok(())
                    },
                    |url| settings_opened.push(url.to_owned()),
                )
                .is_ok()
            );
            assert_eq!(opened, 0);
            assert_eq!(settings_opened.len(), 1, "Settings URL must only open once");
        }
    }

    #[test]
    fn macos_permission_begin_never_treats_not_determined_as_granted() {
        fn assert_sync<T: Sync>() {}
        assert_sync::<PendingWakeSlot>();

        // Already authorized: opens immediately without spawning a TCC request.
        let mut requests = 0usize;
        let (perm, step) = MacosPermission::<()>::begin(
            || MacosPermissionStatus::Authorized,
            || {
                requests += 1;
                (MacosPermissionStatus::Authorized, None)
            },
        );
        assert_eq!(requests, 0);
        assert!(!perm.is_pending());
        assert_eq!(step, PermissionStep::OpenNow);

        // Already denied or restricted: blocks immediately without requesting or opening.
        for (status, reason) in [
            (
                MacosPermissionStatus::Denied,
                "macOS denied microphone access",
            ),
            (
                MacosPermissionStatus::Restricted,
                "macOS restricted microphone access",
            ),
        ] {
            let mut requests = 0usize;
            let (perm, step) = MacosPermission::<()>::begin(
                || status,
                || {
                    requests += 1;
                    (status, None)
                },
            );
            assert_eq!(requests, 0);
            assert!(!perm.is_pending());
            assert_eq!(step, PermissionStep::Blocked(reason));
        }

        // Synchronous grant inside request resolves to OpenNow immediately.
        let (perm, step) = MacosPermission::<()>::begin(
            || MacosPermissionStatus::NotDetermined,
            || (MacosPermissionStatus::Authorized, None),
        );
        assert!(!perm.is_pending());
        assert_eq!(step, PermissionStep::OpenNow);

        // Defensive: NotDetermined with no wait guard must NEVER be treated as granted.
        let mut opened = 0usize;
        let (perm, step) = MacosPermission::<()>::begin(
            || MacosPermissionStatus::NotDetermined,
            || (MacosPermissionStatus::NotDetermined, None),
        );
        assert!(!perm.is_pending());
        assert!(matches!(step, PermissionStep::Blocked(_)));
        assert!(
            apply_permission_step(
                step,
                || {
                    opened += 1;
                    Ok(())
                },
                |_| {},
            )
            .is_err()
        );
        assert_eq!(opened, 0);
    }

    #[test]
    fn macos_permission_drop_while_pending_cancels_wake_safely_against_late_callback() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let slot = Arc::new(PendingWakeSlot::new());
        let first_wakes = Arc::new(AtomicUsize::new(0));
        let first_dropped = Arc::new(AtomicBool::new(false));

        let (permission, step) = MacosPermission::begin(
            || MacosPermissionStatus::NotDetermined,
            || {
                let first_wakes = first_wakes.clone();
                let token = slot.register(Arc::new(move || {
                    first_wakes.fetch_add(1, Ordering::AcqRel);
                }));
                (
                    MacosPermissionStatus::NotDetermined,
                    Some(TestWakeGuard {
                        slot: slot.clone(),
                        token,
                        dropped: first_dropped.clone(),
                    }),
                )
            },
        );
        assert_eq!(step, PermissionStep::Pending);
        assert!(permission.is_pending());

        // Close/drop the microphone while the TCC prompt is still on screen.
        drop(permission);
        assert!(first_dropped.load(Ordering::Acquire));

        // Simulate a late async TCC callback firing on a background thread after drop.
        let late_slot = slot.clone();
        std::thread::spawn(move || {
            late_slot.fire();
        })
        .join()
        .unwrap();
        assert_eq!(
            first_wakes.load(Ordering::Acquire),
            0,
            "late TCC callback after drop must not wake a closed microphone"
        );

        // Overlapping tokens: a newer pending microphone's registration must survive an older
        // guard being dropped after it.
        let second_wakes = Arc::new(AtomicUsize::new(0));
        let old_dropped = Arc::new(AtomicBool::new(false));
        let new_dropped = Arc::new(AtomicBool::new(false));
        let (old_perm, _) = MacosPermission::begin(
            || MacosPermissionStatus::NotDetermined,
            || {
                let first_wakes = first_wakes.clone();
                let token = slot.register(Arc::new(move || {
                    first_wakes.fetch_add(1, Ordering::AcqRel);
                }));
                (
                    MacosPermissionStatus::NotDetermined,
                    Some(TestWakeGuard {
                        slot: slot.clone(),
                        token,
                        dropped: old_dropped.clone(),
                    }),
                )
            },
        );
        let (mut new_perm, _) = MacosPermission::begin(
            || MacosPermissionStatus::NotDetermined,
            || {
                let second_wakes = second_wakes.clone();
                let token = slot.register(Arc::new(move || {
                    second_wakes.fetch_add(1, Ordering::AcqRel);
                }));
                (
                    MacosPermissionStatus::NotDetermined,
                    Some(TestWakeGuard {
                        slot: slot.clone(),
                        token,
                        dropped: new_dropped.clone(),
                    }),
                )
            },
        );

        drop(old_perm);
        assert!(old_dropped.load(Ordering::Acquire));
        assert!(!new_dropped.load(Ordering::Acquire));

        let callback_slot = slot.clone();
        std::thread::spawn(move || {
            callback_slot.fire();
        })
        .join()
        .unwrap();
        assert_eq!(first_wakes.load(Ordering::Acquire), 0);
        assert_eq!(
            second_wakes.load(Ordering::Acquire),
            1,
            "dropping an earlier pending handle must not clear the active microphone's wake"
        );
        assert_eq!(
            new_perm.poll(|| MacosPermissionStatus::Authorized),
            PermissionStep::OpenNow
        );
        assert!(new_dropped.load(Ordering::Acquire));
    }

    #[test]
    fn voice_retire_slot_is_non_blocking_on_register_and_bounded_on_wait() {
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};

        let slot = RetireSlot::new();
        assert!(slot.wait_previous(Duration::from_millis(20)));

        // Registering a still-running capture returns immediately without blocking.
        let fast = CompletionSignal::new();
        let fast_guard = CompletionGuard::new(fast.clone());
        let reg_start = Instant::now();
        slot.register(fast.clone());
        assert!(reg_start.elapsed() < Duration::from_millis(50));

        // Background opener waits cleanly for a fast teardown and clears the slot.
        let finisher = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            drop(fast_guard);
        });
        assert!(slot.wait_previous(Duration::from_secs(1)));
        assert!(fast.is_finished());
        finisher.join().unwrap();

        // A wedged capture times out within the bounded budget instead of hanging, then clears
        // once the stuck thread eventually finishes.
        let wedged = CompletionSignal::new();
        slot.register(wedged.clone());
        let wait_start = Instant::now();
        assert!(!slot.wait_previous(Duration::from_millis(30)));
        assert!(wait_start.elapsed() < Duration::from_millis(500));

        wedged.finish();
        assert!(slot.wait_previous(Duration::from_millis(50)));
        assert!(VOICE_RETIRE_TIMEOUT >= Duration::from_secs(1));
        assert!(VOICE_RETIRE_TIMEOUT <= Duration::from_secs(5));

        // Rapid audio hotplug bursts while an async open is in flight stay armed without
        // triggering duplicate concurrent reopens until opening finishes.
        let reopen = AtomicBool::new(true);
        assert!(!take_reopen_when_ready(true, &reopen));
        assert!(
            reopen.load(Ordering::Acquire),
            "flag stays armed for post-open reopen"
        );
        assert!(take_reopen_when_ready(false, &reopen));
        assert!(!reopen.load(Ordering::Acquire));
    }

    #[test]
    fn ios_route_changes_reopen_microphone_even_with_echo_cancel_off() {
        // Desktop default mic with echo off and still attached does not churn needlessly.
        assert!(!should_reopen_on_device_change(
            false,
            false,
            "",
            0,
            MicEcho::Off
        ));
        assert!(should_reopen_on_device_change(
            false,
            true,
            "",
            0,
            MicEcho::Off
        ));
        assert!(should_reopen_on_device_change(
            false,
            false,
            "USB Mic",
            0,
            MicEcho::Off
        ));
        assert!(should_reopen_on_device_change(
            false,
            false,
            "",
            2,
            MicEcho::Off
        ));
        assert!(should_reopen_on_device_change(
            false,
            false,
            "",
            0,
            MicEcho::Auto
        ));
        // iOS recording streams do not detach on AVAudioSession route/interruption changes, so
        // they must reopen even with MicEcho::Off (such as Microphone-only mode).
        assert!(should_reopen_on_device_change(
            true,
            false,
            "",
            0,
            MicEcho::Off
        ));
    }
}
