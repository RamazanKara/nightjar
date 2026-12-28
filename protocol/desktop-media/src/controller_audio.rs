//! DualSense's USB audio endpoint: speaker on channels 1/2, actuators on 3/4.

use std::collections::VecDeque;
use std::ffi::{CStr, c_void};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nightjar_core::control::haptics::Pcm;
use sdl3_sys::everything::*;

use crate::stream::pipeline::{Notice, Shared, lock};

/// Bounded backlog per stream (80 ms at 48 kHz); oldest chunks are evicted on overflow.
const MAX_FRAMES: usize = 3840;
/// Drop chunks older than 80 ms so a 3-packet burst drained at +11/+21 ms stays intact.
const MAX_AGE: Duration = Duration::from_millis(80);
/// Stream becomes inactive after 100 ms without non-zero audio.
const IDLE: Duration = Duration::from_millis(100);
/// Hold idle -> playing until 2 packets (10 ms) are buffered so the first 10 ms callback
/// does not zero-pad half a buffer; short single-packet tails flush after `START_FLUSH_AGE`.
const START_WATERMARK_FRAMES: usize = 480;
const START_FLUSH_AGE: Duration = Duration::from_millis(15);
/// Short linear ramp (~2 ms at 48 kHz) on start and underrun/tail to prevent step clicks.
const FADE_FRAMES: usize = 96;
/// Maximum sequence delta that preserves queued audio (`delta == 2` is a 1-packet loss).
const MAX_SEQ_GAP_KEEP: u32 = 2;
/// Bounded pool of recycled chunk buffers kept per queue so steady-state headphone feeding and
/// SDL's real-time playback callback avoid per-packet heap allocations and frees.
const MAX_RECYCLED_BUFFERS: usize = 32;

struct Chunk {
    pcm: Vec<u8>,
    offset: usize,
    at: Instant,
}

#[derive(Default)]
struct Queue {
    chunks: VecDeque<Chunk>,
    recycle: Vec<Vec<u8>>,
    sequence: Option<u32>,
    frames: usize,
    /// The least that waits before it plays, at the start and after it ran dry: "Sound buffer" for the
    /// headphones, else 0.
    floor: Duration,
    nonzero: Option<Instant>,
    playing: bool,
    last_sample: [i16; 2],
    fade_in_start: [i16; 2],
    fade_in_remaining: usize,
    fade_out_start: [i16; 2],
    fade_out_remaining: usize,
}

impl Queue {
    fn ensure_recycle_capacity(&mut self) {
        if self.recycle.capacity() < MAX_RECYCLED_BUFFERS {
            let extra = MAX_RECYCLED_BUFFERS - self.recycle.len();
            self.recycle.reserve(extra);
        }
    }

    fn recycle_buf(&mut self, mut buf: Vec<u8>) {
        // Never grow `self.recycle` from the real-time SDL audio callback: only push when
        // pre-reserved capacity is available and the buffer is not oversized.
        if self.recycle.len() < self.recycle.capacity() && buf.capacity() <= 4096 {
            buf.clear();
            self.recycle.push(buf);
        }
    }

    fn take_buf(&mut self, min_cap: usize) -> Vec<u8> {
        self.ensure_recycle_capacity();
        if let Some(mut buf) = self.recycle.pop() {
            buf.clear();
            if buf.capacity() < min_cap {
                buf.reserve(min_cap - buf.len());
            }
            buf
        } else {
            Vec::with_capacity(min_cap)
        }
    }

    fn reset(&mut self) {
        self.ensure_recycle_capacity();
        while let Some(chunk) = self.chunks.pop_front() {
            self.recycle_buf(chunk.pcm);
        }
        self.sequence = None;
        self.frames = 0;
        self.nonzero = None;
        self.playing = false;
        self.last_sample = [0, 0];
        self.fade_in_start = [0, 0];
        self.fade_in_remaining = 0;
        self.fade_out_start = [0, 0];
        self.fade_out_remaining = 0;
    }

    fn offer(&mut self, pcm: Pcm, now: Instant) {
        self.ensure_recycle_capacity();
        if let Some(last) = self.sequence {
            let delta = pcm.sequence.wrapping_sub(last);
            if delta as i32 <= 0 {
                self.recycle_buf(pcm.samples);
                return;
            }
            if delta > MAX_SEQ_GAP_KEEP {
                while let Some(evicted) = self.chunks.pop_front() {
                    self.recycle_buf(evicted.pcm);
                }
                self.frames = 0;
                if self.playing {
                    self.playing = false;
                    if self.last_sample != [0, 0] {
                        self.fade_out_start = self.last_sample;
                        self.fade_out_remaining = FADE_FRAMES;
                    }
                }
            }
        }
        self.sequence = Some(pcm.sequence);
        if pcm.samples.iter().any(|s| *s != 0) {
            self.nonzero = Some(now);
        }
        // With a fixed buffer silence counts as sound: left out, it would let the queue run down, and
        // what follows would play sooner than the buffer says.
        if !self.active(now) && self.floor.is_zero() {
            self.recycle_buf(pcm.samples);
            return;
        }
        self.frames += pcm.frames();
        self.chunks.push_back(Chunk {
            pcm: pcm.samples,
            offset: 0,
            at: now,
        });
        while self.frames > MAX_FRAMES + self.floor_frames() {
            if let Some(evicted) = self.chunks.pop_front() {
                self.frames -= (evicted.pcm.len() - evicted.offset) / 4;
                self.recycle_buf(evicted.pcm);
            } else {
                self.frames = 0;
                break;
            }
        }
    }

    fn floor_frames(&self) -> usize {
        self.floor.as_micros() as usize * 48 / 1_000
    }

    fn active(&self, now: Instant) -> bool {
        self.nonzero
            .is_some_and(|at| now.saturating_duration_since(at) < IDLE)
    }

    fn render(&mut self, out: &mut [i16], offset: usize, now: Instant) {
        while let Some(chunk) = self.chunks.front() {
            if now.saturating_duration_since(chunk.at) >= MAX_AGE + self.floor {
                self.frames -= (chunk.pcm.len() - chunk.offset) / 4;
                if let Some(stale) = self.chunks.pop_front() {
                    self.recycle_buf(stale.pcm);
                }
            } else {
                break;
            }
        }
        let total_frames = out.len() / 4;
        if !self.playing {
            let ready = self.frames >= START_WATERMARK_FRAMES.max(self.floor_frames())
                || self.chunks.front().is_some_and(|c| {
                    now.saturating_duration_since(c.at) >= START_FLUSH_AGE + self.floor
                });
            if ready && !self.chunks.is_empty() {
                self.playing = true;
                self.fade_in_start = self.last_sample;
                self.fade_in_remaining = FADE_FRAMES;
                self.fade_out_remaining = 0;
            }
        }
        let mut frame = 0;
        if self.playing {
            while frame < total_frames {
                let Some(chunk) = self.chunks.front_mut() else {
                    self.playing = false;
                    if self.last_sample != [0, 0] {
                        self.fade_out_start = self.last_sample;
                        self.fade_out_remaining = FADE_FRAMES;
                    }
                    break;
                };
                let count = ((chunk.pcm.len() - chunk.offset) / 4).min(total_frames - frame);
                let fade_count = count.min(self.fade_in_remaining);
                for _ in 0..fade_count {
                    let step = (FADE_FRAMES - self.fade_in_remaining + 1) as i32;
                    self.fade_in_remaining -= 1;
                    let at = chunk.offset;
                    let raw_l = i16::from_le_bytes([chunk.pcm[at], chunk.pcm[at + 1]]);
                    let raw_r = i16::from_le_bytes([chunk.pcm[at + 2], chunk.pcm[at + 3]]);
                    let inv = FADE_FRAMES as i32 - step;
                    let val_l = ((i32::from(self.fade_in_start[0]) * inv + i32::from(raw_l) * step)
                        / FADE_FRAMES as i32) as i16;
                    let val_r = ((i32::from(self.fade_in_start[1]) * inv + i32::from(raw_r) * step)
                        / FADE_FRAMES as i32) as i16;
                    let base = frame * 4 + offset;
                    out[base] = out[base].saturating_add(val_l);
                    out[base + 1] = out[base + 1].saturating_add(val_r);
                    self.last_sample = [val_l, val_r];
                    chunk.offset += 4;
                    frame += 1;
                }
                let steady = count - fade_count;
                if steady > 0 {
                    let src_start = chunk.offset;
                    let src_end = src_start + steady * 4;
                    let src_frames = chunk.pcm[src_start..src_end].as_chunks::<4>().0;
                    let dst_frames = out[frame * 4..(frame + steady) * 4].as_chunks_mut::<4>().0;
                    for (dst, &src) in dst_frames.iter_mut().zip(src_frames) {
                        let l = i16::from_le_bytes([src[0], src[1]]);
                        let r = i16::from_le_bytes([src[2], src[3]]);
                        dst[offset] = dst[offset].saturating_add(l);
                        dst[offset + 1] = dst[offset + 1].saturating_add(r);
                    }
                    let last = src_frames[steady - 1];
                    self.last_sample = [
                        i16::from_le_bytes([last[0], last[1]]),
                        i16::from_le_bytes([last[2], last[3]]),
                    ];
                    chunk.offset = src_end;
                    frame += steady;
                }
                self.frames -= count;
                if chunk.offset == chunk.pcm.len()
                    && let Some(done) = self.chunks.pop_front()
                {
                    self.recycle_buf(done.pcm);
                }
            }
        }
        while frame < total_frames && self.fade_out_remaining > 0 {
            let weight = (self.fade_out_remaining - 1) as i32;
            self.fade_out_remaining -= 1;
            let mut rendered = [0i16; 2];
            for (channel, slot) in rendered.iter_mut().enumerate() {
                let value =
                    (i32::from(self.fade_out_start[channel]) * weight / FADE_FRAMES as i32) as i16;
                *slot = value;
                let sample = &mut out[frame * 4 + offset + channel];
                *sample = sample.saturating_add(value);
            }
            self.last_sample = rendered;
            frame += 1;
        }
    }
}

#[derive(Default)]
pub struct Playback {
    haptics: Queue,
    speaker: Queue,
    headphones: Queue,
    headphone_sequence: u32,
    routed: bool,
}

#[inline(always)]
fn float_to_s16(value: f32) -> i16 {
    let scaled = value * 32768.0;
    let clamped = if scaled >= -32768.0 {
        if scaled <= 32767.0 { scaled } else { 32767.0 }
    } else if scaled < -32768.0 {
        -32768.0
    } else {
        0.0
    };
    // SAFETY: `clamped` is guaranteed finite and within `-32768.0..=32767.0`, which fits
    // strictly inside `i32` (and `i16`).
    (unsafe { clamped.to_int_unchecked::<i32>() }) as i16
}

#[inline(always)]
fn pack_stereo_s16le(l: f32, r: f32) -> [u8; 4] {
    let [l0, l1] = float_to_s16(l).to_le_bytes();
    let [r0, r1] = float_to_s16(r).to_le_bytes();
    [l0, l1, r0, r1]
}

/// What the subwoofer's channel adds to each side of a stereo mix: 9 dB down, as PipeWire's mixer has it.
const LFE: f32 = 0.5 * std::f32::consts::FRAC_1_SQRT_2;

/// Downmixes interleaved `f32` PCM (`channels` per frame) into packed stereo `i16` little-endian
/// bytes inside `out`, reusing `out`'s existing allocation.
pub fn downmix_stereo_s16le(samples: &[f32], channels: usize, out: &mut Vec<u8>) {
    out.clear();
    if channels == 0 {
        return;
    }
    let frames = samples.len() / channels;
    if frames == 0 {
        return;
    }
    let byte_len = frames * 4;
    out.reserve(byte_len);
    const S: f32 = std::f32::consts::FRAC_1_SQRT_2;
    // Fast-path aligned `i16` writes on little-endian targets so LLVM emits packed float->i16
    // SIMD without per-sample byte shuffling.
    #[cfg(target_endian = "little")]
    if (out.as_mut_ptr() as usize).is_multiple_of(std::mem::align_of::<i16>()) {
        if channels == 2 {
            let count = frames * 2;
            // SAFETY: `out` is cleared, reserved to `frames * 4` bytes, and `i16`-aligned; every
            // element in `0..count` is written below before `out.set_len(byte_len)`.
            let dst = unsafe {
                std::slice::from_raw_parts_mut(
                    out.as_mut_ptr().cast::<std::mem::MaybeUninit<i16>>(),
                    count,
                )
            };
            for (slot, &s) in dst.iter_mut().zip(&samples[..count]) {
                slot.write(float_to_s16(s));
            }
            // SAFETY: all `count` `i16`s (`byte_len` bytes) were initialized above.
            unsafe { out.set_len(byte_len) };
            return;
        }
        // SAFETY: `out` is cleared, reserved to `frames * 4` bytes, and `i16`-aligned; every
        // `[i16; 2]` frame in `0..frames` is written below before `out.set_len(byte_len)`.
        let dst = unsafe {
            std::slice::from_raw_parts_mut(
                out.as_mut_ptr().cast::<std::mem::MaybeUninit<[i16; 2]>>(),
                frames,
            )
        };
        match channels {
            1 => {
                for (slot, &s) in dst.iter_mut().zip(samples) {
                    let v = float_to_s16(s);
                    slot.write([v, v]);
                }
            }
            6 => {
                for (slot, &f) in dst.iter_mut().zip(samples.as_chunks::<6>().0) {
                    let l = f[0] + S * (f[2] + f[4]) + LFE * f[3];
                    let r = f[1] + S * (f[2] + f[5]) + LFE * f[3];
                    slot.write([float_to_s16(l), float_to_s16(r)]);
                }
            }
            8 => {
                for (slot, &f) in dst.iter_mut().zip(samples.as_chunks::<8>().0) {
                    let l = f[0] + S * (f[2] + f[4]) + LFE * f[3] + S * f[6];
                    let r = f[1] + S * (f[2] + f[5]) + LFE * f[3] + S * f[7];
                    slot.write([float_to_s16(l), float_to_s16(r)]);
                }
            }
            12 => {
                for (slot, &f) in dst.iter_mut().zip(samples.as_chunks::<12>().0) {
                    let l = f[0] + S * (f[2] + f[4]) + LFE * f[3] + S * f[6] + S * (f[8] + f[10]);
                    let r = f[1] + S * (f[2] + f[5]) + LFE * f[3] + S * f[7] + S * (f[9] + f[11]);
                    slot.write([float_to_s16(l), float_to_s16(r)]);
                }
            }
            _ => {
                for (slot, frame) in dst.iter_mut().zip(samples.chunks_exact(channels)) {
                    slot.write(downmix(frame));
                }
            }
        }
        // SAFETY: all `frames` `[i16; 2]` pairs (`byte_len` bytes) were initialized above.
        unsafe { out.set_len(byte_len) };
        return;
    }
    // SAFETY: `out` was just cleared and reserved to at least `byte_len` bytes; every `[u8; 4]`
    // frame in `0..frames` is unconditionally written below before `out.set_len(byte_len)`.
    let dst = unsafe {
        std::slice::from_raw_parts_mut(
            out.as_mut_ptr().cast::<std::mem::MaybeUninit<[u8; 4]>>(),
            frames,
        )
    };
    match channels {
        1 => {
            for (slot, &s) in dst.iter_mut().zip(samples) {
                let [b0, b1] = float_to_s16(s).to_le_bytes();
                slot.write([b0, b1, b0, b1]);
            }
        }
        2 => {
            for (slot, &[l, r]) in dst.iter_mut().zip(samples.as_chunks::<2>().0) {
                slot.write(pack_stereo_s16le(l, r));
            }
        }
        6 => {
            for (slot, &f) in dst.iter_mut().zip(samples.as_chunks::<6>().0) {
                let l = f[0] + S * (f[2] + f[4]) + LFE * f[3];
                let r = f[1] + S * (f[2] + f[5]) + LFE * f[3];
                slot.write(pack_stereo_s16le(l, r));
            }
        }
        8 => {
            for (slot, &f) in dst.iter_mut().zip(samples.as_chunks::<8>().0) {
                let l = f[0] + S * (f[2] + f[4]) + LFE * f[3] + S * f[6];
                let r = f[1] + S * (f[2] + f[5]) + LFE * f[3] + S * f[7];
                slot.write(pack_stereo_s16le(l, r));
            }
        }
        12 => {
            for (slot, &f) in dst.iter_mut().zip(samples.as_chunks::<12>().0) {
                let l = f[0] + S * (f[2] + f[4]) + LFE * f[3] + S * f[6] + S * (f[8] + f[10]);
                let r = f[1] + S * (f[2] + f[5]) + LFE * f[3] + S * f[7] + S * (f[9] + f[11]);
                slot.write(pack_stereo_s16le(l, r));
            }
        }
        _ => {
            for (slot, frame) in dst.iter_mut().zip(samples.chunks_exact(channels)) {
                let [l, r] = downmix(frame);
                let [l0, l1] = l.to_le_bytes();
                let [r0, r1] = r.to_le_bytes();
                slot.write([l0, l1, r0, r1]);
            }
        }
    }
    // SAFETY: every element in `dst[..frames]` (`byte_len` bytes) was initialized above.
    unsafe { out.set_len(byte_len) };
}

impl Playback {
    pub fn is_routed(&self) -> bool {
        self.routed
    }

    /// "Sound buffer" for the headphones, which the stream's own reserve does not reach.
    pub fn set_headphone_floor_us(&mut self, floor_us: u32) {
        self.headphones.floor = Duration::from_micros(floor_us.into());
    }

    pub fn headphones(&mut self, samples: &[f32], channels: usize) -> bool {
        if !self.routed || channels == 0 {
            return false;
        }
        let now = Instant::now();
        for chunk in samples.chunks(240 * channels) {
            let frames = chunk.len() / channels;
            let mut buf = self.headphones.take_buf(frames * 4);
            downmix_stereo_s16le(chunk, channels, &mut buf);
            self.headphones.offer(
                Pcm {
                    controller: 0,
                    sequence: self.headphone_sequence,
                    samples: buf,
                },
                now,
            );
            self.headphone_sequence = self.headphone_sequence.wrapping_add(1);
        }
        true
    }

    /// Queues pre-downmixed stereo `s16le` PCM (`4` bytes per 48 kHz frame) onto this controller's
    /// headphone queue using recycled chunk buffers so steady-state feeding performs zero heap
    /// allocations under lock.
    pub fn headphones_s16le(&mut self, stereo_s16le: &[u8]) -> bool {
        if !self.routed {
            return false;
        }
        let aligned_len = stereo_s16le.len() & !3;
        if aligned_len == 0 {
            return true;
        }
        let now = Instant::now();
        for chunk in stereo_s16le[..aligned_len].chunks(240 * 4) {
            let mut buf = self.headphones.take_buf(chunk.len());
            buf.extend_from_slice(chunk);
            self.headphones.offer(
                Pcm {
                    controller: 0,
                    sequence: self.headphone_sequence,
                    samples: buf,
                },
                now,
            );
            self.headphone_sequence = self.headphone_sequence.wrapping_add(1);
        }
        true
    }
}

fn downmix(frame: &[f32]) -> [i16; 2] {
    std::array::from_fn(|channel| {
        let mut value = frame[channel.min(frame.len() - 1)];
        if frame.len() >= 6 {
            value +=
                std::f32::consts::FRAC_1_SQRT_2 * (frame[2] + frame[4 + channel]) + LFE * frame[3];
            if frame.len() >= 8 {
                value += std::f32::consts::FRAC_1_SQRT_2 * frame[6 + channel];
            }
            // 7.1.4's heights, front and back.
            if frame.len() >= 12 {
                value +=
                    std::f32::consts::FRAC_1_SQRT_2 * (frame[8 + channel] + frame[10 + channel]);
            }
        }
        (value * 32768.0).clamp(-32768.0, 32767.0) as i16
    })
}

const MAX_CALLBACK_SAMPLES: usize = 960 * 4;

fn mix_playback<'a>(
    playback: &Mutex<Playback>,
    scratch: &'a mut [std::mem::MaybeUninit<i16>],
) -> &'a mut [i16] {
    // All three queues add to silence. Initialize only the requested prefix,
    // leaving the unused part of the 20 ms stack buffer untouched.
    const SILENCE: [i16; MAX_CALLBACK_SAMPLES] = [0; MAX_CALLBACK_SAMPLES];
    let output = scratch.write_copy_of_slice(&SILENCE[..scratch.len()]);
    let mut state = lock(playback);
    let now = Instant::now();
    state.speaker.render(output, 0, now);
    state.headphones.render(output, 0, now);
    state.haptics.render(output, 2, now);
    output
}

unsafe extern "C" fn play(
    userdata: *mut c_void,
    stream: *mut SDL_AudioStream,
    additional: i32,
    _: i32,
) {
    // SAFETY: `userdata` points to the live `Mutex<Playback>` passed to `SDL_OpenAudioDeviceStream`.
    let state = unsafe { &*userdata.cast::<Mutex<Playback>>() };
    // SDL calls only when it needs samples. Supply at most 20 ms, never an unbounded backlog.
    let frames = (additional.max(0) as usize / 8).min(960);
    if frames == 0 {
        return;
    }
    let mut samples = [std::mem::MaybeUninit::uninit(); MAX_CALLBACK_SAMPLES];
    // The local mixed block is independent of the queues. Release their lock
    // before SDL copies it so the producer can enqueue the next packet.
    let output = mix_playback(state, &mut samples[..frames * 4]);
    // SAFETY: `stream` is the live SDL audio stream passed to this callback.
    unsafe {
        SDL_PutAudioStreamData(
            stream,
            output.as_ptr().cast(),
            std::mem::size_of_val(output) as i32,
        )
    };
}

pub fn outputs() -> Vec<(SDL_AudioDeviceID, String)> {
    devices(false)
}

pub fn inputs() -> Vec<(SDL_AudioDeviceID, String)> {
    devices(true)
}

fn devices(recording: bool) -> Vec<(SDL_AudioDeviceID, String)> {
    let mut result = Vec::new();
    // SAFETY: SDL returns null or a heap array of `count` device IDs freed via `SDL_free` below;
    // non-null device names are valid NUL-terminated strings borrowed from SDL during the call.
    unsafe {
        let mut count = 0;
        let devices = if recording {
            SDL_GetAudioRecordingDevices(&mut count)
        } else {
            SDL_GetAudioPlaybackDevices(&mut count)
        };
        if devices.is_null() {
            return result;
        }
        for &id in std::slice::from_raw_parts(devices, count.max(0) as usize) {
            let name = SDL_GetAudioDeviceName(id);
            if name.is_null() {
                continue;
            }
            let name = CStr::from_ptr(name).to_string_lossy().into_owned();
            let normalized = name.to_lowercase();
            if !normalized.contains("dualsense") && !normalized.contains("wireless controller") {
                continue;
            }
            let mut spec = SDL_AudioSpec::default();
            if SDL_GetAudioDeviceFormat(id, &mut spec, std::ptr::null_mut())
                && (recording || spec.channels == 4)
            {
                result.push((id, name));
            }
        }
        SDL_free(devices.cast());
    }
    result
}

pub struct Audio {
    stream: *mut SDL_AudioStream,
    pub playback: Arc<Mutex<Playback>>,
    pub device: SDL_AudioDeviceID,
    pub input: Option<SDL_AudioDeviceID>,
    pub headphone_override: Option<bool>,
    pub detected_headphones: Option<bool>,
    hid: *mut SDL_hid_device,
    microphone: Option<Microphone>,
    microphone_sequence: u32,
    negotiated: bool,
    microphone_accepted: bool,
    pub host_muted: bool,
    muted: bool,
    dirty: bool,
    waveform: bool,
    effect: [u8; 47],
    last_hid_poll: Option<Instant>,
}

const HID_POLL_INTERVAL: Duration = Duration::from_millis(250);

impl Audio {
    pub fn open(device: SDL_AudioDeviceID, pad: *mut SDL_Gamepad) -> Result<Self, String> {
        let playback = Arc::new(Mutex::new(Playback::default()));
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_S16,
            channels: 4,
            freq: 48000,
        };
        // SAFETY: `spec` is valid for the call; `playback` is owned by `Audio` and stays alive
        // until `Drop` destroys `stream` (draining any active `play` callbacks first).
        let stream = unsafe {
            SDL_OpenAudioDeviceStream(
                device,
                &spec,
                Some(play),
                Arc::as_ptr(&playback).cast_mut().cast(),
            )
        };
        if stream.is_null() {
            return Err(crate::sdl::error());
        }
        // SAFETY: `pad` is either null (SDL returns null) or a live `SDL_Gamepad`;
        // `SDL_hid_open_path` is only invoked when `path` is non-null.
        let hid = unsafe {
            let path = SDL_GetGamepadPath(pad);
            if path.is_null() {
                std::ptr::null_mut()
            } else {
                SDL_hid_open_path(path)
            }
        };
        let mut audio = Self {
            stream,
            playback,
            device,
            input: None,
            headphone_override: None,
            detected_headphones: None,
            hid,
            microphone: None,
            microphone_sequence: 0,
            negotiated: false,
            microphone_accepted: false,
            host_muted: false,
            muted: true,
            dirty: true,
            waveform: false,
            effect: [0; 47],
            last_hid_poll: None,
        };
        audio.effect[4..8].copy_from_slice(&[80, 61, 64, 0x30]);
        // SAFETY: `stream` is non-null and was just opened by `SDL_OpenAudioDeviceStream`.
        if !unsafe { SDL_ResumeAudioStreamDevice(stream) } {
            return Err(crate::sdl::error());
        }
        Ok(audio)
    }

    pub fn offer(&self, pcm: Pcm, speaker: bool) {
        let mut playback = lock(&self.playback);
        let queue = if speaker {
            &mut playback.speaker
        } else {
            &mut playback.haptics
        };
        queue.offer(pcm, Instant::now());
    }

    /// Drops queued haptics, e.g. when feedback is stopped on focus loss or the stream menu.
    pub fn stop_haptics(&self) {
        lock(&self.playback).haptics.reset();
    }

    pub fn active(&self) -> bool {
        lock(&self.playback).haptics.active(Instant::now())
    }

    pub fn headphones(&self) -> bool {
        self.headphone_override
            .or(self.detected_headphones)
            .unwrap_or(false)
    }

    pub fn status(&self, permitted: bool, muted: bool) -> u8 {
        1 | if permitted && self.input.is_some() {
            2
        } else {
            0
        } | if self.headphones() { 4 } else { 0 }
            | if muted || self.host_muted || !permitted {
                8
            } else {
                0
            }
    }

    pub fn set_input(&mut self, input: Option<SDL_AudioDeviceID>) {
        self.microphone = None;
        self.input = input;
    }

    pub fn capture(
        &mut self,
        permitted: bool,
        muted: bool,
        shared: &Arc<Shared>,
    ) -> Result<bool, String> {
        let muted = !permitted || muted || self.host_muted;
        if self.muted != muted {
            self.muted = muted;
            self.dirty = true;
        }
        if let Some(input) = self.input.filter(|_| !muted && self.microphone_accepted) {
            if self.microphone.is_none() {
                self.microphone = Some(Microphone::open(input, shared.clone())?);
            }
        } else {
            self.microphone = None;
        }
        Ok(self.microphone.is_some())
    }

    pub fn microphone_packet(&mut self, controller: u16) -> Option<Vec<u8>> {
        let microphone = self.microphone.as_ref()?;
        while let Ok((at, samples)) = microphone.packets.try_recv() {
            let sequence = self.microphone_sequence;
            self.microphone_sequence = sequence.wrapping_add(1);
            if at.elapsed() < Duration::from_millis(20) {
                return nightjar_core::control::haptics::encode(controller, sequence, &samples);
            }
        }
        None
    }

    pub fn removed(&mut self, device: SDL_AudioDeviceID) -> bool {
        if self.input == Some(device)
            || self.microphone.as_ref().is_some_and(|m| {
                // SAFETY: `m.stream` is a live `SDL_AudioStream` owned by `Microphone`.
                unsafe { SDL_GetAudioStreamDevice(m.stream) == device }
            })
        {
            self.set_input(None);
        }
        self.device == device || {
            // SAFETY: `self.stream` is a live `SDL_AudioStream` owned by `self`.
            unsafe { SDL_GetAudioStreamDevice(self.stream) == device }
        }
    }

    pub fn update(&mut self, pad: *mut SDL_Gamepad) {
        let now = Instant::now();
        if !self.hid.is_null()
            && self
                .last_hid_poll
                .is_none_or(|last| now.saturating_duration_since(last) >= HID_POLL_INTERVAL)
        {
            self.last_hid_poll = Some(now);
            let mut report = [0u8; 64];
            for _ in 0..64 {
                // SAFETY: `self.hid` was checked non-null above and `report` is a writable 64-byte buffer.
                let bytes =
                    unsafe { SDL_hid_read_timeout(self.hid, report.as_mut_ptr(), report.len(), 0) };
                if bytes < 0 {
                    // SAFETY: `self.hid` is an open HID handle owned by `self` and cleared to null below.
                    unsafe { SDL_hid_close(self.hid) };
                    self.hid = std::ptr::null_mut();
                    self.detected_headphones = None;
                    break;
                }
                if bytes == 0 {
                    break;
                }
                if bytes == 64 && report[0] == 1 {
                    self.detected_headphones = Some(report[54] & 1 != 0);
                }
            }
        }
        let route = self.negotiated && self.headphones();
        let active = {
            let mut playback = lock(&self.playback);
            if playback.routed != route {
                playback.routed = route;
                playback.headphones.reset();
                self.dirty = true;
            }
            playback.haptics.active(now)
        };
        if active != self.waveform {
            if active {
                // SAFETY: `pad` is either null (no-op in SDL) or a live `SDL_Gamepad` on the main thread.
                unsafe { SDL_RumbleGamepad(pad, 0, 0, 0) };
            }
            self.waveform = active;
            self.dirty = true;
        }
        if self.dirty {
            self.send(pad);
            self.dirty = false;
        }
    }

    pub fn send(&self, pad: *mut SDL_Gamepad) {
        let mut effect = self.effect;
        effect[0] = 0xF0 | if self.waveform { 0 } else { 0x03 };
        effect[1] = 3;
        effect[7] = (effect[7] & 0xcf) | if self.headphones() { 0 } else { 0x30 };
        if self.muted || self.host_muted {
            effect[8] = 1;
            effect[9] |= 0x10;
        } else {
            effect[8] = 0;
            effect[9] &= !0x10;
        }
        // SAFETY: `pad` is either null (no-op in SDL) or a live `SDL_Gamepad`; `effect` is valid for its length.
        unsafe { SDL_SendGamepadEffect(pad, effect.as_ptr().cast(), effect.len() as i32) };
    }

    pub fn control(&mut self, payload: &[u8], pad: *mut SDL_Gamepad) {
        if !valid_control(payload) {
            return;
        }
        if payload[1] == 3 {
            self.negotiated = payload[4] & 1 != 0;
            self.microphone_accepted = payload[4] & 2 != 0;
            return;
        }
        for i in 0..4 {
            if payload[4] & (0x10 << i) != 0 {
                self.effect[4 + i] = payload[6 + i];
            }
        }
        if payload[5] & 1 != 0 {
            self.effect[8] = payload[10];
        }
        if payload[5] & 2 != 0 {
            self.effect[9] = payload[11];
            self.host_muted = payload[11] & 0x10 != 0;
        }
        self.send(pad);
    }

    pub fn reset(&self, pad: *mut SDL_Gamepad) {
        let mut effect = [0u8; 47];
        effect[0] = 3;
        // SAFETY: `pad` is either null (no-op in SDL) or a live `SDL_Gamepad`; `effect` is valid for its length.
        unsafe { SDL_SendGamepadEffect(pad, effect.as_ptr().cast(), effect.len() as i32) };
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        lock(&self.playback).routed = false;
        self.microphone = None;
        // SAFETY: `self.stream` is owned by `self`; `SDL_DestroyAudioStream` waits for active
        // callbacks to finish before `self.playback` is dropped.
        unsafe { SDL_DestroyAudioStream(self.stream) };
        if !self.hid.is_null() {
            // SAFETY: `self.hid` is an open HID handle owned by `self` and closed once on drop.
            unsafe { SDL_hid_close(self.hid) };
        }
    }
}

struct Capture {
    sender: SyncSender<(Instant, [u8; 960])>,
    shared: Arc<Shared>,
    failed: bool,
}

unsafe extern "C" fn record(userdata: *mut c_void, stream: *mut SDL_AudioStream, _: i32, _: i32) {
    // SAFETY: `userdata` points to the live `Capture` passed to `SDL_OpenAudioDeviceStream`.
    let capture = unsafe { &mut *userdata.cast::<Capture>() };
    if capture.failed {
        return;
    }
    let mut samples = [0i16; 480];
    let bytes = std::mem::size_of_val(&samples) as i32;
    // SAFETY: `stream` is the live SDL audio stream passed to this callback.
    while unsafe { SDL_GetAudioStreamAvailable(stream) } >= bytes {
        // SAFETY: `stream` is live and `samples` is a writable buffer of `bytes` bytes.
        if unsafe { SDL_GetAudioStreamData(stream, samples.as_mut_ptr().cast(), bytes) } != bytes {
            capture.failed = true;
            capture.shared.notify(Notice::MicrophoneFailed(format!(
                "Controller microphone failed: {}",
                crate::sdl::error()
            )));
            break;
        }
        let mut encoded = [0u8; 960];
        for (dst, &sample) in encoded.as_chunks_mut::<2>().0.iter_mut().zip(&samples) {
            *dst = sample.to_le_bytes();
        }
        if capture.sender.try_send((Instant::now(), encoded)).is_ok() {
            capture.shared.wake();
        }
    }
}

struct Microphone {
    stream: *mut SDL_AudioStream,
    _capture: Box<Capture>,
    packets: Receiver<(Instant, [u8; 960])>,
}

impl Microphone {
    fn open(device: SDL_AudioDeviceID, shared: Arc<Shared>) -> Result<Self, String> {
        let (sender, packets) = sync_channel(4);
        let mut capture = Box::new(Capture {
            sender,
            shared,
            failed: false,
        });
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_S16,
            channels: 2,
            freq: 48000,
        };
        // SAFETY: `spec` is valid for the call; `capture` is heap-pinned in a `Box` owned by
        // `Microphone` and kept alive until `Drop` destroys `stream` (which drains callbacks).
        let stream = unsafe {
            SDL_OpenAudioDeviceStream(
                device,
                &spec,
                Some(record),
                (&mut *capture as *mut Capture).cast(),
            )
        };
        if stream.is_null() {
            return Err(format!(
                "Could not open the controller microphone: {}",
                crate::sdl::error()
            ));
        }
        let microphone = Self {
            stream,
            _capture: capture,
            packets,
        };
        // SAFETY: `stream` is non-null and was just opened by `SDL_OpenAudioDeviceStream`.
        if !unsafe { SDL_ResumeAudioStreamDevice(stream) } {
            return Err(format!(
                "Could not start the controller microphone: {}",
                crate::sdl::error()
            ));
        }
        Ok(microphone)
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        // SAFETY: `self.stream` is owned by `self`; destroying it waits for any active `record`
        // callback to finish before `_capture` is dropped.
        unsafe { SDL_DestroyAudioStream(self.stream) };
    }
}

pub fn valid_control(p: &[u8]) -> bool {
    p.len() >= 8
        && p[0] == 1
        && u16::from_le_bytes([p[2], p[3]]) < 16
        && ((p[1] == 2 && p.len() == 12 && p[4] & 15 == 0 && p[5] & !3 == 0)
            || (p[1] == 3 && p.len() == 8 && p[4] & !15 == 0 && p[5..8] == [0, 0, 0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(sequence: u32) -> Pcm {
        pcm_frames(sequence, 240, [32767, -32768])
    }

    fn pcm_frames(sequence: u32, frames: usize, sample: [i16; 2]) -> Pcm {
        let bytes = [sample[0].to_le_bytes(), sample[1].to_le_bytes()].concat();
        Pcm {
            controller: 0,
            sequence,
            samples: bytes.repeat(frames),
        }
    }

    #[test]
    fn short_callback_mixes_only_requested_frames_and_releases_playback() {
        let playback = Mutex::new(Playback::default());
        let mut scratch = [std::mem::MaybeUninit::new(19); MAX_CALLBACK_SAMPLES];
        assert_eq!(mix_playback(&playback, &mut scratch[..4]), &[0; 4]);
        let now = Instant::now();
        {
            let mut state = lock(&playback);
            state.speaker.offer(pcm_frames(0, 480, [100, -500]), now);
            state.headphones.offer(pcm_frames(0, 480, [400, 200]), now);
            state.haptics.offer(pcm_frames(0, 480, [-600, 800]), now);
        }
        let mixed = mix_playback(&playback, &mut scratch[..480]);
        let state = playback.try_lock().expect("queue lock released before SDL");
        assert_eq!(state.speaker.frames, 360);
        assert_eq!(&mixed[476..], &[500, -300, -600, 800]);
    }

    /// "Sound buffer" at 120 ms: a pause of 100 ms is not heard, and after a longer one the sound waits
    /// until that much is there again. Without it the headphones start with 10 ms, as before.
    #[test]
    fn the_headphones_hold_the_sound_buffer() {
        for floor_ms in [0, 120] {
            let start = Instant::now();
            let at = |ms: u64| start + Duration::from_millis(ms);
            let mut playback = Playback::default();
            playback.set_headphone_floor_us(floor_ms * 1_000);
            let q = &mut playback.headphones;
            let mut heard = Vec::new();
            let mut sequence = 0;
            for ms in (0..1_000).step_by(10) {
                // Nothing for 100 ms, then all of it at once; and nothing for 200 ms.
                let packets = match ms {
                    300..390 | 600..790 => 0,
                    390 => 20,
                    790 => 40,
                    _ => 2,
                };
                for _ in 0..packets {
                    q.offer(pcm_frames(sequence, 240, [1_000, 1_000]), at(ms));
                    sequence += 1;
                }
                let mut out = [0i16; 480 * 4];
                q.render(&mut out, 0, at(ms));
                heard.push(out[479 * 4] == 1_000);
            }
            let silent = |from: usize, to: usize| {
                heard[from / 10..to / 10]
                    .iter()
                    .filter(|heard| !**heard)
                    .count()
                    * 10
            };
            if floor_ms == 0 {
                assert_eq!(silent(0, 300), 0);
                assert!(silent(300, 390) >= 80);
            } else {
                assert_eq!(silent(0, 300), 110);
                assert_eq!(silent(300, 600), 0);
                assert!((60..=90).contains(&silent(600, 1_000)), "{heard:?}");
            }
        }
    }

    /// Silence in between does not shorten it: a sound after 100 to 300 ms without any comes as late
    /// as the first one.
    #[test]
    fn silence_does_not_shorten_the_sound_buffer_of_the_headphones() {
        for resumes in [150, 200, 300] {
            let start = Instant::now();
            let at = |ms: u64| start + Duration::from_millis(ms);
            let mut playback = Playback::default();
            playback.set_headphone_floor_us(120_000);
            let q = &mut playback.headphones;
            let mut again = None;
            for ms in (0..600).step_by(5) {
                let level = if ms == 0 || ms >= resumes { 1_000 } else { 0 };
                q.offer(pcm_frames((ms / 5) as u32, 240, [level, level]), at(ms));
                if ms % 10 == 5 {
                    let mut out = [0i16; 480 * 4];
                    q.render(&mut out, 0, at(ms));
                    if ms > 140 && again.is_none() && out[479 * 4] != 0 {
                        again = Some(ms - resumes);
                    }
                }
            }
            let late = again.expect("the sound after the silence");
            assert!((105..=135).contains(&late), "{late} ms after {resumes} ms");
        }
    }

    /// A short sound between silence is less than the floor: it is heard after that time.
    #[test]
    fn a_short_sound_is_heard_with_a_long_sound_buffer() {
        let now = Instant::now();
        let mut playback = Playback::default();
        playback.set_headphone_floor_us(120_000);
        let q = &mut playback.headphones;
        q.offer(pcm_frames(0, 240, [1_000, 1_000]), now);
        let mut out = [0i16; 240 * 4];
        q.render(&mut out, 0, now + Duration::from_millis(100));
        assert!(out.iter().all(|&sample| sample == 0));
        q.render(&mut out, 0, now + Duration::from_millis(140));
        assert_eq!(out[239 * 4], 1_000);
    }

    #[test]
    fn waveform_preserves_channels_rejects_old_packets_and_drops_stale_audio() {
        let now = Instant::now();
        let mut q = Queue::default();
        q.offer(pcm(u32::MAX), now);
        q.offer(pcm(0), now);
        q.offer(pcm(u32::MAX), now);
        assert_eq!(q.frames, 480);
        let mut out = [0i16; 480 * 4];
        q.render(&mut out, 2, now);
        // Channels 0/1 stay silent; actuator channels 2/3 reach full scale after fade-in.
        assert!(
            out.as_chunks::<4>()
                .0
                .iter()
                .all(|f| f[0] == 0 && f[1] == 0)
        );
        assert_eq!(
            &out[FADE_FRAMES * 4..(FADE_FRAMES + 1) * 4],
            &[0, 0, 32767, -32768]
        );
        assert_eq!(&out[479 * 4..480 * 4], &[0, 0, 32767, -32768]);
        // Wait for stale expiration (80 ms): queued packet is dropped instead of replayed.
        let mut fresh = Queue::default();
        fresh.offer(pcm(1), now);
        fresh.offer(pcm(2), now);
        let mut stale_out = [0i16; 480 * 4];
        fresh.render(&mut stale_out, 2, now + MAX_AGE);
        assert!(stale_out.iter().all(|&s| s == 0));
        assert!(!fresh.active(now + IDLE));
    }

    #[test]
    fn discontinuity_and_single_packet_gap_handling_and_control_is_bounded() {
        let mut q = Queue::default();
        let now = Instant::now();
        // A 1-packet sequence gap (1 -> 3) preserves already-queued audio.
        q.offer(pcm_frames(1, 240, [1000, -1000]), now);
        q.offer(pcm_frames(3, 240, [2000, -2000]), now);
        assert_eq!(q.frames, 480, "1-packet gap must not wipe queued audio");
        // A larger gap (3 -> 6) discards stale queued audio.
        q.offer(pcm_frames(6, 240, [3000, -3000]), now);
        assert_eq!(q.frames, 240);
        assert!(valid_control(&[1, 2, 0, 0, 0x10, 0, 42, 0, 0, 0, 0, 0]));
        assert!(!valid_control(&[1, 2, 0, 0, 1, 0, 42, 0, 0, 0, 0, 0]));
        assert!(!valid_control(&[1, 3, 16, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn three_packet_burst_drains_cleanly_at_11ms_and_21ms() {
        let t0 = Instant::now();
        let mut q = Queue::default();
        q.offer(pcm_frames(0, 240, [4000, -4000]), t0);
        q.offer(pcm_frames(1, 240, [6000, -6000]), t0);
        q.offer(pcm_frames(2, 240, [8000, -8000]), t0);

        // Callback #1 at +11 ms drains packets 0 & 1 (480 frames), leaving packet 2 buffered.
        let mut cb1 = [0i16; 480 * 4];
        q.render(&mut cb1, 0, t0 + Duration::from_millis(11));
        assert_eq!(q.frames, 240);
        assert_eq!(&cb1[239 * 4..239 * 4 + 2], &[4000, -4000]);
        assert_eq!(&cb1[479 * 4..479 * 4 + 2], &[6000, -6000]);

        // Callback #2 at +21 ms must NOT drop packet #3 as stale; it renders all 240 frames
        // and smoothly fades to silence over FADE_FRAMES instead of hard-truncating.
        let mut cb2 = [0i16; 480 * 4];
        q.render(&mut cb2, 0, t0 + Duration::from_millis(21));
        assert_eq!(q.frames, 0);
        assert_eq!(&cb2[0..2], &[8000, -8000]);
        assert_eq!(&cb2[239 * 4..239 * 4 + 2], &[8000, -8000]);
        let max_step = 8000 / FADE_FRAMES as i32 + 2;
        for f in 240..(240 + FADE_FRAMES) {
            let prev = i32::from(cb2[(f - 1) * 4]);
            let cur = i32::from(cb2[f * 4]);
            assert!(
                (prev - cur).abs() <= max_step,
                "click at frame {f}: {prev} -> {cur}"
            );
            assert!(cur <= prev);
        }
        assert_eq!(
            &cb2[(240 + FADE_FRAMES - 1) * 4..(240 + FADE_FRAMES - 1) * 4 + 2],
            &[0, 0]
        );
        assert!(cb2[(240 + FADE_FRAMES) * 4..].iter().all(|&s| s == 0));
    }

    #[test]
    fn start_watermark_and_underrun_fade_keep_sample_steps_bounded() {
        let t0 = Instant::now();
        let mut q = Queue::default();
        // Single packet while idle is held until the 480-frame watermark or idle flush.
        q.offer(pcm_frames(0, 240, [20_000, -20_000]), t0);
        let mut held = [0i16; 480 * 4];
        q.render(&mut held, 0, t0 + Duration::from_millis(5));
        assert!(
            held.iter().all(|&s| s == 0),
            "single packet must wait for watermark"
        );
        assert_eq!(q.frames, 240);

        // Once START_FLUSH_AGE elapses, a lone short SFX flushes with smooth fade-in and fade-out.
        let mut flushed = [0i16; 480 * 4];
        q.render(&mut flushed, 0, t0 + START_FLUSH_AGE);
        assert_eq!(q.frames, 0);
        let max_step = 20_000 / FADE_FRAMES as i32 + 2;
        let mut prev_l = 0i32;
        let mut prev_r = 0i32;
        for (i, frame) in flushed.as_chunks::<4>().0.iter().enumerate() {
            let (l, r) = (i32::from(frame[0]), i32::from(frame[1]));
            assert!(
                (l - prev_l).abs() <= max_step,
                "L step at {i}: {prev_l} -> {l}"
            );
            assert!(
                (r - prev_r).abs() <= max_step,
                "R step at {i}: {prev_r} -> {r}"
            );
            prev_l = l;
            prev_r = r;
        }
        assert_eq!(
            &flushed[FADE_FRAMES * 4..FADE_FRAMES * 4 + 2],
            &[20_000, -20_000]
        );
        assert_eq!(
            &flushed[(240 + FADE_FRAMES) * 4..(240 + FADE_FRAMES) * 4 + 2],
            &[0, 0]
        );
    }

    #[test]
    fn headphones_mix_surround_and_speaker_without_touching_haptics() {
        assert_eq!(downmix(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0]), [23170; 2]);
        assert_eq!(
            downmix(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            [11585; 2],
            "the subwoofer's channel on both sides"
        );
        assert_eq!(
            downmix(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, -0.5]),
            [11585, -11585]
        );
        let mut heights = [0.0; 12];
        heights[6] = 0.25;
        heights[8] = 0.25;
        heights[11] = -0.5;
        assert_eq!(
            downmix(&heights),
            [11585, -11585],
            "7.1.4's sides and heights"
        );
        let mut playback = Playback::default();
        assert!(!playback.headphones(&[1.0, -1.0], 2));
        playback.routed = true;
        assert!(playback.headphones(&[1.0, -1.0].repeat(480), 2));
        let now = Instant::now();
        playback.speaker.offer(pcm(0), now);
        playback.speaker.offer(pcm(1), now);
        playback.haptics.offer(pcm(0), now);
        playback.haptics.offer(pcm(1), now);
        let mut out = [0i16; 120 * 4];
        playback.speaker.render(&mut out, 0, now);
        playback.headphones.render(&mut out, 0, now);
        playback.haptics.render(&mut out, 2, now);
        assert_eq!(
            &out[FADE_FRAMES * 4..(FADE_FRAMES + 1) * 4],
            &[32767, -32768, 32767, -32768]
        );
        assert!(playback.headphones(&vec![1.0; 5760 * 2], 2));
        assert_eq!(
            playback.headphones.frames, MAX_FRAMES,
            "overflow evicts only oldest chunks"
        );
    }

    /// The amplitude of `hz` on one side of 48 kHz stereo, over whole seconds.
    fn level(stereo: &[u8], side: usize, hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        let frames = stereo.as_chunks::<4>().0;
        for (i, frame) in frames.iter().enumerate() {
            let s = f64::from(i16::from_le_bytes([frame[side * 2], frame[side * 2 + 1]])) / 32768.0;
            let (sin, cos) = (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin_cos();
            re += s * cos;
            im += s * sin;
        }
        2.0 * re.hypot(im) / frames.len() as f64
    }

    #[test]
    fn a_subwoofer_tone_reaches_both_sides_of_every_layout() {
        const TONES: [f64; 12] = [
            400.0, 500.0, 600.0, 40.0, 700.0, 800.0, 900.0, 1000.0, 1100.0, 1200.0, 1300.0, 1400.0,
        ];
        for channels in [6, 8, 12] {
            let pcm: Vec<f32> = (0..48_000 * channels)
                .map(|i| {
                    let (frame, channel) = (i / channels, i % channels);
                    let phase = std::f64::consts::TAU * TONES[channel] * frame as f64 / 48_000.0;
                    (0.1 * phase.sin()) as f32
                })
                .collect();
            let mut out = Vec::new();
            downmix_stereo_s16le(&pcm, channels, &mut out);
            for (channel, &hz) in TONES[..channels].iter().enumerate() {
                let expected = match channel {
                    0 | 1 => [1.0, 0.0],
                    2 => [0.707; 2],
                    3 => [0.354; 2],
                    _ => [0.707, 0.0],
                };
                for side in 0..2 {
                    let gain = level(&out, side, hz) / 0.1;
                    let wanted: f64 = expected[(side + channel) % 2];
                    assert!(
                        (gain - wanted).abs() < 0.01,
                        "{channels} ch, {hz} Hz: {gain}"
                    );
                }
            }
        }
    }

    #[test]
    fn headphones_s16le_recycles_chunk_buffers_without_reallocation() {
        let mut playback = Playback::default();
        assert!(!playback.is_routed());
        playback.routed = true;
        assert!(playback.is_routed());

        let mut stereo = Vec::new();
        let src = [0.5f32, -0.5].repeat(240);
        downmix_stereo_s16le(&src, 2, &mut stereo);
        assert_eq!(stereo.len(), 240 * 4);

        // Prime two chunks so rendering drains them into the recycle pool.
        assert!(playback.headphones_s16le(&stereo));
        assert!(playback.headphones_s16le(&stereo));
        let now = Instant::now();
        let mut out = [0i16; 480 * 4];
        playback.headphones.render(&mut out, 0, now);
        assert!(
            playback.headphones.recycle.len() >= 2,
            "rendered chunks must return to recycle pool instead of freeing in SDL callback"
        );
        let recycled_ptr = playback.headphones.recycle.last().unwrap().as_ptr();
        assert!(playback.headphones_s16le(&stereo));
        assert_eq!(
            playback.headphones.chunks.back().unwrap().pcm.as_ptr(),
            recycled_ptr,
            "steady-state headphones_s16le must reuse recycled buffer allocation"
        );
    }

    #[test]
    fn microphone_requires_permission_and_host_acceptance_and_stops_on_mute_or_removal() {
        let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
        unsafe {
            SDL_SetHint(SDL_HINT_AUDIO_DRIVER, c"dummy".as_ptr());
            assert!(SDL_InitSubSystem(SDL_INIT_AUDIO), "{}", crate::sdl::error());
        }
        {
            let shared = Shared::new(Arc::new(|| {}), 2);
            let mut audio =
                Audio::open(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, std::ptr::null_mut()).unwrap();
            audio.set_input(Some(SDL_AUDIO_DEVICE_DEFAULT_RECORDING));
            assert_eq!(audio.status(true, false), 3);
            assert!(!audio.capture(true, false, &shared).unwrap());
            audio.control(&[1, 3, 0, 0, 3, 0, 0, 0], std::ptr::null_mut());
            assert!(!audio.capture(false, false, &shared).unwrap());
            assert!(!audio.capture(true, true, &shared).unwrap());
            assert!(audio.capture(true, false, &shared).unwrap());
            let deadline = Instant::now() + Duration::from_secs(1);
            let packet = loop {
                if let Some(packet) = audio.microphone_packet(5) {
                    break packet;
                }
                assert!(
                    Instant::now() < deadline,
                    "dummy capture did not produce audio"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            let pcm = nightjar_core::control::haptics::decode(&packet).unwrap();
            assert_eq!((pcm.controller, pcm.frames()), (5, 240));
            audio.headphone_override = Some(true);
            audio.update(std::ptr::null_mut());
            assert!(lock(&audio.playback).routed);
            assert_eq!(audio.status(true, false), 7);
            audio.control(
                &[1, 2, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0x10],
                std::ptr::null_mut(),
            );
            assert!(audio.host_muted);
            assert_eq!(audio.status(true, false), 15);
            assert!(!audio.capture(true, false, &shared).unwrap());
            assert!(audio.microphone_packet(0).is_none());
            audio.host_muted = false;
            assert!(audio.capture(true, false, &shared).unwrap());
            assert!(!audio.removed(SDL_AUDIO_DEVICE_DEFAULT_RECORDING));
            assert!(!audio.capture(true, false, &shared).unwrap());
            assert_eq!(audio.status(true, false), 5);
            audio.control(&[1, 3, 0, 0, 0, 0, 0, 0], std::ptr::null_mut());
            audio.update(std::ptr::null_mut());
            assert!(!lock(&audio.playback).routed);
        }
        unsafe { SDL_Quit() };
    }
}
