//! DualSense fine vibration (waveform haptics `0x5601`) and controller speaker (`0x5533` /
//! `0x5602`) rings, `ControllerAudioControl` (`0x5535`) volume parser, slot hub, Bluetooth
//! `0x32` / `0x36` helpers, and USB ALSA playback loop for LG webOS TVs.
//!
//! `DualSenseHub` lets the stream control thread push incoming haptics PCM, speaker PCM, and
//! speaker volume control messages directly into each controller's lane without waking or blocking
//! the UI/render thread.
//!
//! Ported in part from Aurora TV (`dualsense_audio.c`, GuiDev1994/aurora-tv, GPL-3.0; Bluetooth
//! `0x32` single-block layout follows SAxense by Sdore / Egor Vorontsov) and Punktfunk
//! `client-webos` (`src/platform/webos/{dualsense.rs,usb_audio.rs}`, Copyright (c) 2026 unom -
//! Enrico Bühler, MIT OR Apache-2.0), changed by Rubylight, 2027-01-02: reuses Nightjar's shared
//! `dualsense_reports` (`resample`, `decimate`, `seal`, `report_with_config`,
//! `bt_speaker_volume_and_gain`), honors host/player `ControllerAudioControl` speaker volume and
//! mute on both USB and Bluetooth, and never touches the TV's own sound output.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_core::control::haptics::Pcm;
use nightjar_desktop_config::dualsense_reports::{
    HAPTICS_FRAMES, OPUS_BYTES, OPUS_FRAMES, PAIR_BYTES, REPORT_FRAMES, SPEAKER_VOLUME_MAX,
    UsbAudioState, decimate, resample, seal,
};

use super::usb_audio::{CHANNELS, PERIOD_FRAMES, PcmSink, WriteOutcome};

/// Stereo frame capacity of each audio ring (400 ms at 48 kHz: holds Bluetooth speaker pre-fill).
pub const RING_FRAMES: usize = 19_200;

/// USB haptics prime (10 ms), trim cap (60 ms), and trim target (20 ms).
pub const HAP_PRIME_FRAMES: usize = 480;
pub const HAP_MAX_FRAMES: usize = 2_880;
pub const HAP_TARGET_FRAMES: usize = 960;

/// USB speaker prime (40 ms), trim cap (100 ms), and trim target (40 ms).
pub const SPK_PRIME_FRAMES: usize = 1_920;
pub const SPK_MAX_FRAMES: usize = 4_800;
pub const SPK_TARGET_FRAMES: usize = 1_920;

/// Bluetooth haptics prime: two 10.67 ms reports (host blocks arrive every 5 ms).
pub const BT_HAP_PRIME_FRAMES: usize = REPORT_FRAMES * 2;
/// Bluetooth `0x36` audio-buffer config byte verified on webOS (Aurora TV & Punktfunk).
pub const BT_AUDIO_CONFIG_WEBOS: u8 = 64;
/// Speaker reports held back before a Bluetooth burst starts, then drained 2 per tick so the
/// pad's FIFO holds ~100 ms to ride out 35-45 ms Bluetooth scheduling gaps.
pub const BT_SPEAKER_PREFILL: usize = 10;
/// Speaker remains on for this long after its last non-zero block.
pub const BT_SPEAKER_HOLD: Duration = Duration::from_millis(80);
/// No speaker block for this long means a short burst ended and can play without full pre-fill.
pub const BT_SPEAKER_QUIET: Duration = Duration::from_millis(40);

/// Waveform owns the voice coils until this long after the last non-zero block.
pub const HAP_ACTIVE_HOLD: Duration = Duration::from_millis(120);
/// Close an idle USB ALSA card after this long without packets.
const USB_IDLE_CLOSE: Duration = Duration::from_millis(1_500);
/// Wait before retrying a failed USB ALSA open or write.
const USB_RETRY_OPEN: Duration = Duration::from_millis(1_000);
/// Consecutive USB ALSA open/write failures before turning USB audio off until reconnect.
const USB_MAX_CONSECUTIVE_FAILURES: u32 = 3;

/// Abstract stereo Opus encoder so Bluetooth `0x36` workers can be unit-tested without libopus.
pub trait SpeakerEncoder: Send {
    fn encode_480(&mut self, pcm: &[i16; OPUS_FRAMES * 2]) -> Option<[u8; OPUS_BYTES]>;
}

impl SpeakerEncoder for crate::opus::StereoEncoder {
    fn encode_480(&mut self, pcm: &[i16; OPUS_FRAMES * 2]) -> Option<[u8; OPUS_BYTES]> {
        crate::opus::StereoEncoder::encode_480(self, pcm)
    }
}

/// Speaker volume and mute state negotiated via `ControllerAudioControl` (`0x5535`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeakerControl {
    /// Internal speaker hardware volume (`0..=0x64`, defaults to `0x64` when host does not set).
    pub volume: u8,
    /// Whether the host/game muted the controller speaker.
    pub muted: bool,
    /// Optional microphone LED byte forwarded from host.
    pub mic_led: Option<u8>,
    /// Incremented on every change so the USB `0x02` worker sends updated routing/volume promptly.
    pub revision: u64,
}

impl Default for SpeakerControl {
    fn default() -> Self {
        Self {
            volume: SPEAKER_VOLUME_MAX,
            muted: false,
            mic_led: None,
            revision: 0,
        }
    }
}

impl SpeakerControl {
    pub fn to_usb_audio_state(self) -> UsbAudioState {
        UsbAudioState {
            speaker_volume: self.volume.min(SPEAKER_VOLUME_MAX),
            audio_control: 0x30,
            preamp_gain: 0x02,
            muted: self.muted,
        }
    }
}

/// Parsed fields from one Rubylight `ControllerAudioControl` (`0x5535`) packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioControlUpdate {
    pub controller: u16,
    pub speaker_volume: Option<u8>,
    pub speaker_muted: Option<bool>,
    pub mic_led: Option<u8>,
}

/// Parses a `ControllerAudioControl` (`0x5535`) state-update payload (matching desktop's
/// `controller_audio::valid_control`). Ignores headphone/mic routing so TV audio stays untouched.
pub fn parse_audio_control(p: &[u8]) -> Option<AudioControlUpdate> {
    if p.len() < 8 || p[0] != 1 {
        return None;
    }
    let controller = u16::from_le_bytes([p[2], p[3]]);
    if controller >= 16 {
        return None;
    }
    // `p[1] == 2` is a state update (12 bytes); `p[1] == 3` is a negotiation reply (no volume).
    if p[1] != 2 || p.len() != 12 || p[4] & 0x0F != 0 || p[5] & !0x03 != 0 {
        return None;
    }
    let speaker_volume = (p[4] & 0x20 != 0).then(|| p[7].min(SPEAKER_VOLUME_MAX));
    let mic_led = (p[5] & 0x01 != 0).then_some(p[10]);
    let speaker_muted = (p[5] & 0x02 != 0).then_some(p[11] & 0x40 != 0);
    Some(AudioControlUpdate {
        controller,
        speaker_volume,
        speaker_muted,
        mic_led,
    })
}

/// Bounded stereo S16LE ring buffer with sequence deduplication and signal activity tracking.
pub struct StereoRing {
    buf: Vec<[i16; 2]>,
    head: usize,
    count: usize,
    pub primed: bool,
    sequence: Option<u32>,
    pub last_nonzero: Option<Instant>,
    pub last_push: Option<Instant>,
    pub rx_blocks: u32,
    pub dropped_blocks: u32,
    pub trimmed: u32,
    pub sequence_gaps: u32,
}

impl Default for StereoRing {
    fn default() -> Self {
        Self::new()
    }
}

impl StereoRing {
    pub fn new() -> Self {
        Self {
            buf: vec![[0, 0]; RING_FRAMES],
            head: 0,
            count: 0,
            primed: false,
            sequence: None,
            last_nonzero: None,
            last_push: None,
            rx_blocks: 0,
            dropped_blocks: 0,
            trimmed: 0,
            sequence_gaps: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.count = 0;
        self.primed = false;
    }

    pub fn reset_stream(&mut self) {
        self.clear();
        self.sequence = None;
        self.last_nonzero = None;
        self.last_push = None;
    }

    pub fn drop_front(&mut self, frames: usize) {
        let n = frames.min(self.count);
        self.head = (self.head + n) % RING_FRAMES;
        self.count -= n;
    }

    pub fn trim_if_over(&mut self, max_frames: usize, target_frames: usize) -> bool {
        if self.count > max_frames {
            self.drop_front(self.count - target_frames);
            self.trimmed = self.trimmed.saturating_add(1);
            true
        } else {
            false
        }
    }

    pub fn is_active(&self, now: Instant, hold: Duration) -> bool {
        self.last_nonzero
            .is_some_and(|at| now.saturating_duration_since(at) < hold)
    }

    /// Offers one interleaved stereo S16LE block. Returns `true` if frames were queued and the
    /// consumer worker should wake up.
    pub fn offer(&mut self, pcm: &Pcm, now: Instant) -> bool {
        let frames = pcm.samples.len() / 4;
        if frames == 0 {
            return false;
        }
        if let Some(last) = self.sequence {
            let delta = pcm.sequence.wrapping_sub(last) as i32;
            if delta <= 0 {
                self.dropped_blocks = self.dropped_blocks.saturating_add(1);
                return false;
            }
            if delta > 1 {
                self.sequence_gaps = self.sequence_gaps.saturating_add((delta - 1) as u32);
            }
        }
        self.sequence = Some(pcm.sequence);
        self.rx_blocks = self.rx_blocks.saturating_add(1);
        self.last_push = Some(now);

        let has_signal = pcm.samples.iter().any(|&b| b != 0);
        if has_signal {
            self.last_nonzero = Some(now);
        }
        // Zero-only blocks neither open the card nor keep it running once quiet.
        if !has_signal && self.count == 0 && !self.primed {
            return false;
        }

        let mut chunks = pcm.samples.as_chunks::<4>().0.iter();
        let mut to_push = frames;
        if to_push > RING_FRAMES {
            let skip = to_push - RING_FRAMES;
            for _ in 0..skip {
                chunks.next();
            }
            self.dropped_blocks = self.dropped_blocks.saturating_add(1);
            to_push = RING_FRAMES;
        }
        if self.count + to_push > RING_FRAMES {
            self.drop_front(self.count + to_push - RING_FRAMES);
            self.dropped_blocks = self.dropped_blocks.saturating_add(1);
        }
        let mut tail = (self.head + self.count) % RING_FRAMES;
        for &chunk in chunks {
            self.buf[tail] = [
                i16::from_le_bytes([chunk[0], chunk[1]]),
                i16::from_le_bytes([chunk[2], chunk[3]]),
            ];
            tail += 1;
            if tail == RING_FRAMES {
                tail = 0;
            }
        }
        self.count += to_push;
        true
    }

    /// Pulls up to `frames` stereo frames into channels `(ch_offset, ch_offset + 1)` of a
    /// 4-channel interleaved buffer.
    pub fn pull_into_4ch(&mut self, out4: &mut [i16], frames: usize, ch_offset: usize) -> usize {
        let n = frames.min(self.count);
        for i in 0..n {
            let sample = self.buf[(self.head + i) % RING_FRAMES];
            out4[i * CHANNELS + ch_offset] = sample[0];
            out4[i * CHANNELS + ch_offset + 1] = sample[1];
        }
        self.drop_front(n);
        n
    }

    /// Pulls up to `out.len()` stereo frames into `out`; any remaining frames stay untouched.
    pub fn pull_stereo(&mut self, out: &mut [[i16; 2]]) -> usize {
        let n = out.len().min(self.count);
        for (dst, i) in out.iter_mut().zip(0..n) {
            *dst = self.buf[(self.head + i) % RING_FRAMES];
        }
        self.drop_front(n);
        n
    }
}

/// Shared audio/haptics/speaker state for one DualSense pad (USB or Bluetooth).
pub struct AudioLane {
    pub inner: Mutex<LaneInner>,
    pub wake: Condvar,
    /// Optional external wake callback invoked after dropping `inner` (sets the worker's
    /// `audio_pending` flag under `shared.mailbox` before notifying `shared.wake`, preventing
    /// lost wakeups on idle Bluetooth/USB workers).
    external_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    haptics_ready: AtomicBool,
    speaker_ready: AtomicBool,
    stop_flag: Arc<AtomicBool>,
}

pub struct LaneInner {
    pub hap: StereoRing,
    pub spk: StereoRing,
    pub speaker_control: SpeakerControl,
    pub last_push: Option<Instant>,
    pub stop: bool,
    pub xruns: u32,
}

impl AudioLane {
    pub fn new(external_wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        Self {
            inner: Mutex::new(LaneInner {
                hap: StereoRing::new(),
                spk: StereoRing::new(),
                speaker_control: SpeakerControl::default(),
                last_push: None,
                stop: false,
                xruns: 0,
            }),
            wake: Condvar::new(),
            external_wake,
            haptics_ready: AtomicBool::new(false),
            speaker_ready: AtomicBool::new(false),
            stop_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn set_haptics_ready(&self, ready: bool) {
        self.haptics_ready.store(ready, Ordering::Release);
    }

    pub fn haptics_ready(&self) -> bool {
        self.haptics_ready.load(Ordering::Acquire)
    }

    pub fn set_speaker_ready(&self, ready: bool) {
        self.speaker_ready.store(ready, Ordering::Release);
    }

    pub fn speaker_ready(&self) -> bool {
        self.speaker_ready.load(Ordering::Acquire)
    }

    pub fn speaker_control(&self) -> SpeakerControl {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .speaker_control
    }

    pub fn push_haptics(&self, pcm: &Pcm) {
        if !self.haptics_ready() {
            return;
        }
        let now = Instant::now();
        let should_wake = {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if inner.stop {
                return;
            }
            let queued = inner.hap.offer(pcm, now);
            if queued {
                inner.last_push = Some(now);
            }
            queued
        };
        if should_wake {
            self.wake.notify_one();
            if let Some(ext) = &self.external_wake {
                ext();
            }
        }
    }

    pub fn push_speaker(&self, pcm: &Pcm) {
        if !self.speaker_ready() {
            return;
        }
        let now = Instant::now();
        let should_wake = {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if inner.stop {
                return;
            }
            let queued = inner.spk.offer(pcm, now);
            if queued {
                inner.last_push = Some(now);
            }
            queued
        };
        if should_wake {
            self.wake.notify_one();
            if let Some(ext) = &self.external_wake {
                ext();
            }
        }
    }

    pub fn apply_audio_control(&self, update: &AudioControlUpdate) {
        let changed = {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if inner.stop {
                return;
            }
            let before = inner.speaker_control;
            if let Some(vol) = update.speaker_volume {
                inner.speaker_control.volume = vol.min(SPEAKER_VOLUME_MAX);
            }
            if let Some(muted) = update.speaker_muted {
                inner.speaker_control.muted = muted;
            }
            if let Some(led) = update.mic_led {
                inner.speaker_control.mic_led = Some(led);
            }
            let changed = inner.speaker_control != before;
            if changed {
                inner.speaker_control.revision = inner.speaker_control.revision.wrapping_add(1);
            }
            changed
        };
        if changed && let Some(ext) = &self.external_wake {
            ext();
        }
    }

    /// Whether live waveform haptics currently own this pad's voice coils.
    pub fn haptics_active(&self, now: Instant) -> bool {
        if !self.haptics_ready() {
            return false;
        }
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.hap.is_active(now, HAP_ACTIVE_HOLD)
    }

    pub fn clear_haptics(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.hap.reset_stream();
    }

    pub fn clear_speaker(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.spk.reset_stream();
    }

    pub fn clear_all(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.hap.reset_stream();
        inner.spk.reset_stream();
        inner.speaker_control = SpeakerControl::default();
    }

    pub fn stop(&self) {
        self.haptics_ready.store(false, Ordering::Release);
        self.speaker_ready.store(false, Ordering::Release);
        self.stop_flag.store(true, Ordering::Release);
        {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.stop = true;
            inner.hap.reset_stream();
            inner.spk.reset_stream();
        }
        self.wake.notify_all();
        if let Some(ext) = &self.external_wake {
            ext();
        }
    }
}

/// Process-local controller audio router shared between `Pads` (UI thread) and `stream::EventListener`
/// (network/control thread) so incoming `0x5601` haptics PCM, `0x5533`/`0x5602` speaker PCM, and
/// `0x5535` audio control never wake or block the UI loop.
pub struct DualSenseHub {
    slots: [Mutex<Vec<Arc<AudioLane>>>; 16],
    haptics_allowed: AtomicBool,
    speaker_allowed: AtomicBool,
}

impl Default for DualSenseHub {
    fn default() -> Self {
        Self::new()
    }
}

impl DualSenseHub {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| Mutex::new(Vec::new())),
            haptics_allowed: AtomicBool::new(true),
            speaker_allowed: AtomicBool::new(true),
        }
    }

    /// Updates whether waveform haptics may play (false when Vibration is Off, Control Center is
    /// open, app is in background, or Controllers are Off). Clears haptics rings when disabled.
    pub fn set_haptics_allowed(&self, allowed: bool) {
        let prev = self.haptics_allowed.swap(allowed, Ordering::AcqRel);
        if prev && !allowed {
            for slot in &self.slots {
                let lanes = slot.lock().unwrap_or_else(|p| p.into_inner());
                for lane in lanes.iter() {
                    lane.clear_haptics();
                }
            }
        }
    }

    /// Updates whether the controller speaker may play (false when Control Center is open, app is
    /// in background, or Controllers are Off; stays enabled even when Vibration is Off).
    pub fn set_speaker_allowed(&self, allowed: bool) {
        let prev = self.speaker_allowed.swap(allowed, Ordering::AcqRel);
        if prev && !allowed {
            for slot in &self.slots {
                let lanes = slot.lock().unwrap_or_else(|p| p.into_inner());
                for lane in lanes.iter() {
                    lane.clear_speaker();
                }
            }
        }
    }

    /// Replaces the slot-to-lane routing table (supports `OnePlayer` fan-out and player swaps).
    pub fn sync_slots(&self, assignments: &[(u8, Arc<AudioLane>)]) {
        let mut grouped: [Vec<Arc<AudioLane>>; 16] = std::array::from_fn(|_| Vec::new());
        for (slot, lane) in assignments {
            if let Some(bucket) = grouped.get_mut(usize::from(*slot)) {
                bucket.push(Arc::clone(lane));
            }
        }
        for (idx, bucket) in grouped.into_iter().enumerate() {
            *self.slots[idx].lock().unwrap_or_else(|p| p.into_inner()) = bucket;
        }
    }

    /// Routes one incoming host haptics PCM block straight to the target slot's DualSense lane(s).
    pub fn push_haptics(&self, pcm: &Pcm) {
        if !self.haptics_allowed.load(Ordering::Acquire) {
            return;
        }
        let Some(bucket) = self.slots.get(usize::from(pcm.controller)) else {
            return;
        };
        let lanes = bucket.lock().unwrap_or_else(|p| p.into_inner());
        for lane in lanes.iter() {
            lane.push_haptics(pcm);
        }
    }

    /// Routes one incoming host controller speaker PCM block (`0x5533` or `0x5602`) straight to
    /// the target slot's DualSense lane(s).
    pub fn push_speaker(&self, pcm: &Pcm) {
        if !self.speaker_allowed.load(Ordering::Acquire) {
            return;
        }
        let Some(bucket) = self.slots.get(usize::from(pcm.controller)) else {
            return;
        };
        let lanes = bucket.lock().unwrap_or_else(|p| p.into_inner());
        for lane in lanes.iter() {
            lane.push_speaker(pcm);
        }
    }

    /// Applies one incoming `ControllerAudioControl` (`0x5535`) speaker volume/mute update.
    pub fn apply_audio_control(&self, payload: &[u8]) {
        let Some(update) = parse_audio_control(payload) else {
            return;
        };
        let Some(bucket) = self.slots.get(usize::from(update.controller)) else {
            return;
        };
        let lanes = bucket.lock().unwrap_or_else(|p| p.into_inner());
        for lane in lanes.iter() {
            lane.apply_audio_control(&update);
        }
    }

    /// Clears queued audio/haptics and resets speaker volume to default on all slots (stream end).
    pub fn clear_all(&self) {
        for slot in &self.slots {
            let lanes = slot.lock().unwrap_or_else(|p| p.into_inner());
            for lane in lanes.iter() {
                lane.clear_all();
            }
        }
    }
}

/// Builds a 142-byte Bluetooth DualSense `0x32` single-block haptics report carrying 32 stereo
/// 3 kHz signed-8-bit actuator frames, sealed with Sony's `0xA2` CRC-32.
pub fn bt_haptic_report_0x32(
    seq: u8,
    share_audio_seq: bool,
    samples: &[u8; HAPTICS_FRAMES * 2],
) -> [u8; PAIR_BYTES] {
    let mut report = [0u8; PAIR_BYTES];
    report[0] = 0x32;
    report[1] = if share_audio_seq {
        (seq & 0x0F) << 4
    } else {
        0
    };
    report[2] = 0x91;
    report[3] = 7;
    report[4] = 0xFE;
    report[9] = 0xFF;
    report[10] = seq;
    report[11] = 0x92;
    report[12] = (HAPTICS_FRAMES * 2) as u8;
    report[13..13 + HAPTICS_FRAMES * 2].copy_from_slice(samples);
    seal(&mut report);
    report
}

/// Speaker reports to send on one 10.67 ms Bluetooth tick: `base` (1, or 2 while pre-fill drains)
/// plus up to 2 catch-up reports for skipped/owed ticks, only when a whole report of real audio
/// is queued beyond those already counted (never emitting catch-up silence).
pub fn bt_reports_for_tick(base: usize, skipped_plus_owed: usize, queued_frames: usize) -> usize {
    let mut n = base;
    for _ in 0..skipped_plus_owed.min(2) {
        if queued_frames < (n + 1) * REPORT_FRAMES {
            break;
        }
        n += 1;
    }
    n
}

/// Mixes 512 stereo host frames to mono (since the DualSense speaker is mono), applies `gain`
/// (`0.0..=1.0`, for volume steps below Bluetooth firmware's `0x3D` floor), and resamples at
/// continuous `16:15` phase onto the 480 stereo frames one Opus packet takes.
pub fn prepare_bt_speaker_mono(
    speaker512: &[[i16; 2]; REPORT_FRAMES],
    gain: f32,
) -> [i16; OPUS_FRAMES * 2] {
    let mut mono_stereo = [[0i16; 2]; REPORT_FRAMES];
    let g = gain.clamp(0.0, 1.0);
    if g > 0.0 {
        for (dst, &[l, r]) in mono_stereo.iter_mut().zip(speaker512.iter()) {
            let avg = (i32::from(l) + i32::from(r)) / 2;
            let scaled = if (g - 1.0).abs() < f32::EPSILON {
                avg as i16
            } else {
                (avg as f32 * g)
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
            };
            *dst = [scaled, scaled];
        }
    }
    resample(&mono_stereo)
}

/// Pulls up to one Bluetooth report (`512` host frames) of haptics from `hap` and decimates it to
/// 32 signed-8-bit stereo frames at 3 kHz.
pub fn pull_bt_haptics(hap: &mut StereoRing, live: bool) -> [u8; HAPTICS_FRAMES * 2] {
    if !live || !hap.primed {
        return [0u8; HAPTICS_FRAMES * 2];
    }
    let mut host = [[0i16; 2]; REPORT_FRAMES];
    hap.pull_stereo(&mut host);
    decimate(&host)
}

/// Fills one 4-channel 240-frame USB ALSA period (`ch0/ch1` = speaker, `ch2/ch3` = haptics).
/// Called with `lane.inner` locked.
pub fn fill_usb_period(inner: &mut LaneInner, out4: &mut [i16; PERIOD_FRAMES * CHANNELS]) {
    out4.fill(0);

    inner.hap.trim_if_over(HAP_MAX_FRAMES, HAP_TARGET_FRAMES);
    if !inner.hap.primed && inner.hap.len() >= HAP_PRIME_FRAMES {
        inner.hap.primed = true;
    }
    if inner.hap.primed {
        inner.hap.pull_into_4ch(out4, PERIOD_FRAMES, 2);
        if inner.hap.is_empty() {
            inner.hap.primed = false;
        }
    }

    inner.spk.trim_if_over(SPK_MAX_FRAMES, SPK_TARGET_FRAMES);
    if !inner.spk.primed && inner.spk.len() >= SPK_PRIME_FRAMES {
        inner.spk.primed = true;
    }
    if inner.spk.primed {
        if inner.speaker_control.muted || inner.speaker_control.volume == 0 {
            inner.spk.drop_front(PERIOD_FRAMES);
        } else {
            inner.spk.pull_into_4ch(out4, PERIOD_FRAMES, 0);
        }
        if inner.spk.is_empty() {
            inner.spk.primed = false;
        }
    }
}

/// Spawns the dedicated USB ALSA audio writer thread for one DualSense controller (carries both
/// ch0/ch1 speaker and ch2/ch3 waveform haptics on `hw:N,0`, never touching TV audio).
pub fn spawn_usb_worker(
    slot: u8,
    card_label: String,
    lane: Arc<AudioLane>,
    open_sink: Box<dyn FnMut() -> Result<Box<dyn PcmSink>, String> + Send>,
    on_lost: Box<dyn Fn() + Send>,
) -> Option<JoinHandle<()>> {
    spawn_usb_worker_with_retry(slot, card_label, lane, open_sink, on_lost, USB_RETRY_OPEN)
}

fn spawn_usb_worker_with_retry(
    slot: u8,
    card_label: String,
    lane: Arc<AudioLane>,
    mut open_sink: Box<dyn FnMut() -> Result<Box<dyn PcmSink>, String> + Send>,
    on_lost: Box<dyn Fn() + Send>,
    retry_delay: Duration,
) -> Option<JoinHandle<()>> {
    lane.set_haptics_ready(true);
    lane.set_speaker_ready(true);
    std::thread::Builder::new()
        .name(format!("ds5-usb-audio-{slot}"))
        .spawn(move || {
            let mut sink: Option<Box<dyn PcmSink>> = None;
            let mut retry_after: Option<Instant> = None;
            let mut consecutive_failures = 0u32;
            let mut total_open_errors = 0u32;
            let mut total_write_errors = 0u32;
            let mut started_logged = false;
            let mut period = [0i16; PERIOD_FRAMES * CHANNELS];
            let stop_flag = Arc::clone(&lane.stop_flag);

            loop {
                let mut inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                if inner.stop {
                    break;
                }
                if sink.is_none() {
                    while !inner.stop && inner.hap.is_empty() && inner.spk.is_empty() {
                        inner = lane.wake.wait(inner).unwrap_or_else(|p| p.into_inner());
                    }
                    if inner.stop {
                        break;
                    }
                    if retry_after.is_some_and(|at| Instant::now() < at) {
                        inner.hap.reset_stream();
                        inner.spk.reset_stream();
                        continue;
                    }
                    drop(inner);
                    match open_sink() {
                        Ok(opened) => {
                            // Do NOT reset `consecutive_failures` here: only an actual
                            // `WriteOutcome::Written` proves the sink works end-to-end.
                            retry_after = None;
                            if !started_logged {
                                started_logged = true;
                                crate::logf!(
                                    "dualsense pad {slot}: USB audio started on {card_label}"
                                );
                            }
                            sink = Some(opened);
                        }
                        Err(e) => {
                            consecutive_failures += 1;
                            total_open_errors += 1;
                            let mut inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                            inner.hap.reset_stream();
                            inner.spk.reset_stream();
                            if consecutive_failures >= USB_MAX_CONSECUTIVE_FAILURES {
                                lane.set_haptics_ready(false);
                                lane.set_speaker_ready(false);
                                drop(inner);
                                crate::logf!(
                                    "dualsense pad {slot}: USB audio stopped on {card_label} after {consecutive_failures} consecutive errors (open_err {total_open_errors}, write_err {total_write_errors}, last: {e}); ordinary vibration stays on"
                                );
                                on_lost();
                                return;
                            }
                            retry_after = Some(Instant::now() + retry_delay);
                            continue;
                        }
                    }
                    inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                }

                let idle = inner
                    .last_push
                    .is_some_and(|at| Instant::now().saturating_duration_since(at) > USB_IDLE_CLOSE)
                    && inner.hap.is_empty()
                    && inner.spk.is_empty();
                if idle {
                    let (hap_rx, spk_rx, drop_c, trim, xruns) = (
                        inner.hap.rx_blocks,
                        inner.spk.rx_blocks,
                        inner.hap.dropped_blocks + inner.spk.dropped_blocks,
                        inner.hap.trimmed + inner.spk.trimmed,
                        inner.xruns,
                    );
                    inner.hap.rx_blocks = 0;
                    inner.spk.rx_blocks = 0;
                    inner.hap.dropped_blocks = 0;
                    inner.spk.dropped_blocks = 0;
                    inner.hap.trimmed = 0;
                    inner.spk.trimmed = 0;
                    inner.xruns = 0;
                    inner.hap.reset_stream();
                    inner.spk.reset_stream();
                    drop(inner);
                    if let Some(mut s) = sink.take() {
                        s.drop_pending();
                    }
                    started_logged = false;
                    crate::logf!(
                        "dualsense pad {slot}: USB audio idle: haptics rx {hap_rx}, speaker rx {spk_rx}, dropped {drop_c}, trimmed {trim}, xruns {xruns}"
                    );
                    continue;
                }

                fill_usb_period(&mut inner, &mut period);
                drop(inner);

                let write_res = sink
                    .as_mut()
                    .expect("sink open")
                    .write_period(&period, &stop_flag);
                match write_res {
                    Ok(WriteOutcome::Written) => {
                        consecutive_failures = 0;
                    }
                    Ok(WriteOutcome::RecoveredXrun) => {
                        let mut inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                        inner.xruns = inner.xruns.saturating_add(1);
                    }
                    Ok(WriteOutcome::Stopped) => break,
                    Err(e) => {
                        consecutive_failures += 1;
                        total_write_errors += 1;
                        sink = None;
                        let mut inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                        inner.xruns = inner.xruns.saturating_add(1);
                        inner.hap.reset_stream();
                        inner.spk.reset_stream();
                        if consecutive_failures >= USB_MAX_CONSECUTIVE_FAILURES {
                            lane.set_haptics_ready(false);
                            lane.set_speaker_ready(false);
                            drop(inner);
                            crate::logf!(
                                "dualsense pad {slot}: USB audio stopped on {card_label} after {consecutive_failures} consecutive errors (open_err {total_open_errors}, write_err {total_write_errors}, last: {e}); ordinary vibration stays on"
                            );
                            on_lost();
                            return;
                        }
                        retry_after = Some(Instant::now() + retry_delay);
                    }
                }
            }

            if let Some(mut s) = sink.take() {
                s.drop_pending();
            }
            let inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
            if inner.hap.rx_blocks > 0 || inner.spk.rx_blocks > 0 || inner.xruns > 0 {
                crate::logf!(
                    "dualsense pad {slot}: USB audio closed: haptics rx {}, speaker rx {}, dropped {}, trimmed {}, xruns {}",
                    inner.hap.rx_blocks,
                    inner.spk.rx_blocks,
                    inner.hap.dropped_blocks + inner.spk.dropped_blocks,
                    inner.hap.trimmed + inner.spk.trimmed,
                    inner.xruns
                );
            }
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_desktop_config::dualsense_reports::crc32;

    fn make_pcm(controller: u16, sequence: u32, frames: usize, sample: [i16; 2]) -> Pcm {
        let mut samples = Vec::with_capacity(frames * 4);
        for _ in 0..frames {
            samples.extend_from_slice(&sample[0].to_le_bytes());
            samples.extend_from_slice(&sample[1].to_le_bytes());
        }
        Pcm {
            controller,
            sequence,
            samples,
        }
    }

    #[test]
    fn bt_haptic_report_0x32_matches_recorded_layout_and_crc32() {
        let mut samples = [0u8; 64];
        samples[0] = 0x40;
        samples[1] = 0xC0;
        samples[62] = 0x7F;
        samples[63] = 0x80;

        let report_only_hap = bt_haptic_report_0x32(0x15, false, &samples);
        assert_eq!(report_only_hap.len(), PAIR_BYTES);
        assert_eq!(report_only_hap[0], 0x32);
        assert_eq!(report_only_hap[1], 0x00);
        assert_eq!(&report_only_hap[2..5], &[0x91, 7, 0xFE]);
        assert_eq!(&report_only_hap[9..13], &[0xFF, 0x15, 0x92, 64]);
        assert_eq!(&report_only_hap[13..77], &samples);
        let expected_crc = crc32(crc32(0, &[0xA2]), &report_only_hap[..138]);
        assert_eq!(
            u32::from_le_bytes(report_only_hap[138..142].try_into().unwrap()),
            expected_crc
        );

        let report_shared_seq = bt_haptic_report_0x32(0x15, true, &samples);
        assert_eq!(report_shared_seq[1], 0x50);
    }

    #[test]
    fn controller_audio_control_parses_speaker_volume_and_mute_only() {
        // Valid 0x5535 state update for pad 2: speaker volume 0x48, speaker mute bit 0x40 set.
        let payload = [1, 2, 2, 0, 0x20, 0x03, 0, 0x48, 0, 0, 0x01, 0x50];
        let parsed = parse_audio_control(&payload).expect("valid state update");
        assert_eq!(parsed.controller, 2);
        assert_eq!(parsed.speaker_volume, Some(0x48));
        assert_eq!(parsed.speaker_muted, Some(true));
        assert_eq!(parsed.mic_led, Some(1));

        // Negotiation reply (kind 3) produces no volume update.
        let neg = [1, 3, 0, 0, 1, 0, 0, 0];
        assert_eq!(parse_audio_control(&neg), None);

        // Out-of-range volume is clamped to 0x64.
        let loud = [1, 2, 0, 0, 0x20, 0x00, 0, 0xFF, 0, 0, 0, 0];
        assert_eq!(
            parse_audio_control(&loud).unwrap().speaker_volume,
            Some(0x64)
        );

        // Invalid controller slot or invalid flag bits are rejected.
        assert_eq!(
            parse_audio_control(&[1, 2, 16, 0, 0x20, 0, 0, 50, 0, 0, 0, 0]),
            None
        );
        assert_eq!(
            parse_audio_control(&[1, 2, 0, 0, 0x01, 0, 0, 50, 0, 0, 0, 0]),
            None
        );
    }

    #[test]
    fn ring_mixes_usb_speaker_ch0_ch1_and_haptics_ch2_ch3_and_respects_mute() {
        let mut inner = LaneInner {
            hap: StereoRing::new(),
            spk: StereoRing::new(),
            speaker_control: SpeakerControl::default(),
            last_push: None,
            stop: false,
            xruns: 0,
        };
        let t0 = Instant::now();
        // Silence while idle does not wake or queue.
        assert!(!inner.hap.offer(&make_pcm(0, 1, 240, [0, 0]), t0));
        assert!(inner.hap.is_empty());

        // Duplicate sequence is dropped.
        assert!(!inner.hap.offer(&make_pcm(0, 1, 240, [1000, -1000]), t0));
        assert_eq!(inner.hap.dropped_blocks, 1);

        // Prime haptics (480 frames) and speaker (1920 frames).
        assert!(inner.hap.offer(&make_pcm(0, 2, 240, [1234, -5678]), t0));
        assert!(inner.hap.offer(&make_pcm(0, 3, 240, [1234, -5678]), t0));
        for seq in 1..=8u32 {
            assert!(inner.spk.offer(&make_pcm(0, seq, 240, [400, -600]), t0));
        }

        let mut period = [0i16; PERIOD_FRAMES * CHANNELS];
        fill_usb_period(&mut inner, &mut period);
        assert_eq!(period[0], 400);
        assert_eq!(period[1], -600);
        assert_eq!(period[2], 1234);
        assert_eq!(period[3], -5678);

        // When speaker is muted, ch0/ch1 output silence while ch2/ch3 haptics keep playing.
        inner.speaker_control.muted = true;
        fill_usb_period(&mut inner, &mut period);
        assert_eq!(period[0], 0);
        assert_eq!(period[1], 0);
        assert_eq!(period[2], 1234);
        assert_eq!(period[3], -5678);
    }

    #[test]
    fn bt_reports_for_tick_caps_catchup_and_never_emits_silence() {
        assert_eq!(bt_reports_for_tick(1, 0, REPORT_FRAMES), 1);
        assert_eq!(bt_reports_for_tick(1, 3, REPORT_FRAMES * 4), 3);
        assert_eq!(bt_reports_for_tick(1, 3, REPORT_FRAMES * 2 - 1), 1);
        assert_eq!(bt_reports_for_tick(2, 2, REPORT_FRAMES * 5), 4);
    }

    #[test]
    fn bt_speaker_mono_mix_scales_gain_and_resamples_512_to_480() {
        let frames = [[2000i16, 4000i16]; REPORT_FRAMES];
        let full = prepare_bt_speaker_mono(&frames, 1.0);
        assert_eq!(full[0], 3000);
        assert_eq!(full[1], 3000);
        let half = prepare_bt_speaker_mono(&frames, 0.5);
        assert_eq!(half[0], 1500);
        assert_eq!(half[1], 1500);
        let muted = prepare_bt_speaker_mono(&frames, 0.0);
        assert!(muted.iter().all(|&s| s == 0));
    }

    struct FakeUsbSink {
        written: Arc<Mutex<Vec<Vec<i16>>>>,
    }

    impl PcmSink for FakeUsbSink {
        fn write_period(
            &mut self,
            interleaved: &[i16],
            _stop: &AtomicBool,
        ) -> Result<WriteOutcome, String> {
            self.written.lock().unwrap().push(interleaved.to_vec());
            std::thread::sleep(Duration::from_millis(2));
            Ok(WriteOutcome::Written)
        }

        fn drop_pending(&mut self) {}
    }

    #[test]
    fn hub_routes_haptics_and_speaker_independently_and_honors_audio_control() {
        let hub = DualSenseHub::new();
        let lane = Arc::new(AudioLane::new(None));
        hub.sync_slots(&[(0, Arc::clone(&lane))]);

        let written = Arc::new(Mutex::new(Vec::new()));
        let sink_log = Arc::clone(&written);
        let worker = spawn_usb_worker(
            0,
            "hw:2,0".into(),
            Arc::clone(&lane),
            Box::new(move || {
                Ok(Box::new(FakeUsbSink {
                    written: Arc::clone(&sink_log),
                }))
            }),
            Box::new(|| {}),
        )
        .expect("spawn usb worker");

        // Apply speaker volume 0x40 via 0x5535 before speaker blocks arrive.
        hub.apply_audio_control(&[1, 2, 0, 0, 0x20, 0, 0, 0x40, 0, 0, 0, 0]);
        assert_eq!(lane.speaker_control().volume, 0x40);
        assert!(!lane.speaker_control().muted);

        // Turn off haptics (e.g. Vibration Off) — speaker must still play!
        hub.set_haptics_allowed(false);
        for seq in 1..=10u32 {
            hub.push_speaker(&make_pcm(0, seq, 240, [3333, -4444]));
        }

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if written
                .lock()
                .unwrap()
                .iter()
                .any(|p| p.first() == Some(&3333) && p.get(1) == Some(&-4444))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            written
                .lock()
                .unwrap()
                .iter()
                .any(|p| p.first() == Some(&3333) && p.get(1) == Some(&-4444)),
            "USB speaker must play on ch0/ch1 even when haptics/vibration is off"
        );

        lane.stop();
        let _ = worker.join();
    }

    struct FailingWriteSink;

    impl PcmSink for FailingWriteSink {
        fn write_period(
            &mut self,
            _interleaved: &[i16],
            _stop: &AtomicBool,
        ) -> Result<WriteOutcome, String> {
            Err("snd_pcm_writei: No such device".into())
        }

        fn drop_pending(&mut self) {}
    }

    #[test]
    fn usb_worker_stops_after_three_write_failures_even_when_reopen_succeeds() {
        let lane = Arc::new(AudioLane::new(None));
        let opens = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let lost = Arc::new(AtomicBool::new(false));
        let opens_c = Arc::clone(&opens);
        let lost_c = Arc::clone(&lost);

        let worker = spawn_usb_worker_with_retry(
            0,
            "hw:2,0".into(),
            Arc::clone(&lane),
            Box::new(move || {
                opens_c.fetch_add(1, Ordering::AcqRel);
                Ok(Box::new(FailingWriteSink))
            }),
            Box::new(move || lost_c.store(true, Ordering::Release)),
            Duration::from_millis(5),
        )
        .expect("spawn usb worker");

        let mut seq = 1u32;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !lost.load(Ordering::Acquire) && Instant::now() < deadline {
            lane.push_haptics(&make_pcm(0, seq, 240, [2000, -2000]));
            seq += 1;
            std::thread::sleep(Duration::from_millis(4));
        }

        worker.join().expect("usb worker exits after 3 failures");
        assert!(lost.load(Ordering::Acquire), "on_lost must fire");
        assert_eq!(
            opens.load(Ordering::Acquire),
            USB_MAX_CONSECUTIVE_FAILURES,
            "reopen must stop after exactly 3 consecutive write failures"
        );
        assert!(!lane.haptics_ready());
        assert!(!lane.speaker_ready());
    }
}
