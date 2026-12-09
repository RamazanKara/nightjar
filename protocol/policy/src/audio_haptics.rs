//! Client-side real-time audio-to-haptics DSP engine, lock-free SPSC PCM ring buffer, and
//! authored-rumble-priority mixer shared across Nightjar clients.
//!
//! Architecture & design notes:
//! - Independent GPL-3.0 DSP implementation inspired by `AlkaidLab/moonlight-audio-haptics` and
//!   `qiin2333/moonlight-vplus` (`AudioVibrationService.kt`).
//! - Zero I/O, zero clocks, and zero `unsafe` code. Callers supply timestamps (`now_ms`) and PCM
//!   blocks deterministically.
//! - [`SpscPcmRing`] provides a wait-free, allocation-free tap so the audio render thread never
//!   blocks or allocates when feeding the dedicated analyzer thread.
//! - [`AudioHapticsDsp`] runs three 2nd-order RBJ biquad bands (120 Hz sub-bass LPF, 220 Hz punch
//!   BPF, 1200 Hz presence BPF), fast/slow envelope followers, an adaptive onset/beat detector,
//!   three scene modes (`Game`, `Music`, `Auto`), intensity boost with soft limiting, and a
//!   soft-knee noise gate.
//! - [`RumblePriorityMixer`] guarantees that real game rumble (host rumble and authored waveform
//!   fallback) always takes priority over audio-derived haptics without fighting.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicI16, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::controller::MAX_GAMEPADS;

/// Scene adaptation profile for audio-to-haptics synthesis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneMode {
    /// Sustained low-frequency bass and explosions/impacts.
    Game = 0,
    /// Rhythmic beat-pulse transients with a light groove bed.
    Music = 1,
    /// Smoothly adapts between Game and Music based on beat regularity.
    #[default]
    Auto = 2,
}

impl SceneMode {
    pub const ALL: [Self; 3] = [Self::Game, Self::Music, Self::Auto];

    pub fn from_key(key: Option<&str>) -> Self {
        match key {
            Some("game") => Self::Game,
            Some("music") => Self::Music,
            _ => Self::Auto,
        }
    }

    pub fn from_ordinal(ordinal: i32) -> Self {
        match ordinal {
            0 => Self::Game,
            1 => Self::Music,
            _ => Self::Auto,
        }
    }

    pub const fn ordinal(self) -> i32 {
        self as i32
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Music => "music",
            Self::Auto => "auto",
        }
    }
}

/// Output routing target for client-side audio-to-haptics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputTarget {
    /// Android device vibrator (`Vibrator` / `VibratorManager`).
    #[default]
    Device = 0,
    /// Connected rumble-capable gamepad(s).
    Controller = 1,
    /// Both device vibrator and connected controller(s) simultaneously.
    Both = 2,
}

impl OutputTarget {
    pub const ALL: [Self; 3] = [Self::Device, Self::Controller, Self::Both];

    pub fn from_key(key: Option<&str>) -> Self {
        match key {
            Some("controller") => Self::Controller,
            Some("both") => Self::Both,
            _ => Self::Device,
        }
    }

    pub fn from_ordinal(ordinal: i32) -> Self {
        match ordinal {
            1 => Self::Controller,
            2 => Self::Both,
            _ => Self::Device,
        }
    }

    pub const fn ordinal(self) -> i32 {
        self as i32
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Controller => "controller",
            Self::Both => "both",
        }
    }

    pub const fn routes_to_device(self) -> bool {
        matches!(self, Self::Device | Self::Both)
    }

    pub const fn routes_to_controller(self) -> bool {
        matches!(self, Self::Controller | Self::Both)
    }
}

/// User-tunable configuration for [`AudioHapticsDsp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioHapticsConfig {
    pub enabled: bool,
    pub scene: SceneMode,
    pub target: OutputTarget,
    /// Gain percentage (`10..=200`, default `100`; values above 100 provide soft-limited boost).
    pub intensity_pct: u16,
    /// Noise gate percentage (`0..=100`, default `15`).
    pub noise_gate_pct: u8,
}

impl Default for AudioHapticsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            scene: SceneMode::Auto,
            target: OutputTarget::Device,
            intensity_pct: 100,
            noise_gate_pct: 15,
        }
    }
}

impl AudioHapticsConfig {
    pub fn clamped(self) -> Self {
        Self {
            enabled: self.enabled,
            scene: self.scene,
            target: self.target,
            intensity_pct: self.intensity_pct.clamp(10, 200),
            noise_gate_pct: self.noise_gate_pct.min(100),
        }
    }
}

/// Analyzed haptic frame emitted per DSP analysis step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HapticFrame {
    pub continuous_low: f32,
    pub continuous_high: f32,
    pub transient_low: f32,
    pub transient_high: f32,
    pub transient_duration_ms: u16,
    pub has_transient: bool,
    pub detected_scene: SceneMode,
    pub music_blend: f32,
    /// Combined single-motor amplitude (`0..=255`) for Android `Vibrator`.
    pub device_amplitude: u8,
    /// Low-frequency (heavy) controller motor level (`0..=65535`).
    pub gamepad_low: u16,
    /// High-frequency (fine) controller motor level (`0..=65535`).
    pub gamepad_high: u16,
}

/// Direct Form II Transposed 2nd-order biquad filter (RBJ Audio EQ Cookbook).
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn low_pass(sample_rate: f32, cutoff_hz: f32, q: f32) -> Self {
        let freq = cutoff_hz.clamp(10.0, sample_rate * 0.45);
        let omega = 2.0 * PI * freq / sample_rate;
        let cos_w = omega.cos();
        let alpha = omega.sin() / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos_w) * 0.5) / a0,
            b1: (1.0 - cos_w) / a0,
            b2: ((1.0 - cos_w) * 0.5) / a0,
            a1: (-2.0 * cos_w) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Constant 0 dB peak gain band-pass filter.
    fn band_pass(sample_rate: f32, center_hz: f32, q: f32) -> Self {
        let freq = center_hz.clamp(20.0, sample_rate * 0.45);
        let omega = 2.0 * PI * freq / sample_rate;
        let cos_w = omega.cos();
        let alpha = omega.sin() / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b1: 0.0,
            b2: -alpha / a0,
            a1: (-2.0 * cos_w) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

const ONSET_HISTORY: usize = 8;

/// Real-time audio-to-haptics DSP analyzer.
#[derive(Clone, Debug)]
pub struct AudioHapticsDsp {
    config: AudioHapticsConfig,
    sample_rate: u32,
    sub_lpf: Biquad,
    punch_bpf: Biquad,
    presence_bpf: Biquad,
    sub_fast: f32,
    sub_slow: f32,
    punch_fast: f32,
    punch_slow: f32,
    presence_fast: f32,
    since_last_onset_ms: f32,
    onset_intervals_ms: [f32; ONSET_HISTORY],
    onset_count: usize,
    onset_write: usize,
    rhythm_confidence: f32,
    music_blend: f32,
    active_transient_low: f32,
    active_transient_high: f32,
    transient_remaining_ms: f32,
}

impl Default for AudioHapticsDsp {
    fn default() -> Self {
        Self::new(48_000, AudioHapticsConfig::default())
    }
}

impl AudioHapticsDsp {
    pub fn new(sample_rate: u32, config: AudioHapticsConfig) -> Self {
        let mut dsp = Self {
            config: config.clamped(),
            sample_rate: 0,
            sub_lpf: Biquad::identity(),
            punch_bpf: Biquad::identity(),
            presence_bpf: Biquad::identity(),
            sub_fast: 0.0,
            sub_slow: 0.0,
            punch_fast: 0.0,
            punch_slow: 0.0,
            presence_fast: 0.0,
            since_last_onset_ms: 1000.0,
            onset_intervals_ms: [0.0; ONSET_HISTORY],
            onset_count: 0,
            onset_write: 0,
            rhythm_confidence: 0.0,
            music_blend: match config.scene {
                SceneMode::Game => 0.0,
                SceneMode::Music => 1.0,
                SceneMode::Auto => 0.0,
            },
            active_transient_low: 0.0,
            active_transient_high: 0.0,
            transient_remaining_ms: 0.0,
        };
        dsp.configure_sample_rate(sample_rate);
        dsp
    }

    pub fn config(&self) -> AudioHapticsConfig {
        self.config
    }

    pub fn set_config(&mut self, config: AudioHapticsConfig) {
        let next = config.clamped();
        if !next.enabled && self.config.enabled {
            self.reset();
        }
        if next.scene != self.config.scene {
            match next.scene {
                SceneMode::Game => self.music_blend = 0.0,
                SceneMode::Music => self.music_blend = 1.0,
                SceneMode::Auto => {}
            }
        }
        self.config = next;
    }

    pub fn reset(&mut self) {
        self.sub_lpf.reset();
        self.punch_bpf.reset();
        self.presence_bpf.reset();
        self.sub_fast = 0.0;
        self.sub_slow = 0.0;
        self.punch_fast = 0.0;
        self.punch_slow = 0.0;
        self.presence_fast = 0.0;
        self.since_last_onset_ms = 1000.0;
        self.onset_intervals_ms = [0.0; ONSET_HISTORY];
        self.onset_count = 0;
        self.onset_write = 0;
        self.rhythm_confidence = 0.0;
        self.music_blend = match self.config.scene {
            SceneMode::Music => 1.0,
            SceneMode::Game | SceneMode::Auto => 0.0,
        };
        self.active_transient_low = 0.0;
        self.active_transient_high = 0.0;
        self.transient_remaining_ms = 0.0;
    }

    fn configure_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.clamp(8_000, 192_000);
        if sr == self.sample_rate {
            return;
        }
        self.sample_rate = sr;
        let sr_f = sr as f32;
        self.sub_lpf = Biquad::low_pass(sr_f, 120.0, 0.707_106_77);
        self.punch_bpf = Biquad::band_pass(sr_f, 220.0, 1.0);
        self.presence_bpf = Biquad::band_pass(sr_f, 1_200.0, 1.0);
    }

    /// Processes a mono `i16` PCM block at `sample_rate` and produces the resulting haptic frame.
    pub fn process_mono(&mut self, samples: &[i16], sample_rate: u32) -> HapticFrame {
        if !self.config.enabled || samples.is_empty() {
            return HapticFrame {
                detected_scene: self.detected_scene(),
                music_blend: self.music_blend,
                ..HapticFrame::default()
            };
        }
        self.configure_sample_rate(sample_rate);
        let dt_ms = (samples.len() as f32 * 1000.0) / (self.sample_rate as f32);

        let mut sub_sq = 0.0f32;
        let mut punch_sq = 0.0f32;
        let mut presence_sq = 0.0f32;
        for &raw in samples {
            let x = f32::from(raw) * (1.0 / 32768.0);
            let sub = self.sub_lpf.process(x);
            let punch = self.punch_bpf.process(x);
            let pres = self.presence_bpf.process(x);
            sub_sq += sub * sub;
            punch_sq += punch * punch;
            presence_sq += pres * pres;
        }

        let inv_n = 1.0 / (samples.len() as f32);
        let sub_rms = (sub_sq * inv_n).sqrt();
        let punch_rms = (punch_sq * inv_n).sqrt();
        let presence_rms = (presence_sq * inv_n).sqrt();

        // Asymmetric envelope followers (fast attack, smooth release).
        self.sub_fast = follow_env(self.sub_fast, sub_rms, dt_ms, 8.0, 55.0);
        self.sub_slow = follow_env(self.sub_slow, sub_rms, dt_ms, 260.0, 520.0);
        self.punch_fast = follow_env(self.punch_fast, punch_rms, dt_ms, 3.0, 30.0);
        self.punch_slow = follow_env(self.punch_slow, punch_rms, dt_ms, 220.0, 460.0);
        self.presence_fast = follow_env(self.presence_fast, presence_rms, dt_ms, 3.0, 25.0);

        let gate = noise_gate_threshold(self.config.noise_gate_pct);
        let flux = (self.punch_fast - 1.32 * self.punch_slow).max(0.0) * 1.45
            + (self.sub_fast - 1.22 * self.sub_slow).max(0.0) * 0.95;

        self.since_last_onset_ms = (self.since_last_onset_ms + dt_ms).min(10_000.0);
        let refractory_ms = lerp(90.0, 115.0, self.music_blend);
        let onset_threshold = gate * 0.65 + 0.024;
        let onset = flux > onset_threshold
            && (self.sub_fast > gate || self.punch_fast > gate)
            && self.since_last_onset_ms >= refractory_ms;

        if onset {
            let interval = self.since_last_onset_ms;
            self.since_last_onset_ms = 0.0;
            if (220.0..=1_100.0).contains(&interval) {
                self.onset_intervals_ms[self.onset_write] = interval;
                self.onset_write = (self.onset_write + 1) % ONSET_HISTORY;
                if self.onset_count < ONSET_HISTORY {
                    self.onset_count += 1;
                }
                let target_conf = self.compute_rhythm_regularity();
                let alpha = exp_alpha(dt_ms.max(interval), 450.0);
                self.rhythm_confidence += (target_conf - self.rhythm_confidence) * alpha;
            }
        } else if self.since_last_onset_ms > 1_150.0 {
            let decay = exp_alpha(dt_ms, 700.0);
            self.rhythm_confidence *= 1.0 - decay;
            if self.rhythm_confidence < 0.01 {
                self.rhythm_confidence = 0.0;
                self.onset_count = 0;
            }
        }

        // Update scene blend smoothly.
        self.music_blend = match self.config.scene {
            SceneMode::Game => 0.0,
            SceneMode::Music => 1.0,
            SceneMode::Auto => {
                let target = self.rhythm_confidence;
                let alpha = exp_alpha(dt_ms, 900.0);
                (self.music_blend + (target - self.music_blend) * alpha).clamp(0.0, 1.0)
            }
        };

        // Game profile: sustained low-frequency bass + impact transients.
        let game_cont_low = apply_gate(self.sub_fast * 1.75 + self.punch_fast * 0.35, gate);
        let game_cont_high = apply_gate(self.presence_fast * 0.85 + self.punch_fast * 0.28, gate);
        let game_trans_low = if onset {
            apply_gate(flux * 1.85 + self.sub_fast * 0.75, gate)
        } else {
            0.0
        };
        let game_trans_high = if onset {
            apply_gate(flux * 1.45 + self.presence_fast * 0.85, gate)
        } else {
            0.0
        };

        // Music profile: crisp beat-pulse transients + subtle groove bed.
        let music_cont_low = apply_gate(self.sub_fast * 0.55, gate) * 0.28;
        let music_cont_high = apply_gate(self.presence_fast * 0.30, gate) * 0.16;
        let music_trans_low = if onset {
            apply_gate(flux * 2.25 + self.sub_fast * 1.10, gate)
        } else {
            0.0
        };
        let music_trans_high = if onset {
            apply_gate(flux * 1.95 + self.presence_fast * 1.15, gate)
        } else {
            0.0
        };

        let gain = f32::from(self.config.intensity_pct) * 0.01;
        let cont_low = soft_limit(lerp(game_cont_low, music_cont_low, self.music_blend) * gain);
        let cont_high = soft_limit(lerp(game_cont_high, music_cont_high, self.music_blend) * gain);
        let new_trans_low =
            soft_limit(lerp(game_trans_low, music_trans_low, self.music_blend) * gain);
        let new_trans_high =
            soft_limit(lerp(game_trans_high, music_trans_high, self.music_blend) * gain);

        let transient_duration_ms = lerp(35.0, 24.0, self.music_blend).round() as u16;
        let has_transient = onset && (new_trans_low > 0.02 || new_trans_high > 0.02);
        if has_transient {
            self.active_transient_low = new_trans_low;
            self.active_transient_high = new_trans_high;
            self.transient_remaining_ms = f32::from(transient_duration_ms);
        } else if self.transient_remaining_ms > 0.0 {
            self.transient_remaining_ms = (self.transient_remaining_ms - dt_ms).max(0.0);
            let decay = self.transient_remaining_ms / f32::from(transient_duration_ms.max(1));
            self.active_transient_low *= decay;
            self.active_transient_high *= decay;
            if self.transient_remaining_ms <= 0.0 {
                self.active_transient_low = 0.0;
                self.active_transient_high = 0.0;
            }
        }

        let effective_low = cont_low.max(self.active_transient_low).clamp(0.0, 1.0);
        let effective_high = cont_high.max(self.active_transient_high).clamp(0.0, 1.0);

        let gamepad_low = (effective_low * 65535.0).round().clamp(0.0, 65535.0) as u16;
        let gamepad_high = (effective_high * 65535.0).round().clamp(0.0, 65535.0) as u16;
        let device_norm = (effective_low * 0.80 + effective_high * 0.35).clamp(0.0, 1.0);
        let device_amplitude = if device_norm < 0.02 {
            0
        } else {
            (device_norm * 255.0).round().clamp(1.0, 255.0) as u8
        };

        HapticFrame {
            continuous_low: cont_low,
            continuous_high: cont_high,
            transient_low: if has_transient { new_trans_low } else { 0.0 },
            transient_high: if has_transient { new_trans_high } else { 0.0 },
            transient_duration_ms: if has_transient {
                transient_duration_ms
            } else {
                0
            },
            has_transient,
            detected_scene: self.detected_scene(),
            music_blend: self.music_blend,
            device_amplitude,
            gamepad_low,
            gamepad_high,
        }
    }

    fn detected_scene(&self) -> SceneMode {
        match self.config.scene {
            SceneMode::Game => SceneMode::Game,
            SceneMode::Music => SceneMode::Music,
            SceneMode::Auto => {
                if self.music_blend >= 0.45 {
                    SceneMode::Music
                } else {
                    SceneMode::Game
                }
            }
        }
    }

    fn compute_rhythm_regularity(&self) -> f32 {
        if self.onset_count < 3 {
            return 0.0;
        }
        let n = self.onset_count as f32;
        let sum: f32 = self.onset_intervals_ms[..self.onset_count].iter().sum();
        let mean = sum / n;
        if !(240.0..=1_050.0).contains(&mean) {
            return 0.0;
        }
        let var: f32 = self.onset_intervals_ms[..self.onset_count]
            .iter()
            .map(|&v| {
                let d = v - mean;
                d * d
            })
            .sum();
        let std = (var / n).sqrt();
        let cv = std / mean;
        // Tight tempo regularity (cv < 0.28) indicates rhythmic music; high cv indicates game impacts.
        (1.0 - cv / 0.28).clamp(0.0, 1.0)
    }
}

#[inline]
fn exp_alpha(dt_ms: f32, tau_ms: f32) -> f32 {
    if tau_ms <= 0.0 {
        return 1.0;
    }
    (1.0 - (-dt_ms / tau_ms).exp()).clamp(0.0, 1.0)
}

#[inline]
fn follow_env(current: f32, target: f32, dt_ms: f32, attack_ms: f32, release_ms: f32) -> f32 {
    let tau = if target > current {
        attack_ms
    } else {
        release_ms
    };
    current + (target - current) * exp_alpha(dt_ms, tau)
}

#[inline]
fn noise_gate_threshold(noise_gate_pct: u8) -> f32 {
    0.002 + (f32::from(noise_gate_pct.min(100)) * 0.01) * 0.248
}

#[inline]
fn apply_gate(value: f32, gate: f32) -> f32 {
    if value <= gate {
        0.0
    } else {
        ((value - gate) / (1.0 - gate).max(0.01)).clamp(0.0, 1.5)
    }
}

#[inline]
fn soft_limit(value: f32) -> f32 {
    if value <= 0.0 {
        0.0
    } else if value <= 0.85 {
        value
    } else {
        (0.85 + 0.15 * ((value - 0.85) / 0.15).tanh()).clamp(0.0, 1.0)
    }
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// Power-of-two capacity of [`SpscPcmRing`] in mono `i16` samples (~170 ms at 48 kHz).
pub const SPSC_RING_CAPACITY: usize = 8192;
const SPSC_RING_MASK: usize = SPSC_RING_CAPACITY - 1;

/// Wait-free, lock-free, allocation-free Single-Producer Single-Consumer mono PCM ring buffer.
///
/// Uses `AtomicI16` slots with Acquire/Release cursor publication so there is zero `unsafe` code
/// and the audio render thread never blocks or allocates.
pub struct SpscPcmRing {
    slots: Box<[AtomicI16]>,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
    clear_to: AtomicUsize,
    clear_pending: AtomicBool,
    sample_rate: AtomicU32,
    dropped_frames: AtomicU64,
}

impl Default for SpscPcmRing {
    fn default() -> Self {
        Self::new()
    }
}

impl SpscPcmRing {
    pub fn new() -> Self {
        let mut vec = Vec::with_capacity(SPSC_RING_CAPACITY);
        for _ in 0..SPSC_RING_CAPACITY {
            vec.push(AtomicI16::new(0));
        }
        Self {
            slots: vec.into_boxed_slice(),
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
            clear_to: AtomicUsize::new(0),
            clear_pending: AtomicBool::new(false),
            sample_rate: AtomicU32::new(48_000),
            dropped_frames: AtomicU64::new(0),
        }
    }

    /// Downmixes interleaved PCM (`channels` >= 1) and pushes as many frames as fit without
    /// blocking. Excess frames are dropped immediately and counted in [`Self::dropped_frames`].
    pub fn try_push_interleaved(&self, pcm: &[i16], channels: usize, sample_rate: u32) -> usize {
        if channels == 0 || pcm.is_empty() {
            return 0;
        }
        let frames = pcm.len() / channels;
        if frames == 0 {
            return 0;
        }
        if sample_rate > 0 {
            self.sample_rate.store(sample_rate, Ordering::Relaxed);
        }
        let write = self.write_pos.load(Ordering::Relaxed);
        let read = self.read_pos.load(Ordering::Acquire);
        let used = write.wrapping_sub(read);
        let free = SPSC_RING_CAPACITY.saturating_sub(used);
        let to_write = frames.min(free);
        if to_write < frames {
            self.dropped_frames
                .fetch_add((frames - to_write) as u64, Ordering::Relaxed);
        }
        if to_write == 0 {
            return 0;
        }
        for i in 0..to_write {
            let base = i * channels;
            let mono = downmix_frame_mono(&pcm[base..base + channels]);
            self.slots[write.wrapping_add(i) & SPSC_RING_MASK].store(mono, Ordering::Relaxed);
        }
        self.write_pos
            .store(write.wrapping_add(to_write), Ordering::Release);
        to_write
    }

    /// Pops up to `dst.len()` mono samples and returns `(count, sample_rate_hz)`.
    ///
    /// Must be called only by the single consumer (or serialized by the caller). Honors any
    /// cross-thread [`Self::request_clear`] watermark safely on the consumer side.
    pub fn pop_into(&self, dst: &mut [i16]) -> (usize, u32) {
        let mut read = self.read_pos.load(Ordering::Relaxed);
        let clear_taken = self.clear_pending.swap(false, Ordering::AcqRel);
        let write = self.write_pos.load(Ordering::Acquire);
        let rate = self.sample_rate.load(Ordering::Relaxed);
        if clear_taken {
            let target = self.clear_to.load(Ordering::Acquire);
            let dist_r_to_target = target.wrapping_sub(read);
            let dist_r_to_w = write.wrapping_sub(read);
            read = if dist_r_to_target <= dist_r_to_w {
                target
            } else {
                write
            };
            self.read_pos.store(read, Ordering::Release);
        }
        if dst.is_empty() {
            return (0, rate);
        }
        let avail = write.wrapping_sub(read);
        let to_read = avail.min(dst.len());
        if to_read == 0 {
            return (0, rate);
        }
        for (i, out) in dst.iter_mut().take(to_read).enumerate() {
            *out = self.slots[read.wrapping_add(i) & SPSC_RING_MASK].load(Ordering::Relaxed);
        }
        self.read_pos
            .store(read.wrapping_add(to_read), Ordering::Release);
        (to_read, rate)
    }

    /// Requests that the consumer discard all samples written up to this point without touching
    /// `read_pos` from a non-consumer thread. Samples pushed after this call are preserved.
    pub fn request_clear(&self) {
        let write = self.write_pos.load(Ordering::Acquire);
        self.clear_to.store(write, Ordering::Release);
        self.clear_pending.store(true, Ordering::Release);
    }

    /// Discards all buffered samples immediately. Caller must guarantee single-consumer exclusion.
    pub fn clear(&self) {
        self.clear_pending.store(false, Ordering::Release);
        let write = self.write_pos.load(Ordering::Acquire);
        self.read_pos.store(write, Ordering::Release);
    }

    pub fn buffered_len(&self) -> usize {
        let write = self.write_pos.load(Ordering::Acquire);
        let read = self.read_pos.load(Ordering::Acquire);
        write.wrapping_sub(read).min(SPSC_RING_CAPACITY)
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate.load(Ordering::Relaxed)
    }
}

/// Downmixes one interleaved audio frame to mono `i16`, giving LFE (channel 3 in 5.1/7.1/7.1.4)
/// extra weight so subwoofer bass is faithfully preserved for haptics.
#[inline]
fn downmix_frame_mono(frame: &[i16]) -> i16 {
    let sum = match frame.len() {
        0 => 0,
        1 => i32::from(frame[0]),
        2 => (i32::from(frame[0]) + i32::from(frame[1])) / 2,
        3 => (i32::from(frame[0]) + i32::from(frame[1]) + i32::from(frame[2])) / 3,
        4 => {
            (i32::from(frame[0]) + i32::from(frame[1]) + i32::from(frame[2]) + i32::from(frame[3]))
                / 4
        }
        _ => {
            // Standard Moonlight surround order (5.1/7.1/7.1.4): FL(0), FR(1), C(2), LFE(3)...
            let fl_fr = (i32::from(frame[0]) + i32::from(frame[1])) / 2;
            let center = i32::from(frame[2]) / 3;
            let lfe = (i32::from(frame[3]) * 3) / 2;
            fl_fr + center + lfe
        }
    };
    sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

/// Holdover window after authored/host rumble drops to zero before audio-to-haptics resumes,
/// preventing rapid pulsed game rumble from fighting audio-derived vibration.
pub const AUTHORED_RUMBLE_COOLDOWN_MS: u64 = 150;

/// Expiry timeout for authored waveform PCM-to-rumble fallback packets without fresh arrivals.
pub const AUTHORED_PCM_FALLBACK_EXPIRY_MS: u64 = 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SlotSources {
    host_low: u16,
    host_high: u16,
    last_host_active_ms: Option<u64>,
    authored_fallback_low: u16,
    authored_fallback_high: u16,
    authored_fallback_expires_ms: u64,
    hardware_waveform_active: bool,
    audio_low: u16,
    audio_high: u16,
}

/// Per-controller rumble priority mixer ensuring real game rumble (host motor commands, hardware
/// waveform playback, or authored waveform-to-rumble fallback) always takes precedence over
/// client-side audio-to-haptics.
#[derive(Clone, Debug)]
pub struct RumblePriorityMixer {
    slots: [SlotSources; MAX_GAMEPADS],
    device_host_amp: u8,
    last_device_host_active_ms: Option<u64>,
    device_audio_amp: u8,
}

impl Default for RumblePriorityMixer {
    fn default() -> Self {
        Self::new()
    }
}

impl RumblePriorityMixer {
    pub fn new() -> Self {
        Self {
            slots: [SlotSources::default(); MAX_GAMEPADS],
            device_host_amp: 0,
            last_device_host_active_ms: None,
            device_audio_amp: 0,
        }
    }

    pub fn set_host_rumble(&mut self, slot: usize, low: u16, high: u16, now_ms: u64) {
        let Some(s) = self.slots.get_mut(slot) else {
            return;
        };
        s.host_low = low;
        s.host_high = high;
        if low != 0 || high != 0 {
            s.last_host_active_ms = Some(now_ms);
        }
    }

    pub fn set_authored_fallback(&mut self, slot: usize, low: u16, high: u16, now_ms: u64) {
        let Some(s) = self.slots.get_mut(slot) else {
            return;
        };
        s.authored_fallback_low = low;
        s.authored_fallback_high = high;
        if low != 0 || high != 0 {
            s.authored_fallback_expires_ms = now_ms.saturating_add(AUTHORED_PCM_FALLBACK_EXPIRY_MS);
            s.last_host_active_ms = Some(now_ms);
        } else {
            s.authored_fallback_expires_ms = 0;
        }
    }

    pub fn clear_authored_fallback(&mut self, slot: usize) {
        if let Some(s) = self.slots.get_mut(slot) {
            s.authored_fallback_low = 0;
            s.authored_fallback_high = 0;
            s.authored_fallback_expires_ms = 0;
        }
    }

    pub fn set_hardware_waveform_active(&mut self, slot: usize, active: bool) {
        if let Some(s) = self.slots.get_mut(slot) {
            s.hardware_waveform_active = active;
            if active {
                s.authored_fallback_low = 0;
                s.authored_fallback_high = 0;
                s.authored_fallback_expires_ms = 0;
            }
        }
    }

    pub fn set_audio_haptics(&mut self, slot: usize, low: u16, high: u16) {
        if let Some(s) = self.slots.get_mut(slot) {
            s.audio_low = low;
            s.audio_high = high;
        }
    }

    pub fn set_all_audio_haptics(&mut self, low: u16, high: u16) {
        for s in &mut self.slots {
            s.audio_low = low;
            s.audio_high = high;
        }
    }

    pub fn clear_slot(&mut self, slot: usize) {
        if let Some(s) = self.slots.get_mut(slot) {
            *s = SlotSources::default();
        }
    }

    pub fn is_authored_active(&self, slot: usize, now_ms: u64) -> bool {
        let Some(s) = self.slots.get(slot) else {
            return false;
        };
        if s.hardware_waveform_active {
            return true;
        }
        let fallback_active = (s.authored_fallback_low != 0 || s.authored_fallback_high != 0)
            && now_ms < s.authored_fallback_expires_ms;
        if s.host_low != 0 || s.host_high != 0 || fallback_active {
            return true;
        }
        s.last_host_active_ms
            .is_some_and(|t| now_ms.saturating_sub(t) < AUTHORED_RUMBLE_COOLDOWN_MS)
    }

    /// Resolves `(low, high)` motor levels for `slot` at `now_ms`.
    pub fn effective_motors(&self, slot: usize, now_ms: u64) -> (u16, u16) {
        let Some(s) = self.slots.get(slot) else {
            return (0, 0);
        };
        if s.hardware_waveform_active {
            return (0, 0);
        }
        let (fb_low, fb_high) = if now_ms < s.authored_fallback_expires_ms {
            (s.authored_fallback_low, s.authored_fallback_high)
        } else {
            (0, 0)
        };
        let authored_low = s.host_low.max(fb_low);
        let authored_high = s.host_high.max(fb_high);
        if authored_low != 0 || authored_high != 0 {
            return (authored_low, authored_high);
        }
        if s.last_host_active_ms
            .is_some_and(|t| now_ms.saturating_sub(t) < AUTHORED_RUMBLE_COOLDOWN_MS)
        {
            return (0, 0);
        }
        (s.audio_low, s.audio_high)
    }

    pub fn set_device_host_amplitude(&mut self, amp: u8, now_ms: u64) {
        self.device_host_amp = amp;
        if amp != 0 {
            self.last_device_host_active_ms = Some(now_ms);
        }
    }

    pub fn set_device_audio_amplitude(&mut self, amp: u8) {
        self.device_audio_amp = amp;
    }

    /// Returns true if host-authored device rumble is active or within its holdover cooldown.
    pub fn is_device_authored_active(&self, now_ms: u64) -> bool {
        if self.device_host_amp != 0 {
            return true;
        }
        self.last_device_host_active_ms
            .is_some_and(|t| now_ms.saturating_sub(t) < AUTHORED_RUMBLE_COOLDOWN_MS)
    }

    /// Resolves effective device vibrator amplitude (`0..=255`), prioritizing real host rumble.
    pub fn effective_device_amplitude(&self, now_ms: u64) -> u8 {
        if self.device_host_amp != 0 {
            return self.device_host_amp;
        }
        if self
            .last_device_host_active_ms
            .is_some_and(|t| now_ms.saturating_sub(t) < AUTHORED_RUMBLE_COOLDOWN_MS)
        {
            return 0;
        }
        self.device_audio_amp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_wave(freq_hz: f32, sample_rate: u32, frames: usize, amp: f32) -> Vec<i16> {
        (0..frames)
            .map(|i| {
                let phase = 2.0 * PI * freq_hz * (i as f32) / (sample_rate as f32);
                (phase.sin() * amp * 32767.0)
                    .round()
                    .clamp(-32768.0, 32767.0) as i16
            })
            .collect()
    }

    #[test]
    fn disabled_dsp_produces_silence_and_zero_cost() {
        let mut dsp = AudioHapticsDsp::new(48_000, AudioHapticsConfig::default());
        let bass = sine_wave(60.0, 48_000, 480, 0.9);
        let frame = dsp.process_mono(&bass, 48_000);
        assert_eq!(frame.device_amplitude, 0);
        assert_eq!(frame.gamepad_low, 0);
        assert_eq!(frame.gamepad_high, 0);
        assert!(!frame.has_transient);
    }

    #[test]
    fn low_frequency_bass_drives_strong_low_motor_while_noise_gate_blocks_quiet_floor() {
        let cfg = AudioHapticsConfig {
            enabled: true,
            scene: SceneMode::Game,
            target: OutputTarget::Both,
            intensity_pct: 100,
            noise_gate_pct: 20,
        };
        let mut dsp = AudioHapticsDsp::new(48_000, cfg);

        // Quiet ambient floor below noise gate stays strictly silent.
        let quiet = sine_wave(70.0, 48_000, 480, 0.02);
        for _ in 0..10 {
            let f = dsp.process_mono(&quiet, 48_000);
            assert_eq!(f.device_amplitude, 0);
            assert_eq!(f.gamepad_low, 0);
        }

        // Strong 70 Hz sub-bass explosion produces substantial low-motor output > high-motor.
        let bass = sine_wave(70.0, 48_000, 480, 0.85);
        let mut last = HapticFrame::default();
        for _ in 0..12 {
            last = dsp.process_mono(&bass, 48_000);
        }
        assert!(
            last.device_amplitude > 100,
            "device_amp={}",
            last.device_amplitude
        );
        assert!(last.gamepad_low > 30_000, "low={}", last.gamepad_low);
        assert!(
            last.gamepad_low > last.gamepad_high * 2,
            "sub-bass should favor heavy motor: low={} high={}",
            last.gamepad_low,
            last.gamepad_high
        );

        // High-frequency 1200 Hz metallic clang favors high motor over low motor.
        dsp.reset();
        let clang = sine_wave(1_200.0, 48_000, 480, 0.85);
        let mut hi_last = HapticFrame::default();
        for _ in 0..12 {
            hi_last = dsp.process_mono(&clang, 48_000);
        }
        assert!(
            hi_last.gamepad_high > hi_last.gamepad_low,
            "presence band should favor fine motor: low={} high={}",
            hi_last.gamepad_low,
            hi_last.gamepad_high
        );
    }

    #[test]
    fn music_mode_suppresses_sustained_buzz_and_fires_beat_transients() {
        let mut game_dsp = AudioHapticsDsp::new(
            48_000,
            AudioHapticsConfig {
                enabled: true,
                scene: SceneMode::Game,
                intensity_pct: 100,
                noise_gate_pct: 10,
                ..AudioHapticsConfig::default()
            },
        );
        let mut music_dsp = AudioHapticsDsp::new(
            48_000,
            AudioHapticsConfig {
                enabled: true,
                scene: SceneMode::Music,
                intensity_pct: 100,
                noise_gate_pct: 10,
                ..AudioHapticsConfig::default()
            },
        );

        // Sustained 80 Hz drone: Game keeps strong continuous rumble; Music keeps bed light.
        let drone = sine_wave(80.0, 48_000, 480, 0.6);
        let mut g = HapticFrame::default();
        let mut m = HapticFrame::default();
        for _ in 0..40 {
            g = game_dsp.process_mono(&drone, 48_000);
            m = music_dsp.process_mono(&drone, 48_000);
        }
        assert!(
            g.continuous_low > m.continuous_low * 3.0,
            "Game continuous ({}) should far exceed Music continuous ({})",
            g.continuous_low,
            m.continuous_low
        );

        // Rhythmic 120 BPM (500 ms interval) 180 Hz beat pulses trigger transients in Music mode.
        music_dsp.reset();
        let silence = vec![0i16; 480]; // 10 ms
        let kick = sine_wave(180.0, 48_000, 480, 0.9);
        let mut transients = 0;
        for beat in 0..6 {
            for step in 0..50 {
                let block = if step < 3 { &kick } else { &silence };
                let f = music_dsp.process_mono(block, 48_000);
                if f.has_transient {
                    transients += 1;
                }
                let _ = beat;
            }
        }
        assert!(
            (5..=7).contains(&transients),
            "expected ~6 beat transients, got {transients}"
        );
    }

    #[test]
    fn auto_scene_adapts_toward_music_on_steady_beats_and_back_to_game_on_sustained_bass() {
        let mut dsp = AudioHapticsDsp::new(
            48_000,
            AudioHapticsConfig {
                enabled: true,
                scene: SceneMode::Auto,
                intensity_pct: 100,
                noise_gate_pct: 10,
                ..AudioHapticsConfig::default()
            },
        );
        let silence = vec![0i16; 480];
        let kick = sine_wave(180.0, 48_000, 480, 0.9);
        let mut last = HapticFrame::default();
        // 12 steady beats at 500 ms (120 BPM) -> Auto smoothly classifies as Music.
        for _ in 0..12 {
            for step in 0..50 {
                let block = if step < 3 { &kick } else { &silence };
                last = dsp.process_mono(block, 48_000);
            }
        }
        assert_eq!(
            last.detected_scene,
            SceneMode::Music,
            "blend={}",
            last.music_blend
        );
        assert!(last.music_blend >= 0.45);

        // 3 seconds of sustained rumble without beats -> Auto smoothly returns to Game.
        let drone = sine_wave(70.0, 48_000, 480, 0.7);
        for _ in 0..300 {
            last = dsp.process_mono(&drone, 48_000);
        }
        assert_eq!(
            last.detected_scene,
            SceneMode::Game,
            "blend={}",
            last.music_blend
        );
        assert!(last.music_blend < 0.45);
    }

    #[test]
    fn spsc_ring_is_wait_free_non_blocking_and_preserves_lfe_on_surround_downmix() {
        let ring = SpscPcmRing::new();
        // Push more than capacity without popping: never blocks, drops overflow cleanly.
        let big = vec![1000i16; SPSC_RING_CAPACITY * 2];
        let written = ring.try_push_interleaved(&big, 1, 48_000);
        assert_eq!(written, SPSC_RING_CAPACITY);
        assert_eq!(ring.buffered_len(), SPSC_RING_CAPACITY);
        assert_eq!(ring.dropped_frames(), SPSC_RING_CAPACITY as u64);

        // Pop all and verify FIFO order.
        let mut out = vec![0i16; 4096];
        let (n1, sr1) = ring.pop_into(&mut out);
        assert_eq!((n1, sr1), (4096, 48_000));
        assert!(out.iter().all(|&s| s == 1000));
        let (n2, _) = ring.pop_into(&mut out);
        assert_eq!(n2, 4096);
        assert_eq!(ring.buffered_len(), 0);

        // 5.1 frame with energy only on LFE (channel index 3) must survive mono downmix.
        let surround_51 = [0i16, 0, 0, 10_000, 0, 0];
        assert_eq!(ring.try_push_interleaved(&surround_51, 6, 48_000), 1);
        let mut one = [0i16; 1];
        assert_eq!(ring.pop_into(&mut one), (1, 48_000));
        assert_eq!(one[0], 15_000);
    }

    #[test]
    fn authored_rumble_and_waveform_take_priority_over_audio_haptics() {
        let mut mixer = RumblePriorityMixer::new();
        mixer.set_audio_haptics(0, 20_000, 10_000);
        // No host rumble -> audio haptics plays.
        assert_eq!(mixer.effective_motors(0, 1000), (20_000, 10_000));

        // Real game rumble arrives -> game rumble wins cleanly without fighting.
        mixer.set_host_rumble(0, 50_000, 5_000, 1010);
        assert_eq!(mixer.effective_motors(0, 1010), (50_000, 5_000));

        // Game rumble stops -> cooldown holds audio haptics quiet for 150 ms.
        mixer.set_host_rumble(0, 0, 0, 1050);
        assert_eq!(mixer.effective_motors(0, 1100), (0, 0));
        assert_eq!(mixer.effective_motors(0, 1159), (0, 0));
        // After cooldown expires, audio haptics resumes cleanly.
        assert_eq!(mixer.effective_motors(0, 1160), (20_000, 10_000));

        // Authored waveform PCM fallback wins until its 60 ms expiry + cooldown.
        mixer.set_authored_fallback(0, 32_000, 18_000, 2000);
        assert_eq!(mixer.effective_motors(0, 2040), (32_000, 18_000));
        assert_eq!(mixer.effective_motors(0, 2065), (0, 0));
        assert_eq!(mixer.effective_motors(0, 2150), (20_000, 10_000));

        // Hardware waveform sink silences ordinary motors and audio haptics.
        mixer.set_hardware_waveform_active(0, true);
        assert_eq!(mixer.effective_motors(0, 3000), (0, 0));
        mixer.set_hardware_waveform_active(0, false);
        assert_eq!(mixer.effective_motors(0, 3000), (20_000, 10_000));

        // Device vibrator priority: host rumble overrides audio haptics + cooldown.
        mixer.set_device_audio_amplitude(180);
        assert_eq!(mixer.effective_device_amplitude(4000), 180);
        mixer.set_device_host_amplitude(240, 4010);
        assert_eq!(mixer.effective_device_amplitude(4010), 240);
        mixer.set_device_host_amplitude(0, 4050);
        assert_eq!(mixer.effective_device_amplitude(4100), 0);
        assert_eq!(mixer.effective_device_amplitude(4160), 180);
    }

    #[test]
    fn scene_and_target_keys_roundtrip_with_safe_defaults() {
        for s in SceneMode::ALL {
            assert_eq!(SceneMode::from_key(Some(s.key())), s);
            assert_eq!(SceneMode::from_ordinal(s.ordinal()), s);
        }
        assert_eq!(SceneMode::from_key(None), SceneMode::Auto);
        assert_eq!(SceneMode::from_key(Some("unknown")), SceneMode::Auto);

        for t in OutputTarget::ALL {
            assert_eq!(OutputTarget::from_key(Some(t.key())), t);
            assert_eq!(OutputTarget::from_ordinal(t.ordinal()), t);
        }
        assert_eq!(OutputTarget::from_key(None), OutputTarget::Device);
        assert!(OutputTarget::Device.routes_to_device());
        assert!(!OutputTarget::Device.routes_to_controller());
        assert!(!OutputTarget::Controller.routes_to_device());
        assert!(OutputTarget::Controller.routes_to_controller());
        assert!(OutputTarget::Both.routes_to_device());
        assert!(OutputTarget::Both.routes_to_controller());
    }

    #[test]
    fn request_clear_discards_old_samples_while_preserving_subsequent_writes() {
        let ring = SpscPcmRing::new();
        assert_eq!(
            ring.try_push_interleaved(&[1000, 1000, 2000, 2000], 2, 48_000),
            2
        );
        ring.request_clear();
        assert_eq!(ring.try_push_interleaved(&[5000, 5000], 2, 48_000), 1);
        let mut out = [0i16; 8];
        let (n, rate) = ring.pop_into(&mut out);
        assert_eq!(rate, 48_000);
        assert_eq!(n, 1);
        assert_eq!(out[0], 5000);
    }

    #[test]
    fn downmix_handles_all_channel_counts_including_3ch_without_panic() {
        let ring = SpscPcmRing::new();
        let mut out = [0i16; 1];

        // 0 channels / empty slice
        assert_eq!(downmix_frame_mono(&[]), 0);

        // 1 channel (mono)
        assert_eq!(ring.try_push_interleaved(&[6000], 1, 48_000), 1);
        assert_eq!(ring.pop_into(&mut out), (1, 48_000));
        assert_eq!(out[0], 6000);

        // 2 channels (stereo)
        assert_eq!(ring.try_push_interleaved(&[4000, 8000], 2, 48_000), 1);
        assert_eq!(ring.pop_into(&mut out), (1, 48_000));
        assert_eq!(out[0], 6000);

        // 3 channels (3.0 / 2.1): must NOT panic indexing frame[3]
        assert_eq!(ring.try_push_interleaved(&[3000, 6000, 9000], 3, 48_000), 1);
        assert_eq!(ring.pop_into(&mut out), (1, 48_000));
        assert_eq!(out[0], 6000);

        // 4 channels (quad)
        assert_eq!(
            ring.try_push_interleaved(&[2000, 4000, 6000, 8000], 4, 48_000),
            1
        );
        assert_eq!(ring.pop_into(&mut out), (1, 48_000));
        assert_eq!(out[0], 5000);

        // 6 channels (5.1) and 8 channels (7.1)
        assert_eq!(
            ring.try_push_interleaved(&[2000, 2000, 3000, 4000, 0, 0], 6, 48_000),
            1
        );
        assert_eq!(ring.pop_into(&mut out), (1, 48_000));
        assert_eq!(out[0], 2000 + 1000 + 6000);

        assert_eq!(
            ring.try_push_interleaved(&[2000, 2000, 3000, 4000, 0, 0, 0, 0], 8, 48_000),
            1
        );
        assert_eq!(ring.pop_into(&mut out), (1, 48_000));
        assert_eq!(out[0], 9000);
    }

    #[test]
    fn concurrent_request_clear_never_leaks_cleared_samples() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

        let ring = Arc::new(SpscPcmRing::new());
        let done = Arc::new(AtomicBool::new(false));
        let producer_ring = Arc::clone(&ring);
        let producer_done = Arc::clone(&done);

        // Producer repeatedly pushes a negative sentinel batch, requests clear, and pushes a
        // positive post-clear sample. Because pop_into reloads write_pos after claiming
        // clear_pending, any clear watermark must advance read_pos at least to the cleared
        // sentinel batch rather than clamping to a stale write_pos.
        let producer = std::thread::spawn(move || {
            for _ in 0..500 {
                producer_ring.try_push_interleaved(&[-1000, -1000, -1000, -1000], 2, 48_000);
                producer_ring.request_clear();
                producer_ring.try_push_interleaved(&[2000, 2000], 2, 48_000);
                std::thread::yield_now();
            }
            producer_done.store(true, AtomicOrdering::Release);
        });

        let mut buf = [0i16; 32];
        while !done.load(AtomicOrdering::Acquire) {
            let _ = ring.pop_into(&mut buf);
        }
        producer.join().unwrap();

        // After producer completes, one more request_clear + pop must drain completely.
        ring.request_clear();
        assert_eq!(ring.pop_into(&mut buf).0, 0);
        assert_eq!(ring.buffered_len(), 0);
    }
}
