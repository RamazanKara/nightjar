//! DualSense fine vibration (waveform haptics `0x5601`) rings, slot hub, Bluetooth `0x32` report
//! builder, and USB ALSA playback loop for LG webOS TVs.
//!
//! `DualSenseHub` lets the stream control thread push incoming PCM blocks directly into each
//! controller's ring without waking or blocking the UI/render thread.
//!
//! Ported in part from Aurora TV (`dualsense_audio.c`, GuiDev1994/aurora-tv, GPL-3.0; Bluetooth
//! `0x32` single-block layout follows SAxense by Sdore / Egor Vorontsov), changed by Rubylight,
//! 2027-01-02: reuses `nightjar_desktop_config::dualsense_reports::{decimate, seal}`, routes
//! directly from `EventListener` to per-pad rings, supports `OnePlayer` fan-out and player-order
//! swaps, and keeps ordinary SDL rumble suppressed only while live waveform haptics play.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_core::control::haptics::Pcm;
use nightjar_desktop_config::dualsense_reports::{
    HAPTICS_FRAMES, PAIR_BYTES, REPORT_FRAMES, decimate, seal,
};

use super::usb_audio::{CHANNELS, PERIOD_FRAMES, PcmSink, WriteOutcome};

/// Stereo frame capacity of each audio ring (400 ms at 48 kHz).
pub const RING_FRAMES: usize = 19_200;

/// USB haptics prime (10 ms), trim cap (60 ms), and trim target (20 ms).
pub const HAP_PRIME_FRAMES: usize = 480;
pub const HAP_MAX_FRAMES: usize = 2_880;
pub const HAP_TARGET_FRAMES: usize = 960;

/// Bluetooth haptics prime: two 10.67 ms reports (host blocks arrive every 5 ms).
pub const BT_HAP_PRIME_FRAMES: usize = REPORT_FRAMES * 2;
/// Waveform owns the voice coils until this long after the last non-zero block.
pub const HAP_ACTIVE_HOLD: Duration = Duration::from_millis(120);
/// Close an idle USB ALSA card after this long without packets.
const USB_IDLE_CLOSE: Duration = Duration::from_millis(1_500);
/// Wait before retrying a failed USB ALSA open.
const USB_RETRY_OPEN: Duration = Duration::from_millis(1_000);
/// Consecutive USB ALSA open failures before falling back to ordinary SDL rumble.
const USB_MAX_OPEN_FAILURES: u32 = 3;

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

        let mut chunks = pcm.samples.chunks_exact(4);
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
        for chunk in chunks {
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

/// Shared audio/haptics state for one DualSense pad (USB or Bluetooth).
pub struct AudioLane {
    pub inner: Mutex<LaneInner>,
    pub wake: Condvar,
    /// Optional external condvar to notify when frames arrive (used by the unified Bluetooth
    /// worker so it shares one wake-up point with its `0x31` mailbox).
    external_wake: Option<Arc<Condvar>>,
    haptics_ready: AtomicBool,
    stop_flag: Arc<AtomicBool>,
}

pub struct LaneInner {
    pub hap: StereoRing,
    pub last_push: Option<Instant>,
    pub stop: bool,
    pub xruns: u32,
}

impl AudioLane {
    pub fn new(external_wake: Option<Arc<Condvar>>) -> Self {
        Self {
            inner: Mutex::new(LaneInner {
                hap: StereoRing::new(),
                last_push: None,
                stop: false,
                xruns: 0,
            }),
            wake: Condvar::new(),
            external_wake,
            haptics_ready: AtomicBool::new(false),
            stop_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn set_haptics_ready(&self, ready: bool) {
        self.haptics_ready.store(ready, Ordering::Release);
    }

    pub fn haptics_ready(&self) -> bool {
        self.haptics_ready.load(Ordering::Acquire)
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
                ext.notify_one();
            }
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

    pub fn stop(&self) {
        self.haptics_ready.store(false, Ordering::Release);
        self.stop_flag.store(true, Ordering::Release);
        {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.stop = true;
            inner.hap.reset_stream();
        }
        self.wake.notify_all();
        if let Some(ext) = &self.external_wake {
            ext.notify_all();
        }
    }
}

/// Process-local controller audio router shared between `Pads` (UI thread) and `stream::EventListener`
/// (network/control thread) so incoming `0x5601` haptics PCM never wakes the UI loop.
pub struct DualSenseHub {
    slots: [Mutex<Vec<Arc<AudioLane>>>; 16],
    haptics_allowed: AtomicBool,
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
        }
    }

    /// Updates whether waveform haptics may play (false when Vibration is Off, Control Center is
    /// open, app is in background, or Controllers are Off). Clears rings immediately when disabled.
    pub fn set_haptics_allowed(&self, allowed: bool) {
        let prev = self.haptics_allowed.swap(allowed, Ordering::AcqRel);
        if prev && !allowed {
            self.clear_all();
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

    /// Whether any DualSense lane bound to `slot` currently has live waveform haptics playing.
    pub fn haptics_active(&self, slot: u8, now: Instant) -> bool {
        if !self.haptics_allowed.load(Ordering::Acquire) {
            return false;
        }
        let Some(bucket) = self.slots.get(usize::from(slot)) else {
            return false;
        };
        let lanes = bucket.lock().unwrap_or_else(|p| p.into_inner());
        lanes.iter().any(|lane| lane.haptics_active(now))
    }

    /// Clears queued audio/haptics on all slots (stream end or feedback pause).
    pub fn clear_all(&self) {
        for slot in &self.slots {
            let lanes = slot.lock().unwrap_or_else(|p| p.into_inner());
            for lane in lanes.iter() {
                lane.clear_haptics();
            }
        }
    }
}

/// Builds a 142-byte Bluetooth DualSense `0x32` single-block haptics report carrying 32 stereo
/// 3 kHz signed-8-bit actuator frames, sealed with Sony's `0xA2` CRC-32.
///
/// Follows Aurora TV / SAxense: header byte 1 stays `0` when speaker `0x36` is inactive and
/// tracks the shared 4-bit audio sequence when `0x36` is active.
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

/// Fills one 4-channel 240-frame USB ALSA period (`ch2/ch3` = haptics, `ch0/ch1` = silence in
/// Part 2). Called with `lane.inner` locked.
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
}

/// Spawns the dedicated USB ALSA audio writer thread for one DualSense controller.
pub fn spawn_usb_worker(
    slot: u8,
    card_label: String,
    lane: Arc<AudioLane>,
    mut open_sink: Box<dyn FnMut() -> Result<Box<dyn PcmSink>, String> + Send>,
    on_lost: Box<dyn Fn() + Send>,
) -> Option<JoinHandle<()>> {
    lane.set_haptics_ready(true);
    std::thread::Builder::new()
        .name(format!("ds5-usb-audio-{slot}"))
        .spawn(move || {
            let mut sink: Option<Box<dyn PcmSink>> = None;
            let mut retry_after: Option<Instant> = None;
            let mut open_failures = 0u32;
            let mut period = [0i16; PERIOD_FRAMES * CHANNELS];
            let stop_flag = Arc::clone(&lane.stop_flag);

            loop {
                let mut inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                if inner.stop {
                    break;
                }
                if sink.is_none() {
                    while !inner.stop && inner.hap.is_empty() {
                        inner = lane.wake.wait(inner).unwrap_or_else(|p| p.into_inner());
                    }
                    if inner.stop {
                        break;
                    }
                    if retry_after.is_some_and(|at| Instant::now() < at) {
                        inner.hap.reset_stream();
                        continue;
                    }
                    drop(inner);
                    match open_sink() {
                        Ok(opened) => {
                            open_failures = 0;
                            retry_after = None;
                            crate::logf!(
                                "dualsense pad {slot}: USB audio started on {card_label}"
                            );
                            sink = Some(opened);
                        }
                        Err(e) => {
                            open_failures += 1;
                            crate::logf!(
                                "dualsense pad {slot}: USB audio open failed on {card_label} ({e})"
                            );
                            let mut inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                            inner.hap.reset_stream();
                            if open_failures >= USB_MAX_OPEN_FAILURES {
                                lane.set_haptics_ready(false);
                                drop(inner);
                                crate::logf!(
                                    "dualsense pad {slot}: USB fine vibration stopped after open errors; ordinary vibration stays on"
                                );
                                on_lost();
                                return;
                            }
                            retry_after = Some(Instant::now() + USB_RETRY_OPEN);
                            continue;
                        }
                    }
                    inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                }

                let idle = inner
                    .last_push
                    .is_some_and(|at| Instant::now().saturating_duration_since(at) > USB_IDLE_CLOSE)
                    && inner.hap.is_empty();
                if idle {
                    let (rx, drop_c, trim, xruns) = (
                        inner.hap.rx_blocks,
                        inner.hap.dropped_blocks,
                        inner.hap.trimmed,
                        inner.xruns,
                    );
                    inner.hap.rx_blocks = 0;
                    inner.hap.dropped_blocks = 0;
                    inner.hap.trimmed = 0;
                    inner.xruns = 0;
                    inner.hap.reset_stream();
                    drop(inner);
                    if let Some(mut s) = sink.take() {
                        s.drop_pending();
                    }
                    crate::logf!(
                        "dualsense pad {slot}: USB audio idle: haptics rx {rx}, dropped {drop_c}, trimmed {trim}, xruns {xruns}"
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
                    Ok(WriteOutcome::Written) => {}
                    Ok(WriteOutcome::RecoveredXrun) => {
                        let mut inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                        inner.xruns = inner.xruns.saturating_add(1);
                    }
                    Ok(WriteOutcome::Stopped) => break,
                    Err(e) => {
                        crate::logf!(
                            "dualsense pad {slot}: USB audio write failed on {card_label} ({e})"
                        );
                        sink = None;
                        retry_after = Some(Instant::now() + USB_RETRY_OPEN);
                        let mut inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
                        inner.xruns = inner.xruns.saturating_add(1);
                        inner.hap.reset_stream();
                    }
                }
            }

            if let Some(mut s) = sink.take() {
                s.drop_pending();
            }
            let inner = lane.inner.lock().unwrap_or_else(|p| p.into_inner());
            if inner.hap.rx_blocks > 0 || inner.xruns > 0 {
                crate::logf!(
                    "dualsense pad {slot}: USB audio closed: haptics rx {}, dropped {}, trimmed {}, xruns {}",
                    inner.hap.rx_blocks,
                    inner.hap.dropped_blocks,
                    inner.hap.trimmed,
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
    fn ring_deduplicates_sequence_ignores_idle_silence_and_routes_to_usb_ch2_ch3() {
        let mut inner = LaneInner {
            hap: StereoRing::new(),
            last_push: None,
            stop: false,
            xruns: 0,
        };
        let t0 = Instant::now();
        // Silence while idle does not wake or queue.
        assert!(!inner.hap.offer(&make_pcm(0, 1, 240, [0, 0]), t0));
        assert!(inner.hap.is_empty());
        assert!(!inner.hap.is_active(t0, HAP_ACTIVE_HOLD));

        // Duplicate/older sequence is dropped.
        assert!(!inner.hap.offer(&make_pcm(0, 1, 240, [1000, -1000]), t0));
        assert_eq!(inner.hap.dropped_blocks, 1);

        // Two 240-frame blocks prime the 480-frame USB haptics queue.
        assert!(inner.hap.offer(&make_pcm(0, 2, 240, [1234, -5678]), t0));
        assert!(inner.hap.offer(&make_pcm(0, 3, 240, [1234, -5678]), t0));
        assert!(inner.hap.is_active(t0, HAP_ACTIVE_HOLD));

        let mut period = [0i16; PERIOD_FRAMES * CHANNELS];
        fill_usb_period(&mut inner, &mut period);
        // ch0/ch1 stay silent (speaker), ch2/ch3 carry the voice-coil samples.
        assert_eq!(period[0], 0);
        assert_eq!(period[1], 0);
        assert_eq!(period[2], 1234);
        assert_eq!(period[3], -5678);
        assert_eq!(period[(PERIOD_FRAMES - 1) * 4 + 2], 1234);
        assert_eq!(period[(PERIOD_FRAMES - 1) * 4 + 3], -5678);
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
    fn hub_routes_haptics_to_usb_worker_and_suppresses_when_disallowed() {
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

        hub.push_haptics(&make_pcm(0, 1, 240, [9000, -9000]));
        hub.push_haptics(&make_pcm(0, 2, 240, [9000, -9000]));
        assert!(hub.haptics_active(0, Instant::now()));

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if written
                .lock()
                .unwrap()
                .iter()
                .any(|p| p.get(2) == Some(&9000) && p.get(3) == Some(&-9000))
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
                .any(|p| p.get(2) == Some(&9000) && p.get(3) == Some(&-9000)),
            "USB worker must play waveform haptics on channels 2 and 3"
        );

        // Disallowing haptics (e.g. Vibration Off or Control Center open) clears active state.
        hub.set_haptics_allowed(false);
        assert!(!hub.haptics_active(0, Instant::now()));

        lane.stop();
        let _ = worker.join();
    }
}
