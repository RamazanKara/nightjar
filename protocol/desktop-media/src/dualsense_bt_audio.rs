//! A DualSense's speaker and haptics over Bluetooth (Windows, Linux and macOS): Sony's 398-byte
//! output report 0x36, one per 10.67 ms, carrying 512 host frames of speaker audio as a
//! 480-frame stereo Opus packet and, while a haptics stream plays, 32 signed stereo frames of
//! actuator samples at 3 kHz. The microphone stays off.
//!
//! The report layout, the 512-to-480 resampling and the Opus settings are ported from Nonary's
//! moonlight-qt fork (https://github.com/Nonary/moonlight-qt, GPL-3.0-or-later, Chase Payne),
//! `app/streaming/input/dualsensebtaudio.h` at commit b72d0c2, whose protocol research is
//! mrFunkill's decky-dualsense-wired (`research/FINDINGS.md`). The checksum is the standard
//! CRC-32 over the Bluetooth output seed byte 0xA2 and the report, written here independently.
//! macOS transport handling (non-exclusive IOKit HID access via SDL3 hidapi, Bluetooth DualSense
//! enumeration fallback when GameController/MFI owns the pad, feature report 0x05 enhanced-mode
//! warm-up, and bounded input-queue draining) builds on the DualSense Bluetooth HID research in
//! Moonlight V+ PC (https://github.com/qiin2333/moonlight-qt, GPL-3.0, PRs #250/#316/#334).
//!
//! macOS gets only about 45 reports a second out to the controller, however small they are, where
//! one block of haptics per report needs 94. While haptics play without speaker sound they
//! therefore go there two blocks at a time in the 142-byte report 0x32 ([`pair_report`]). The
//! finding, the measurements and the idea to pair blocks in this report are Benja444's
//! (https://github.com/RamazanKara/nightjar/issues/540), who took the double block from P5M for
//! Mac's report 0x39 by beecrepaldi-afk (https://github.com/beecrepaldi-afk/P5M-mac, AGPL-3.0).
//! The layout with the audio control in front is a fact read from awalol's DS5Dongle
//! (https://github.com/awalol/DS5Dongle, MIT, `src/audio.cpp` at commit eccac8c), and the flag for
//! two blocks is also in decky-dualsense-wired's findings. No code of these was copied. Linux and
//! Windows take all 94 reports and keep the single block.
//!
//! [`BtAudio::open`] opens a HID handle of its own on the controller, warms it up on the worker
//! thread, probes with a silent report and then sends reports while speaker or haptics samples
//! arrive, so SDL keeps the controller's input, rumble, lights and triggers. A silent controller
//! gets no reports. Writes failing for about a second in a row stop the worker, which
//! [`BtAudio::alive`] then tells; dropping a [`BtAudio`] never waits for a write in progress.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_core::control::haptics::Pcm;
use sdl3_sys::everything::*;

use crate::stream::pipeline::lock;

/// One report: the bytes the controller takes.
pub const REPORT_BYTES: usize = 398;
/// The report with two blocks of haptics and no speaker sound: the bytes the controller takes.
pub const PAIR_BYTES: usize = 142;
/// Sony Interactive Entertainment USB/Bluetooth HID vendor ID.
pub const SONY_VENDOR_ID: u16 = 0x054C;
/// DualSense wireless controller product ID.
pub const DUALSENSE_PRODUCT_ID: u16 = 0x0CE6;
/// DualSense Edge wireless controller product ID.
pub const DUALSENSE_EDGE_PRODUCT_ID: u16 = 0x0DF2;
/// DualSense Bluetooth calibration feature report ID; reading it switches a Bluetooth DualSense
/// from basic report 0x01 into enhanced report mode (0x31..0x39).
pub const FEATURE_REPORT_CALIBRATION: u8 = 0x05;
/// Full size of DualSense Bluetooth feature report 0x05 (ID + 36-byte calibration + CRC-32).
pub const FEATURE_REPORT_CALIBRATION_BYTES: usize = 41;
/// HID Usage Page: Generic Desktop Controls.
pub const HID_USAGE_PAGE_GENERIC_DESKTOP: u16 = 0x01;
/// HID Usage: Gamepad (0x05) and Joystick (0x04).
pub const HID_USAGE_GAMEPAD: u16 = 0x05;
pub const HID_USAGE_JOYSTICK: u16 = 0x04;
/// Host frames (48 kHz stereo) per report.
pub const REPORT_FRAMES: usize = 512;

/// Whether `os` (`std::env::consts::OS`) supports DualSense speaker and haptics over Bluetooth.
pub fn supports_bt_audio_os(os: &str) -> bool {
    matches!(os, "windows" | "linux" | "macos")
}

/// Whether a PlayStation 5 gamepad's OS, connection state, and HID path eligibility qualify for
/// Bluetooth DualSense speaker and haptics audio.
///
/// On Windows and Linux, SDL's HIDAPI driver always reports `SDL_JOYSTICK_CONNECTION_WIRELESS`.
/// On macOS, SDL's MFI/GameController and IOKit joystick drivers leave `connection_state` as
/// `SDL_JOYSTICK_CONNECTION_UNKNOWN` and expose no HID path, so `UNKNOWN` without a HID path is
/// admitted on macOS and then verified against `SDL_HID_API_BUS_BLUETOOTH` during fallback
/// enumeration.
pub fn supports_bt_audio_connection(
    os: &str,
    connection: SDL_JoystickConnectionState,
    has_hid_path: bool,
) -> bool {
    if !supports_bt_audio_os(os) {
        return false;
    }
    connection == SDL_JOYSTICK_CONNECTION_WIRELESS
        || (os == "macos" && !has_hid_path && connection == SDL_JOYSTICK_CONNECTION_UNKNOWN)
}

/// Whether `pid` is a known Sony DualSense or DualSense Edge product ID.
pub fn is_dualsense_pid(pid: u16) -> bool {
    matches!(pid, DUALSENSE_PRODUCT_ID | DUALSENSE_EDGE_PRODUCT_ID)
}

/// Normalizes a controller serial/MAC string for cross-driver matching (strips `:`, `-`, and
/// whitespace; lowercases ASCII characters).
pub fn normalize_serial(serial: &str) -> String {
    serial
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | ' ' | '\t'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Snapshot of a HID device discovered via `SDL_hid_enumerate` for pure Bluetooth DualSense
/// matching (primarily used on macOS when `SDL_GetGamepadPath` is null under MFI/GameController).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidCandidate {
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial: Option<String>,
    pub usage_page: u16,
    pub usage: u16,
    pub is_bluetooth: bool,
}

/// Selects the best matching Bluetooth DualSense HID path from `candidates`.
///
/// Filters to Sony Bluetooth DualSense devices (never matching wired USB endpoints), prefers
/// Generic Desktop Gamepad/Joystick collections, and matches `target_serial` after normalization
/// when present. Without a serial, prefers an exact `target_pid` match when available (falling
/// back to the full Bluetooth DualSense pool because macOS MFI/GameController synthesizes
/// `0x0CE6` for DualSense Edge `0x0DF2`) and selects only when unambiguous so multi-controller
/// setups never route audio to the wrong pad.
pub fn select_bt_hid_path(
    candidates: &[HidCandidate],
    target_vid: u16,
    target_pid: u16,
    target_serial: Option<&str>,
) -> Option<String> {
    let bt_dualsense: Vec<&HidCandidate> = candidates
        .iter()
        .filter(|c| {
            c.is_bluetooth
                && !c.path.is_empty()
                && c.vendor_id == SONY_VENDOR_ID
                && (is_dualsense_pid(c.product_id)
                    || (target_vid == SONY_VENDOR_ID
                        && target_pid != 0
                        && c.product_id == target_pid))
        })
        .collect();
    if bt_dualsense.is_empty() {
        return None;
    }

    let gamepad_collections: Vec<&HidCandidate> = bt_dualsense
        .iter()
        .copied()
        .filter(|c| {
            c.usage_page == HID_USAGE_PAGE_GENERIC_DESKTOP
                && matches!(c.usage, HID_USAGE_GAMEPAD | HID_USAGE_JOYSTICK)
        })
        .collect();
    let pool = if gamepad_collections.is_empty() {
        bt_dualsense
    } else {
        gamepad_collections
    };

    let wanted_serial = target_serial
        .map(normalize_serial)
        .filter(|s| !s.is_empty());
    if let Some(wanted) = wanted_serial {
        let serial_matches: Vec<&HidCandidate> = pool
            .iter()
            .copied()
            .filter(|c| {
                c.serial
                    .as_deref()
                    .map(normalize_serial)
                    .is_some_and(|s| s == wanted)
            })
            .collect();
        if let Some(exact) = serial_matches
            .iter()
            .find(|c| target_vid == SONY_VENDOR_ID && target_pid != 0 && c.product_id == target_pid)
        {
            return Some(exact.path.clone());
        }
        return serial_matches.first().map(|c| c.path.clone());
    }

    let pid_pool: Vec<&HidCandidate> = if target_vid == SONY_VENDOR_ID && target_pid != 0 {
        let exact: Vec<&HidCandidate> = pool
            .iter()
            .copied()
            .filter(|c| c.product_id == target_pid)
            .collect();
        if exact.is_empty() { pool } else { exact }
    } else {
        pool
    };

    (pid_pool.len() == 1).then(|| pid_pool[0].path.clone())
}
/// How often a report goes: 512 frames at 48 kHz.
pub const PERIOD: Duration = Duration::from_nanos(10_666_667);
const OPUS_FRAMES: usize = 480;
const OPUS_BYTES: usize = 200;
const HAPTICS_FRAMES: usize = 32;
/// Frames a stream holds before it starts, against the host's 5 ms blocks arriving unevenly.
const START_FRAMES: usize = 768;
/// Frames a stream holds at most; past it, it drops back to [`START_FRAMES`].
const MAX_FRAMES: usize = 1536;
/// Host frames two blocks of haptics take.
const PAIR_FRAMES: usize = 2 * REPORT_FRAMES;
/// Frames a stream that goes in pairs holds at most (43 ms), as far above what it needs as
/// [`MAX_FRAMES`] is; past it, it drops back to one pair.
const MAX_PAIR_FRAMES: usize = PAIR_FRAMES + MAX_FRAMES - START_FRAMES;
/// How soon a pair whose second block is still on its way is looked for again.
const PAIR_POLL: Duration = Duration::from_millis(2);
/// How many pairs a controller that never took one may refuse before it gets single blocks.
const PAIR_TRIES: u32 = 3;
/// Idle gap after which a short `< START_FRAMES` tail flushes instead of staying stranded.
const TAIL_FLUSH: Duration = Duration::from_millis(16);
/// Short linear fade-out length (~2 ms at 48 kHz) applied on underrun/tail.
const TAIL_FADE_FRAMES: usize = 96;
/// A stream with no sound for this long sends no more reports.
const IDLE: Duration = Duration::from_millis(100);
/// How long writes may fail in a row, a Bluetooth link busy for a moment, before the worker
/// stops. One write can wait about this long on Windows before it fails.
const GIVE_UP: Duration = Duration::from_secs(1);

/// Workers not yet ended, each closing its HID handle on the way out.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Waits at most `limit` for the workers of dropped [`BtAudio`]s to close their HID handles, so
/// none is inside a write when SDL quits.
pub fn settle(limit: Duration) {
    let deadline = Instant::now() + limit;
    while RUNNING.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Precomputed slice-by-4 IEEE 802.3 CRC-32 lookup tables (reflected polynomial `0xEDB8_8320`).
const CRC32_TABLES: [[u32; 256]; 4] = {
    let mut tables = [[0u32; 256]; 4];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1));
            bit += 1;
        }
        tables[0][i] = c;
        i += 1;
    }
    let mut t = 1usize;
    while t < 4 {
        let mut j = 0usize;
        while j < 256 {
            let prev = tables[t - 1][j];
            tables[t][j] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            j += 1;
        }
        t += 1;
    }
    tables
};

/// The standard CRC-32 (IEEE 802.3, reflected) of `bytes`, continuing from `crc`.
fn crc32(mut crc: u32, bytes: &[u8]) -> u32 {
    crc = !crc;
    let (chunks, tail) = bytes.as_chunks::<4>();
    let [t0, t1, t2, t3] = &CRC32_TABLES;
    for &chunk in chunks {
        crc ^= u32::from_le_bytes(chunk);
        crc = t3[(crc & 0xFF) as usize]
            ^ t2[((crc >> 8) & 0xFF) as usize]
            ^ t1[((crc >> 16) & 0xFF) as usize]
            ^ t0[(crc >> 24) as usize];
    }
    for &byte in tail {
        crc = (crc >> 8) ^ t0[((crc ^ u32::from(byte)) & 0xFF) as usize];
    }
    !crc
}

/// Precomputed CRC-32 of the single-byte Bluetooth output report seed `[0xA2]`.
const BT_OUTPUT_SEED_CRC: u32 = !(0xFFFF_FFFFu32 >> 8 ^ CRC32_TABLES[0][(0xFF ^ 0xA2) as usize]);

/// Writes the report's checksum into its last four bytes: CRC-32 of the Bluetooth output seed
/// 0xA2 and everything before them, little-endian.
pub fn seal(report: &mut [u8]) {
    let body = report.len() - 4;
    let crc = crc32(BT_OUTPUT_SEED_CRC, &report[..body]);
    report[body..].copy_from_slice(&crc.to_le_bytes());
}

/// Report 0x36 with `opus` as its speaker packet and `haptics`, if any, as its actuator frames.
/// `report` counts reports (its low four bits are sent), `audio` counts audio packets.
pub fn report(
    report: u8,
    audio: u8,
    opus: &[u8; OPUS_BYTES],
    haptics: Option<&[u8; 64]>,
) -> [u8; REPORT_BYTES] {
    let mut out = [0u8; REPORT_BYTES];
    out[0] = 0x36;
    out[1] = (report & 15) << 4;
    // Audio configuration: speaker on, microphone capture off.
    out[2..5].copy_from_slice(&[0x91, 7, 0xFE]);
    out[5..10].fill(0x30);
    out[10] = audio;
    // Output state: only the speaker volume and audio routing; SDL keeps the rest.
    out[11..15].copy_from_slice(&[0x90, 63, 0xA0, 0x80]);
    out[18] = 0x64;
    out[20] = 0x30;
    out[50] = 0x02;
    let mut at = 76;
    if let Some(haptics) = haptics {
        out[at..at + 2].copy_from_slice(&[0x92, 64]);
        out[at + 2..at + 66].copy_from_slice(haptics);
        at += 66;
    }
    out[at..at + 2].copy_from_slice(&[0x93, OPUS_BYTES as u8]);
    out[at + 2..at + 2 + OPUS_BYTES].copy_from_slice(opus);
    seal(&mut out);
    out
}

/// Report 0x32 with two consecutive blocks of actuator frames behind a short audio control
/// (microphone off, the same buffer as report 0x36 asks for). `audio` counts blocks, so it goes
/// up by two. It carries no output state: speaker, lights and triggers stay as they are.
fn pair_report(report: u8, audio: u8, blocks: [&[u8; 64]; 2]) -> [u8; PAIR_BYTES] {
    let mut out = [0u8; PAIR_BYTES];
    out[0] = 0x32;
    out[1] = (report & 15) << 4;
    out[2..8].copy_from_slice(&[0x91, 4, 0x66, 0x30, 0x30, audio]);
    // Bit 0x40 says two blocks follow; the length stays that of one.
    out[8..10].copy_from_slice(&[0xD2, 64]);
    out[10..74].copy_from_slice(blocks[0]);
    out[74..138].copy_from_slice(blocks[1]);
    seal(&mut out);
    out
}

/// 512 stereo frames resampled onto the 480 one Opus packet holds at exact
/// continuous `16:15` phase (`512 / 480 = 16 / 15`), so consecutive 512-frame
/// blocks advance by exact `16/15` input frames across block boundaries without
/// an endpoint-pinned phase reset.
pub fn resample(frames: &[[i16; 2]; REPORT_FRAMES]) -> [i16; OPUS_FRAMES * 2] {
    #[inline(always)]
    fn interp(a: i16, b: i16, num: i32) -> i16 {
        let sum = i32::from(a) * (15 - num) + i32::from(b) * num;
        // Exact for every `sum` in `-491_520..=491_505` (15 * i16::MIN..=15 * i16::MAX):
        // shifting by `32768 * 15 + 7` turns signed round-half-away-from-zero division by 15 into
        // branchless unsigned 32-bit exact reciprocal division (`4369 * 15 == 65535`).
        let x = ((sum + 491_527) as u32).wrapping_mul(4369);
        let q = x.wrapping_add(x >> 16).wrapping_add(1) >> 16;
        (q as i32 - 32768) as i16
    }

    let mut out = [std::mem::MaybeUninit::<i16>::uninit(); OPUS_FRAMES * 2];
    // 512 = 32 * 16 input frames -> 480 = 32 * 15 output frames. Within each 16->15 block,
    // `k * 16 = k * 15 + k` for `k in 0..15`, so index is `k` and fractional weight is `k / 15`
    // with zero runtime division/remainder.
    for (src, dst) in frames
        .as_chunks::<16>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<30>().0.iter_mut())
    {
        dst[0].write(src[0][0]);
        dst[1].write(src[0][1]);
        for k in 1..15 {
            let weight = k as i32;
            dst[k * 2].write(interp(src[k][0], src[k + 1][0], weight));
            dst[k * 2 + 1].write(interp(src[k][1], src[k + 1][1], weight));
        }
    }
    // SAFETY: all 32 * 30 = 960 elements of `out` were written above.
    unsafe {
        std::mem::transmute::<[std::mem::MaybeUninit<i16>; OPUS_FRAMES * 2], [i16; OPUS_FRAMES * 2]>(
            out,
        )
    }
}

/// 512 actuator frames at 48 kHz as the 32 signed 8-bit stereo frames at 3 kHz a report
/// carries: each the mean of its 16.
pub fn decimate(frames: &[[i16; 2]; REPORT_FRAMES]) -> [u8; HAPTICS_FRAMES * 2] {
    let mut out = [0u8; HAPTICS_FRAMES * 2];
    let step = REPORT_FRAMES / HAPTICS_FRAMES;
    for (i, group) in frames.chunks_exact(step).enumerate() {
        for channel in 0..2 {
            let sum: i32 = group.iter().map(|frame| i32::from(frame[channel])).sum();
            out[i * 2 + channel] = ((sum / step as i32) >> 8) as i8 as u8;
        }
    }
    out
}

unsafe extern "C" {
    fn opus_encoder_create(
        rate: i32,
        channels: i32,
        application: i32,
        error: *mut i32,
    ) -> *mut c_void;
    fn opus_encoder_destroy(encoder: *mut c_void);
    fn opus_encoder_ctl(encoder: *mut c_void, request: i32, ...) -> i32;
    fn opus_encode(
        encoder: *mut c_void,
        pcm: *const i16,
        frames: i32,
        data: *mut u8,
        length: i32,
    ) -> i32;
}

const OPUS_APPLICATION_RESTRICTED_LOWDELAY: i32 = 2051;
const OPUS_SET_BITRATE: i32 = 4002;
const OPUS_SET_VBR: i32 = 4006;
const OPUS_SET_BANDWIDTH: i32 = 4008;
const OPUS_SET_COMPLEXITY: i32 = 4010;
const OPUS_SET_FORCE_CHANNELS: i32 = 4022;
const OPUS_BANDWIDTH_FULLBAND: i32 = 1105;

/// The controller's decoder's stream: 48 kHz stereo, 160 kb/s constant, so 480 frames are
/// always 200 bytes.
struct Opus(NonNull<c_void>);

// SAFETY: an Opus encoder is plain memory, used by one thread at a time.
unsafe impl Send for Opus {}

impl Opus {
    fn new() -> Result<Self, String> {
        let mut error = 0;
        // SAFETY: valid arguments; the result is checked.
        let raw = unsafe {
            opus_encoder_create(48_000, 2, OPUS_APPLICATION_RESTRICTED_LOWDELAY, &mut error)
        };
        let encoder = NonNull::new(raw)
            .map(Self)
            .ok_or_else(|| format!("speaker encoder failed ({error})"))?;
        for (request, value) in [
            (OPUS_SET_BITRATE, 160_000),
            (OPUS_SET_VBR, 0),
            (OPUS_SET_FORCE_CHANNELS, 2),
            (OPUS_SET_BANDWIDTH, OPUS_BANDWIDTH_FULLBAND),
            (OPUS_SET_COMPLEXITY, 4),
        ] {
            // SAFETY: a live encoder; each request takes one i32.
            let result = unsafe { opus_encoder_ctl(encoder.0.as_ptr(), request, value) };
            if result != 0 {
                return Err(format!(
                    "speaker encoder setting {request} failed ({result})"
                ));
            }
        }
        Ok(encoder)
    }

    fn encode(&mut self, stereo: &[i16; OPUS_FRAMES * 2]) -> Option<[u8; OPUS_BYTES]> {
        let mut packet = [0u8; OPUS_BYTES];
        // SAFETY: a live encoder, 480 stereo frames in, 200 bytes of room out.
        let length = unsafe {
            opus_encode(
                self.0.as_ptr(),
                stereo.as_ptr(),
                OPUS_FRAMES as i32,
                packet.as_mut_ptr(),
                OPUS_BYTES as i32,
            )
        };
        (length == OPUS_BYTES as i32).then_some(packet)
    }
}

impl Drop for Opus {
    fn drop(&mut self) {
        // SAFETY: created by `opus_encoder_create`, destroyed once.
        unsafe { opus_encoder_destroy(self.0.as_ptr()) };
    }
}

/// One stream's samples waiting for reports, in sequence order.
#[derive(Default)]
struct Fifo {
    frames: VecDeque<[i16; 2]>,
    sequence: Option<u32>,
    playing: bool,
    heard: Option<Instant>,
    last_pushed: Option<Instant>,
    last_sample: [i16; 2],
    fade_out_start: [i16; 2],
    fade_out_remaining: usize,
    /// Whether it goes in pairs, which need more frames held.
    paired: bool,
}

impl Fifo {
    fn offer(&mut self, pcm: &Pcm, now: Instant) {
        if self
            .sequence
            .is_some_and(|last| pcm.sequence.wrapping_sub(last) as i32 <= 0)
        {
            return;
        }
        if self
            .sequence
            .is_some_and(|last| pcm.sequence != last.wrapping_add(1))
        {
            // A gap: start over rather than splice.
            self.frames.clear();
            self.playing = false;
            self.last_pushed = None;
            self.last_sample = [0, 0];
            self.fade_out_remaining = 0;
        }
        self.sequence = Some(pcm.sequence);
        let loud = pcm.samples.iter().any(|&b| b != 0);
        if loud {
            self.heard = Some(now);
        }
        // Do not push silent frames while inactive so real audio starts with zero stale silence.
        if !self.active(now) {
            self.frames.clear();
            self.playing = false;
            self.last_pushed = None;
            return;
        }
        for frame in pcm.samples.as_chunks::<4>().0 {
            let frame = [
                i16::from_le_bytes([frame[0], frame[1]]),
                i16::from_le_bytes([frame[2], frame[3]]),
            ];
            self.frames.push_back(frame);
        }
        self.last_pushed = Some(now);
        let (most, keep) = if self.paired {
            (MAX_PAIR_FRAMES, PAIR_FRAMES)
        } else {
            (MAX_FRAMES, START_FRAMES)
        };
        if self.frames.len() > most {
            let excess = self.frames.len() - keep;
            self.frames.drain(..excess);
        }
    }

    fn active(&self, now: Instant) -> bool {
        self.heard
            .is_some_and(|at| now.saturating_duration_since(at) < IDLE)
    }

    fn clear(&mut self) {
        self.frames.clear();
        self.sequence = None;
        self.playing = false;
        self.heard = None;
        self.last_pushed = None;
        self.last_sample = [0, 0];
        self.fade_out_start = [0, 0];
        self.fade_out_remaining = 0;
    }

    /// Whether frames came in so lately that more are to be expected.
    fn filling(&self, now: Instant) -> bool {
        self.last_pushed
            .is_some_and(|at| now.saturating_duration_since(at) < TAIL_FLUSH)
    }

    /// The next report's frames: silence until enough are held (or a short tail
    /// has waited [`TAIL_FLUSH`]), and a smooth linear fade-out when running dry.
    fn take(&mut self, now: Instant) -> [[i16; 2]; REPORT_FRAMES] {
        let mut out = [[0; 2]; REPORT_FRAMES];
        let flush_short =
            !self.frames.is_empty() && self.last_pushed.is_some() && !self.filling(now);
        if !self.playing && (self.frames.len() >= START_FRAMES || flush_short) {
            self.playing = true;
            self.fade_out_remaining = 0;
        }
        let mut written = 0;
        if self.playing {
            let count = self.frames.len().min(REPORT_FRAMES);
            for (slot, frame) in out.iter_mut().zip(self.frames.drain(..count)) {
                *slot = frame;
                self.last_sample = frame;
            }
            written = count;
            if count < REPORT_FRAMES {
                self.playing = false;
                if self.last_sample != [0, 0] {
                    self.fade_out_start = self.last_sample;
                    self.fade_out_remaining = TAIL_FADE_FRAMES;
                }
            }
        }
        while written < REPORT_FRAMES && self.fade_out_remaining > 0 {
            let weight = (self.fade_out_remaining - 1) as i32;
            self.fade_out_remaining -= 1;
            let frame = [
                (i32::from(self.fade_out_start[0]) * weight / TAIL_FADE_FRAMES as i32) as i16,
                (i32::from(self.fade_out_start[1]) * weight / TAIL_FADE_FRAMES as i32) as i16,
            ];
            out[written] = frame;
            self.last_sample = frame;
            written += 1;
        }
        out
    }
}

/// The speaker and haptics streams of one controller.
#[derive(Default)]
struct Mix {
    speaker: Fifo,
    haptics: Fifo,
}

/// What [`Player::pair`] has for now.
enum Pair {
    /// Two blocks to send.
    Due([u8; PAIR_BYTES]),
    /// The rest of the second block is on its way.
    Filling,
    /// [`Player::tick`] decides: speaker sound, a short tail, silence or a link without pairs.
    No,
}

/// Makes the reports: the encoder and the two counters.
struct Player {
    opus: Opus,
    mix: Arc<Mutex<Mix>>,
    report: u8,
    audio: u8,
}

impl Player {
    fn new(mix: Arc<Mutex<Mix>>) -> Result<Self, String> {
        Ok(Self {
            opus: Opus::new()?,
            mix,
            report: 0,
            audio: 0,
        })
    }

    fn make(
        &mut self,
        speaker: &[[i16; 2]; REPORT_FRAMES],
        haptics: Option<[u8; 64]>,
    ) -> Option<[u8; REPORT_BYTES]> {
        let opus = self.opus.encode(&resample(speaker))?;
        let out = report(self.report, self.audio, &opus, haptics.as_ref());
        self.report = self.report.wrapping_add(1);
        self.audio = self.audio.wrapping_add(1);
        Some(out)
    }

    /// A silent report, without haptics: the probe that the controller takes them.
    fn silence(&mut self) -> Option<[u8; REPORT_BYTES]> {
        self.make(&[[0; 2]; REPORT_FRAMES], None)
    }

    /// Haptics alone, two blocks at once.
    fn pair(&mut self, now: Instant) -> Pair {
        let blocks = {
            let mut mix = lock(&self.mix);
            mix.haptics.paired = !mix.speaker.active(now);
            if !mix.haptics.paired || !mix.haptics.active(now) {
                return Pair::No;
            }
            if mix.haptics.frames.len() < PAIR_FRAMES {
                return if mix.haptics.filling(now) {
                    Pair::Filling
                } else {
                    Pair::No
                };
            }
            [(); 2].map(|()| decimate(&mix.haptics.take(now)))
        };
        let out = pair_report(self.report, self.audio, [&blocks[0], &blocks[1]]);
        self.report = self.report.wrapping_add(1);
        self.audio = self.audio.wrapping_add(2);
        Pair::Due(out)
    }

    /// No more pairs: the haptics' queue holds what single blocks need again.
    fn unpair(&mut self) {
        lock(&self.mix).haptics.paired = false;
    }

    /// The report due now, or `None` while both streams are silent.
    fn tick(&mut self, now: Instant) -> Option<[u8; REPORT_BYTES]> {
        let (speaker, haptics) = {
            let mut mix = lock(&self.mix);
            let (speaking, shaking) = (mix.speaker.active(now), mix.haptics.active(now));
            if !speaking && !shaking {
                return None;
            }
            // Haptics only while they play, so speaker sound alone leaves SDL's rumble be.
            let haptics = shaking.then(|| decimate(&mix.haptics.take(now)));
            (mix.speaker.take(now), haptics)
        };
        self.make(&speaker, haptics)
    }
}

/// Where reports go: the controller's HID device, or a test's recorder.
pub trait Output: Send + 'static {
    /// Optional one-time transport warm-up on the worker thread before probing (e.g. reading
    /// feature report 0x05 on macOS to ensure Bluetooth enhanced report mode). Returning `false`
    /// stops startup cleanly without sending the probe.
    fn prepare(&mut self) -> bool {
        true
    }

    /// Whether the link takes too few reports for one per block of haptics, so two go in one.
    fn pairs(&self) -> bool {
        false
    }

    /// Whether the controller took the whole report.
    fn write(&mut self, report: &[u8]) -> bool;

    /// Optional periodic worker-thread maintenance (e.g. draining queued input reports on macOS
    /// hidapi's internal read thread so memory stays bounded while streaming or idle).
    fn drain(&mut self) {}
}

/// A HID handle of its own on the controller, closed with it.
struct Hid(*mut SDL_hid_device);

// SAFETY: the handle is used by one thread at a time: opened on the UI thread, then only the
// worker warms up, probes, writes, drains and closes it.
unsafe impl Send for Hid {}

#[cfg(target_os = "macos")]
impl Output for Hid {
    fn prepare(&mut self) -> bool {
        // Ensure the DualSense is in Bluetooth enhanced report mode (0x31..0x39) before sending
        // output report 0x36. If SDL HIDAPI already read calibration, re-reading feature report
        // 0x05 is harmless; if MFI/GameController owned the pad, this wakes enhanced mode.
        let mut calibration = [0u8; FEATURE_REPORT_CALIBRATION_BYTES];
        calibration[0] = FEATURE_REPORT_CALIBRATION;
        // SAFETY: `self.0` is an open non-exclusive IOKit `SDL_hid_device`; buffer has 41 bytes.
        let read = unsafe {
            SDL_hid_get_feature_report(self.0, calibration.as_mut_ptr(), calibration.len())
        };
        if read < 0 {
            eprintln!(
                "nightjar: controller speaker over Bluetooth (macOS): feature report 0x05 warm-up skipped: {}",
                crate::sdl::error()
            );
        }
        self.drain();
        true
    }

    fn pairs(&self) -> bool {
        true
    }

    fn write(&mut self, report: &[u8]) -> bool {
        // SAFETY: an open `SDL_hid_device`; SDL3's macOS hidapi sends numbered output reports via
        // `IOHIDDeviceSetReport(dev, kIOHIDReportTypeOutput, report[0], report, report.len())`
        // and immediately returns -1 if the device removal callback marked it disconnected.
        let written = unsafe { SDL_hid_write(self.0, report.as_ptr(), report.len()) };
        usize::try_from(written).is_ok_and(|written| written >= report.len())
    }

    fn drain(&mut self) {
        // SDL3's macOS hidapi (`src/hidapi/mac/hid.c`) spawns an input-report CFRunLoop thread
        // that buffers up to 31 incoming DualSense BT reports per handle until read. Drain
        // non-blockingly with a tight cap so the queue stays empty without stale buffered copies.
        const MAX_DRAIN: usize = 64;
        let mut scratch = [0u8; 128];
        for _ in 0..MAX_DRAIN {
            // SAFETY: an open `SDL_hid_device`; `timeout_ms = 0` is strictly non-blocking.
            let n = unsafe { SDL_hid_read_timeout(self.0, scratch.as_mut_ptr(), scratch.len(), 0) };
            if n <= 0 {
                break;
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl Output for Hid {
    fn write(&mut self, report: &[u8]) -> bool {
        // SAFETY: an open device; `report` is valid for its length. Windows pads the write to
        // the device's longest output report, so it may report more bytes than asked.
        let written = unsafe { SDL_hid_write(self.0, report.as_ptr(), report.len()) };
        usize::try_from(written).is_ok_and(|written| written >= report.len())
    }
}

impl Drop for Hid {
    fn drop(&mut self) {
        // SAFETY: opened by `SDL_hid_open_path`, closed once on the worker thread.
        unsafe { SDL_hid_close(self.0) };
    }
}

#[cfg(target_os = "macos")]
unsafe fn wide_cstr_to_string(
    ptr: *const sdl3_sys::ffi::c_wchar_t,
    max_units: usize,
) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut out = String::new();
    for i in 0..max_units {
        // SAFETY: `ptr` is a NUL-terminated `wchar_t` string owned by `SDL_hid_enumerate`.
        #[allow(clippy::unnecessary_cast)]
        let unit = unsafe { *ptr.add(i) } as u32;
        if unit == 0 {
            break;
        }
        if let Some(ch) = char::from_u32(unit) {
            out.push(ch);
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(target_os = "macos")]
unsafe fn open_macos_bt_fallback(pad: *mut SDL_Gamepad) -> *mut SDL_hid_device {
    use std::ffi::{CStr, CString};

    // SAFETY: `pad` is an open `SDL_Gamepad` on the UI thread.
    let (target_vid, target_pid, target_serial) = unsafe {
        let vid = SDL_GetGamepadVendor(pad);
        let pid = SDL_GetGamepadProduct(pad);
        let serial_ptr = SDL_GetGamepadSerial(pad);
        let serial = (!serial_ptr.is_null())
            .then(|| CStr::from_ptr(serial_ptr).to_string_lossy().into_owned());
        (vid, pid, serial)
    };

    let mut candidates = Vec::new();
    // SAFETY: `SDL_hid_enumerate` returns a linked list freed below by `SDL_hid_free_enumeration`.
    unsafe {
        let head = SDL_hid_enumerate(SONY_VENDOR_ID, 0);
        let mut cur = head;
        while !cur.is_null() {
            let info = &*cur;
            if !info.path.is_null() {
                candidates.push(HidCandidate {
                    path: CStr::from_ptr(info.path).to_string_lossy().into_owned(),
                    vendor_id: info.vendor_id,
                    product_id: info.product_id,
                    serial: wide_cstr_to_string(info.serial_number, 128),
                    usage_page: info.usage_page,
                    usage: info.usage,
                    is_bluetooth: info.bus_type == SDL_HID_API_BUS_BLUETOOTH,
                });
            }
            cur = info.next;
        }
        if !head.is_null() {
            SDL_hid_free_enumeration(head);
        }
    }

    let Some(path) = select_bt_hid_path(
        &candidates,
        target_vid,
        target_pid,
        target_serial.as_deref(),
    ) else {
        return std::ptr::null_mut();
    };
    let Ok(c_path) = CString::new(path) else {
        return std::ptr::null_mut();
    };
    // SAFETY: `c_path` is a valid NUL-terminated IORegistry path returned by `SDL_hid_enumerate`.
    unsafe { SDL_hid_open_path(c_path.as_ptr()) }
}

/// A DualSense on Bluetooth playing the stream's speaker and haptics PCM.
pub struct BtAudio {
    mix: Arc<Mutex<Mix>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl BtAudio {
    /// Opens `pad`'s HID device and starts the reports, if a silent one goes through.
    pub fn open(pad: *mut SDL_Gamepad) -> Result<Self, String> {
        // SAFETY: an open gamepad on the UI thread; SDL owns the returned path.
        let hid = unsafe {
            let path = SDL_GetGamepadPath(pad);
            if path.is_null() {
                std::ptr::null_mut()
            } else {
                SDL_hid_open_path(path)
            }
        };
        #[cfg(target_os = "macos")]
        let hid = if hid.is_null() {
            // SAFETY: `pad` is an open gamepad on the UI thread; fallback enumerates Sony BT HID
            // devices when macOS GameController/MFI owns the gamepad and exposes no path.
            unsafe { open_macos_bt_fallback(pad) }
        } else {
            hid
        };
        if hid.is_null() {
            return Err(format!("no HID device: {}", crate::sdl::error()));
        }
        Self::start(Hid(hid))
    }

    /// Starts the worker on `output`, probing it with a silent report on the worker thread so
    /// the caller's render/UI thread never blocks on a slow Bluetooth HID write.
    pub fn start(output: impl Output) -> Result<Self, String> {
        let mix = Arc::new(Mutex::new(Mix::default()));
        let mut player = Player::new(mix.clone())?;
        let probe = player.silence().ok_or("speaker encoder gave no packet")?;
        let stop = Arc::new(AtomicBool::new(false));
        RUNNING.fetch_add(1, Ordering::AcqRel);
        let worker = std::thread::Builder::new()
            .name("nightjar-ds-bt-audio".into())
            .spawn({
                let stop = stop.clone();
                move || {
                    // The HID handle closes as `run` returns, before the count drops.
                    run(output, player, probe, &stop);
                    RUNNING.fetch_sub(1, Ordering::AcqRel);
                }
            })
            .map_err(|error| {
                RUNNING.fetch_sub(1, Ordering::AcqRel);
                error.to_string()
            })?;
        Ok(Self {
            mix,
            stop,
            worker: Some(worker),
        })
    }

    /// Queues `pcm`, a speaker block when `speaker`, else haptics.
    pub fn offer(&self, pcm: &Pcm, speaker: bool) {
        let mut mix = lock(&self.mix);
        let fifo = if speaker {
            &mut mix.speaker
        } else {
            &mut mix.haptics
        };
        fifo.offer(pcm, Instant::now());
    }

    /// Whether Bluetooth waveform haptics are currently active.
    pub fn active(&self) -> bool {
        self.alive() && lock(&self.mix).haptics.active(Instant::now())
    }

    /// Drops queued haptics, e.g. when feedback is stopped on focus loss or the stream menu.
    pub fn stop_haptics(&self) {
        lock(&self.mix).haptics.clear();
    }

    /// Whether the worker still runs: writes failing for [`GIVE_UP`] stop it, and only a new
    /// [`BtAudio`] plays again.
    pub fn alive(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }
}

impl Drop for BtAudio {
    /// Tells the worker to stop and leaves it: a write in progress may take a second on
    /// Windows, which the caller's thread does not wait for ([`settle`] does, before SDL quits).
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker = None;
    }
}

/// Warms up and probes `output` with a silent report, then sends one report per [`PERIOD`] while
/// there is sound, until `stop` or writes failing for [`GIVE_UP`]. Where [`Output::pairs`] says
/// so, haptics alone go two blocks per report, unless the controller refuses the first few.
fn run(mut output: impl Output, mut player: Player, probe: [u8; REPORT_BYTES], stop: &AtomicBool) {
    if stop.load(Ordering::Acquire) {
        return;
    }
    if !output.prepare() {
        eprintln!("nightjar: controller speaker over Bluetooth: transport warm-up failed");
        return;
    }
    if stop.load(Ordering::Acquire) {
        return;
    }
    if !output.write(&probe) {
        eprintln!(
            "nightjar: controller speaker over Bluetooth: the controller took no audio report"
        );
        return;
    }
    output.drain();
    let mut next = Instant::now();
    // Since when, and how many, writes failed in a row.
    let mut failing: Option<(Instant, u32)> = None;
    let mut pairs = output.pairs();
    // How many pairs were refused while none was taken yet; `None` once one was.
    let mut refused = Some(0);
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        let pair = if pairs { player.pair(now) } else { Pair::No };
        let (taken, blocks) = match pair {
            Pair::Due(report) => (Some(output.write(&report)), 2),
            Pair::Filling => {
                std::thread::sleep(PAIR_POLL);
                // All that was held is sent, so there is nothing to catch up on.
                next = Instant::now();
                continue;
            }
            Pair::No => (player.tick(now).map(|report| output.write(&report)), 1),
        };
        match (taken, &mut refused) {
            (Some(true), _) => {
                failing = None;
                if blocks == 2 {
                    refused = None;
                }
            }
            // It may not know this report: that says nothing about the link.
            (Some(false), Some(count)) if blocks == 2 => {
                *count += 1;
                if *count >= PAIR_TRIES {
                    eprintln!(
                        "nightjar: controller haptics over Bluetooth: the controller takes no paired blocks, sending single ones"
                    );
                    pairs = false;
                    player.unpair();
                }
            }
            (Some(false), _) => {
                let (since, count) = failing.get_or_insert((now, 0));
                *count += 1;
                if *count >= 2 && since.elapsed() >= GIVE_UP {
                    eprintln!(
                        "nightjar: controller speaker over Bluetooth stopped: the controller took no report for {} ms",
                        since.elapsed().as_millis()
                    );
                    return;
                }
            }
            // Silence sends nothing, so it tells nothing of the link.
            (None, _) => failing = None,
        }
        output.drain();
        next += PERIOD * blocks;
        if next + PERIOD * 4 < now {
            // Far behind (a stalled write): pick up from now rather than burst.
            next = now;
        }
        if let Some(wait) = next.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }
}

#[cfg(test)]
mod tests;
