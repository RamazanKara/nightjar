//! Stream audio decoding and SDL/WASAPI playback output, with packet-loss concealment
//! driven from the audio device callback.

use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use super::super::playout::{Fed, Playout};
use super::super::sound_memory::SoundMemory;
use super::{Notice, Shared, lock};
use crate::config::SoundPeriod;
use crate::media;
use nightjar_core::session::{self, AudioRenderer, AudioSetup, now_us};
use sdl3_sys::everything::*;

/// Said when the stream's sound has no output here.
pub(crate) const NO_OUTPUT: &str = crate::strings::en(
    "No audio output device: this stream plays without sound. Connect an output device or choose one in Settings › Audio.",
);

/// How long "Mute in background" keeps the sound output open: a look at another window must not
/// make a headset start anew.
const LET_GO_US: u64 = 2_000_000;
/// Back from the background, the output is tried this often until one opens: a headset connected
/// to two devices can take a while to come back.
const COME_BACK_US: u64 = 500_000;
/// So long only the output that fits the stream best is tried, and nothing is said.
const PATIENT_US: u64 = 2_000_000;

/// Opening SDL's output can itself be told as a changed device. CoreAudio, which has to close it
/// first, is not tried again for that.
#[cfg(target_vendor = "apple")]
const SDL_SETTLES_US: u64 = 5_000_000;

/// The window is back from the background and no output is open yet.
#[derive(Clone, Copy)]
struct Back {
    since_us: u64,
    next_us: u64,
    tries: u32,
}

/// Computes the effective linear playback gain in `0.0..=1.0` from atomic `f32` bits and mute flag.
/// Non-finite values fall back to unity (`1.0`).
pub(crate) fn effective_stream_gain(gain_bits: u32, muted: bool) -> f32 {
    if muted {
        return 0.0;
    }
    let gain = f32::from_bits(gain_bits);
    if gain.is_finite() {
        gain.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Copies and scales `src` by `gain` into `dst` (reusing `dst`'s pre-reserved capacity).
fn scale_pcm_into(src: &[f32], gain: f32, dst: &mut Vec<f32>) {
    dst.clear();
    dst.reserve(src.len());
    if gain <= 0.0 {
        dst.resize(src.len(), 0.0);
    } else if (gain - 1.0).abs() <= f32::EPSILON {
        dst.extend_from_slice(src);
    } else {
        dst.extend(src.iter().map(|&s| s * gain));
    }
}

/// Downmixes interleaved float PCM frames into mono `i16` samples for DualSense Audio-to-Haptics,
/// respecting local stream gain/mute so muting stream audio silences Audio-to-Haptics (`0` frames).
fn downmix_haptics_mono(
    active: &[f32],
    channels: usize,
    local_gain: f32,
    out: &mut [i16],
) -> usize {
    if local_gain <= 0.0 || channels == 0 || out.is_empty() {
        return 0;
    }
    let frames = active.len() / channels;
    let max_frames = out.len().min(frames);
    let dst = &mut out[..max_frames];
    #[inline(always)]
    fn quantize(mix: f32, gain: f32) -> i16 {
        let s = mix * gain;
        let clamped = if s >= -1.0 {
            if s <= 1.0 { s } else { 1.0 }
        } else if s < -1.0 {
            -1.0
        } else {
            0.0
        };
        // SAFETY: `clamped` is finite and in `-1.0..=1.0`, so `clamped * 32767.0` fits in `i32`/`i16`.
        (unsafe { (clamped * 32767.0).to_int_unchecked::<i32>() }) as i16
    }
    match channels {
        1 => {
            for (slot, &s) in dst.iter_mut().zip(active) {
                *slot = quantize(s, local_gain);
            }
        }
        2 => {
            for (slot, &[l, r]) in dst.iter_mut().zip(active.as_chunks::<2>().0) {
                *slot = quantize((l + r) * 0.5, local_gain);
            }
        }
        3 => {
            for (slot, &[c0, c1, c2]) in dst.iter_mut().zip(active.as_chunks::<3>().0) {
                *slot = quantize((c0 + c1 + c2) / 3.0, local_gain);
            }
        }
        4 => {
            for (slot, &[c0, c1, c2, c3]) in dst.iter_mut().zip(active.as_chunks::<4>().0) {
                *slot = quantize((c0 + c1 + c2 + c3) * 0.25, local_gain);
            }
        }
        6 => {
            for (slot, &f) in dst.iter_mut().zip(active.as_chunks::<6>().0) {
                *slot = quantize((f[0] + f[1]) * 0.5 + f[2] / 3.0 + f[3] * 1.5, local_gain);
            }
        }
        8 => {
            for (slot, &f) in dst.iter_mut().zip(active.as_chunks::<8>().0) {
                *slot = quantize((f[0] + f[1]) * 0.5 + f[2] / 3.0 + f[3] * 1.5, local_gain);
            }
        }
        _ => {
            for (slot, frame) in dst.iter_mut().zip(active.chunks_exact(channels)) {
                // Standard Moonlight surround order (5.1/7.1/7.1.4): FL(0), FR(1), C(2), LFE(3)...
                *slot = quantize(
                    (frame[0] + frame[1]) * 0.5 + frame[2] / 3.0 + frame[3] * 1.5,
                    local_gain,
                );
            }
        }
    }
    max_frames
}

/// Minimum reusable PCM scratch capacity (samples) reserved outside locks for non-unity
/// 48 kHz controller headphone scaling (60 ms max Opus/PCM frame * channel count).
const HEADPHONE_SCRATCH_MIN_FRAMES: usize = 2880;

/// Windows 7.1.4 WASAPI exclusive/shared mixer runs at 48 kHz.
#[cfg(any(windows, test))]
const WASAPI_RATE: u32 = 48_000;

/// DualSense USB headphone audio opens at a fixed 48 kHz; bypass Hi-Res PCM rates to the main
/// sink so audio never plays pitch-shifted or overflows the controller queue (matching Android).
const CONTROLLER_HEADPHONE_RATE: u32 = 48_000;

fn supports_controller_headphones(sample_rate: u32) -> bool {
    sample_rate == CONTROLLER_HEADPHONE_RATE
}

/// Change route before decoding: on unplug the first speaker packet needs
/// its silence lead. Steady headphone playback keeps the decoder's fade state.
fn apply_external_route_transition(playout: &mut Playout, routed: bool, clear_sink: impl FnOnce()) {
    if routed == playout.is_external_routed() {
        return;
    }
    if routed {
        playout.set_external_routed(true);
        clear_sink();
    } else {
        playout.stop();
    }
}

/// Unpack signed little-endian 24-bit samples using the shared wire decoder.
fn unpack_pcm24(bytes: &[u8], pcm: &mut [f32]) {
    rubylight_protocol::audio_ext::unpack_pcm24(bytes, pcm);
}

#[cfg(any(windows, test))]
fn interpolate_pcm(out: &mut [f32], a: &[f32], b: &[f32], frac: f32) {
    // The Windows 7.1.4 sink uses twelve channels. A fixed-size frame lets
    // LLVM vectorize the mix without changing the order of its arithmetic.
    const N: usize = rubylight_protocol::audio_ext::CHANNELS_714 as usize;
    if let Ok(frame) = <&mut [f32; N]>::try_from(&mut *out) {
        let a = &a[..N];
        let b = &b[..N];
        *frame = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * frac);
    } else {
        for c in 0..out.len() {
            out[c] = a[c] + (b[c] - a[c]) * frac;
        }
    }
}

/// What decodes each packet into interleaved `f32` frames at the sink sample rate.
pub(in crate::stream) enum AudioDecoder {
    Opus(media::OpusDecoder),
    /// s16le samples, `channels` interleaved.
    Pcm {
        channels: usize,
    },
    /// s24le samples (packed 3 bytes/sample), `channels` interleaved.
    Pcm24 {
        channels: usize,
        last_frame: Vec<f32>,
    },
    /// Decoded PCM linearly resampled to `dst_rate` for fixed-rate sinks such as Windows 7.1.4 WASAPI.
    #[cfg(any(windows, test))]
    Resample {
        inner: Box<AudioDecoder>,
        src_rate: u32,
        dst_rate: u32,
        phase: f64,
        prev_frame: Vec<f32>,
        has_prev: bool,
        scratch: Vec<f32>,
    },
}

impl AudioDecoder {
    pub(in crate::stream) fn pcm24(channels: usize) -> Self {
        Self::Pcm24 {
            channels,
            last_frame: vec![0.0; channels.max(1)],
        }
    }

    pub(in crate::stream) fn channels(&self) -> usize {
        match self {
            Self::Opus(decoder) => decoder.channels,
            Self::Pcm { channels } | Self::Pcm24 { channels, .. } => *channels,
            #[cfg(any(windows, test))]
            Self::Resample { inner, .. } => inner.channels(),
        }
    }

    #[cfg(any(windows, test))]
    fn with_target_rate(self, src_rate: u32, dst_rate: u32) -> Self {
        if src_rate == dst_rate || src_rate == 0 || dst_rate == 0 {
            return self;
        }
        let channels = self.channels().max(1);
        Self::Resample {
            inner: Box::new(self),
            src_rate,
            dst_rate,
            phase: 0.0,
            prev_frame: vec![0.0; channels],
            has_prev: false,
            scratch: Vec::new(),
        }
    }

    /// Decodes `packet` into `pcm`, or conceals a lost one for all of `pcm`: Opus with its
    /// concealment, PCM with silence. Returns the samples per channel written.
    pub(in crate::stream) fn decode(&mut self, packet: Option<&[u8]>, pcm: &mut [f32]) -> i32 {
        match self {
            Self::Opus(decoder) => decoder.decode(packet, pcm),
            Self::Pcm24 {
                channels,
                last_frame,
            } => {
                let ch = (*channels).max(1);
                let max_frames = pcm.len() / ch;
                let Some(bytes) = packet else {
                    // Micro-fade from the last decoded sample over up to 16 frames to avoid a
                    // sharp click on unrecovered burst loss without allocating.
                    let fade_frames = max_frames.min(16);
                    for i in 0..fade_frames {
                        let gain = (fade_frames - i) as f32 / (fade_frames + 1) as f32;
                        for c in 0..ch {
                            pcm[i * ch + c] = last_frame[c] * gain;
                        }
                    }
                    pcm[fade_frames * ch..max_frames * ch].fill(0.0);
                    last_frame.fill(0.0);
                    return max_frames as i32;
                };
                let frame_bytes = ch * 3;
                let frames = (bytes.len() / frame_bytes).min(max_frames);
                unpack_pcm24(&bytes[..frames * frame_bytes], &mut pcm[..frames * ch]);
                if frames > 0 {
                    last_frame[..ch].copy_from_slice(&pcm[(frames - 1) * ch..frames * ch]);
                }
                frames as i32
            }
            Self::Pcm { channels } => {
                media::pcm_s16le(packet, *channels, pcm.len() / (*channels).max(1), pcm) as i32
            }
            #[cfg(any(windows, test))]
            Self::Resample {
                inner,
                src_rate,
                dst_rate,
                phase,
                prev_frame,
                has_prev,
                scratch,
            } => {
                let ch = inner.channels().max(1);
                let max_out_frames = pcm.len() / ch;
                let Some(bytes) = packet else {
                    pcm[..max_out_frames * ch].fill(0.0);
                    *has_prev = false;
                    *phase = 0.0;
                    return max_out_frames as i32;
                };
                let min_pcm_frames = bytes.len() / (ch * 2).max(1) + 1;
                let needed_in = ((max_out_frames as u64 * u64::from(*src_rate))
                    .div_ceil(u64::from(*dst_rate)) as usize
                    + 8)
                .max(min_pcm_frames)
                .max(5760);
                scratch.resize(needed_in * ch, 0.0);
                let in_frames = inner.decode(Some(bytes), scratch);
                if in_frames <= 0 {
                    return in_frames;
                }
                let in_frames = in_frames as usize;
                let step = f64::from(*src_rate) / f64::from(*dst_rate);
                let limit = (in_frames - 1) as f64;
                let mut out_frame = 0usize;
                while *phase < limit && out_frame < max_out_frames {
                    let dst = &mut pcm[out_frame * ch..(out_frame + 1) * ch];
                    if *phase < 0.0 {
                        let frac = (*phase + 1.0) as f32;
                        let first = &scratch[..ch];
                        if *has_prev {
                            interpolate_pcm(dst, prev_frame, first, frac);
                        } else {
                            dst.copy_from_slice(first);
                        }
                    } else {
                        let i0 = *phase as usize;
                        let frac = (*phase - i0 as f64) as f32;
                        let a = &scratch[i0 * ch..(i0 + 1) * ch];
                        let b = &scratch[(i0 + 1) * ch..(i0 + 2) * ch];
                        interpolate_pcm(dst, a, b, frac);
                    }
                    out_frame += 1;
                    *phase += step;
                }
                prev_frame.copy_from_slice(&scratch[(in_frames - 1) * ch..in_frames * ch]);
                *has_prev = true;
                // Clamp on early output truncation so the next packet never extrapolates with frac < 0.
                *phase = (*phase - in_frames as f64).max(-1.0);
                if out_frame == 0 && max_out_frames > 0 {
                    pcm[..ch].copy_from_slice(&prev_frame[..ch]);
                    out_frame = 1;
                }
                out_frame as i32
            }
        }
    }
}

#[cfg(any(windows, test))]
fn scaled_frame_samples(src_rate: u32, dst_rate: u32, frame_samples: usize) -> usize {
    if src_rate == dst_rate || src_rate == 0 || dst_rate == 0 {
        frame_samples
    } else {
        ((frame_samples as u64 * u64::from(dst_rate)).div_ceil(u64::from(src_rate)) as usize).max(1)
    }
}

/// The passthrough codecs SDL plays here: PCM, which it mixes like decoded Opus to any output.
/// AC3 and E-AC3 need a bitstream output, which SDL has not, so they are never asked for.
/// Mute audio asks for none: Opus is the least to receive for sound nobody hears.
pub fn passthrough_codecs(enabled: bool, mute: bool) -> u8 {
    if enabled && !mute {
        rubylight_protocol::audio_ext::CODEC_PCM
    } else {
        0
    }
}

/// SDL's playback devices and their names.
pub fn playback_devices() -> Vec<(SDL_AudioDeviceID, String)> {
    let mut count = 0;
    // SAFETY: SDL returns an array of `count` ids or null; it is freed below.
    unsafe {
        let ids = SDL_GetAudioPlaybackDevices(&mut count);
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

/// Unique non-empty playback device names in SDL's order for the settings picker.
pub fn playback_device_names() -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    playback_devices()
        .into_iter()
        .map(|(_, name)| name)
        .filter(|name| !name.is_empty() && seen.insert(name.clone()))
        .collect()
}

/// Matches a saved playback device name against `devices`, falling back to the OS default.
pub fn resolve_playback_device(
    wanted: &str,
    devices: &[(SDL_AudioDeviceID, String)],
) -> SDL_AudioDeviceID {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK;
    }
    if let Some((id, _)) = devices.iter().find(|(_, name)| name == wanted) {
        return *id;
    }
    eprintln!("nightjar: audio output {wanted:?} not found; falling back to system default");
    SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK
}

/// The stream's audio renderer: [`Audio`] on this device's output, or with Mute audio one that
/// opens none and plays nothing (`session::SilentAudio`). The audio is received either way.
/// `place`: this device places the surround around the player (`spatial_sound`).
pub fn audio_renderer(
    shared: Arc<Shared>,
    passthrough: u8,
    settings: &crate::config::Settings,
    place: bool,
    known: SoundMemory,
) -> Box<dyn AudioRenderer> {
    audio_renderer_with_hires(shared, passthrough, settings, place, known, 0)
}

/// Like [`audio_renderer`], also recording any explicitly requested Hi-Res PCM rate (> 48 kHz)
/// so `Audio::init` emits a visible `Notice::HiResFallback` if negotiation fell back.
pub fn audio_renderer_with_hires(
    shared: Arc<Shared>,
    passthrough: u8,
    settings: &crate::config::Settings,
    place: bool,
    known: SoundMemory,
    requested_hires_rate: u32,
) -> Box<dyn AudioRenderer> {
    if settings.mute_audio {
        Box::new(session::SilentAudio)
    } else {
        Box::new(
            Audio::new(shared, passthrough, settings.audio_output_device.clone())
                .placing(place)
                .sound_buffer(settings.sound_buffer.floor_us(), known)
                .sound_period(settings.sound_period)
                .with_requested_hires_rate(requested_hires_rate),
        )
    }
}

/// The period the stream's own output asks for at 48 kHz, 5 ms, where the system's default costs
/// more: WASAPI takes its 10 ms period up to twice, and SDL queues 30 ms of 480-frame buffers
/// ahead of CoreAudio, 25 of these. A driver with a longer shortest period keeps that one.
const SHORT_PERIOD: &std::ffi::CStr = c"240";

/// Wins over "Sound output delay" on Linux: `0` keeps 10 ms, `1` asks for 5 ms.
#[cfg(target_os = "linux")]
const LOW_PERIOD_ENV: &str = "NIGHTJAR_AUDIO_LOW_PERIOD";

/// Whether SDL's Linux audio `driver` gets the short period: PipeWire only, which mixes on a
/// real-time thread and asks Nightjar in time. On ALSA Nightjar's own thread refills the card, and
/// for PulseAudio SDL makes the period the whole buffer, 5 ms with nothing behind it. So neither
/// the setting nor the environment gets it there.
#[cfg(any(target_os = "linux", test))]
fn server_takes_short_period(driver: &str, set: Option<&str>, setting: SoundPeriod) -> bool {
    driver == "pipewire" && setting.is_short(set, true)
}

/// Whether "Sound output delay" can do anything here, so the settings offer it.
pub fn sound_period_offered() -> bool {
    cfg!(windows) || cfg!(target_os = "linux") && sdl_audio_driver() == "pipewire"
}

/// Some WASAPI drivers accept a 5 ms period but crackle during playback (#475).
/// Keep the SDL default unless requested. The native spatial path opens separately.
#[cfg(any(windows, test))]
fn windows_sdl_short_period(value: Option<&str>, setting: SoundPeriod) -> bool {
    setting.is_short(value, false)
}

/// [`SHORT_PERIOD`] for a stream at `rate` where enabled. Hi-Res rates do
/// without: 480 frames are 5 ms or less there.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(unused_variables))]
fn short_period(rate: u32, setting: SoundPeriod) -> Option<&'static std::ffi::CStr> {
    #[cfg(windows)]
    let allowed = windows_sdl_short_period(
        std::env::var(super::super::wasapi::LOW_PERIOD_ENV)
            .ok()
            .as_deref(),
        setting,
    );
    #[cfg(target_os = "linux")]
    let allowed = server_takes_short_period(
        &sdl_audio_driver(),
        std::env::var(LOW_PERIOD_ENV).ok().as_deref(),
        setting,
    );
    #[cfg(not(any(windows, target_os = "linux")))]
    let allowed = true;
    (allowed && rate <= 48_000).then_some(SHORT_PERIOD)
}

/// Said when a surround stream plays on an output with two channels.
const STEREO_OUTPUT: &str = crate::strings::en(
    "This output plays stereo only, so surround sound is mixed down to two channels.",
);

/// Whether `stream` channels end on two or fewer: `own` is what the output has itself, `opened` what
/// SDL opened it with, 0 when SDL can't say. PipeWire, PulseAudio and macOS open surround on a stereo
/// output and mix it down themselves, so there only `own` tells. For an output that names no channel
/// count SDL itself says two, so such a one counts as stereo.
fn mixed_to_stereo(driver: &str, stream: usize, own: i32, opened: i32) -> bool {
    let output = match driver {
        "pipewire" | "pulseaudio" => own,
        "coreaudio" if cfg!(target_os = "macos") => own,
        "coreaudio" => 0,
        _ => opened,
    };
    stream > 2 && (1..=2).contains(&output)
}

/// The channels SDL has for `device`: before it is open the output's own, afterwards the opened ones.
fn sdl_device_channels(device: SDL_AudioDeviceID) -> i32 {
    let mut spec = SDL_AudioSpec::default();
    // SAFETY: `spec` outlives the call; SDL refuses an unknown device.
    let known = unsafe { SDL_GetAudioDeviceFormat(device, &mut spec, std::ptr::null_mut()) };
    if known { spec.channels } else { 0 }
}

/// The name SDL has for the system's sound it plays through.
fn sdl_audio_driver() -> String {
    // SAFETY: SDL's string is static, null without an audio driver.
    let driver = unsafe { SDL_GetCurrentAudioDriver() };
    if driver.is_null() {
        return "unknown".into();
    }
    // SAFETY: checked above.
    unsafe { std::ffi::CStr::from_ptr(driver) }
        .to_string_lossy()
        .into_owned()
}

/// Opens the stream's playback on `device`, at [`SHORT_PERIOD`] where there is one. SDL reads the
/// period from a hint; the microphone and controllers open with [`crate::sdl::AUDIO_FRAMES`]. SDL
/// cannot initialise a WASAPI client again after it refused a period, so a failed open is tried
/// again with that too. Null when no output opens.
///
/// # Safety
/// SDL's audio subsystem is active.
unsafe fn open_output(
    device: SDL_AudioDeviceID,
    spec: &SDL_AudioSpec,
    period: SoundPeriod,
) -> *mut SDL_AudioStream {
    crate::sdl::with_default_audio_category(|| {
        // SAFETY: the caller's; `spec` outlives the calls.
        let open =
            || unsafe { SDL_OpenAudioDeviceStream(device, spec, None, std::ptr::null_mut()) };
        if let Some(period) = short_period(spec.freq.max(0) as u32, period) {
            crate::sdl::set_hint(SDL_HINT_AUDIO_DEVICE_SAMPLE_FRAMES, period);
            let stream = open();
            crate::sdl::set_hint(
                SDL_HINT_AUDIO_DEVICE_SAMPLE_FRAMES,
                crate::sdl::AUDIO_FRAMES,
            );
            if !stream.is_null() {
                return stream;
            }
            eprintln!(
                "nightjar: audio: no output with a 5 ms period ({}); trying 10 ms",
                crate::sdl::error()
            );
        }
        open()
    })
}

/// The name of the device SDL has the stream on.
///
/// # Safety
/// `stream` must be a live, non-null `SDL_AudioStream`.
unsafe fn sdl_device_name(stream: *mut SDL_AudioStream) -> String {
    // SAFETY: caller guarantees `stream` is live; SDL's string is copied at once.
    unsafe {
        let name = SDL_GetAudioDeviceName(SDL_GetAudioStreamDevice(stream));
        if name.is_null() {
            return String::new();
        }
        std::ffi::CStr::from_ptr(name)
            .to_string_lossy()
            .into_owned()
    }
}

/// A direct output that has not asked for sound for this long will not. A Bluetooth output can
/// take over a second to start.
#[cfg(any(target_vendor = "apple", test))]
const DIRECT_STALLED_US: u64 = 3_000_000;

/// After changing an iOS microphone, give RemoteIO 50 normal 5 ms
/// callbacks to resume. Bluetooth still gets the full startup allowance.
#[cfg(any(target_vendor = "apple", test))]
const MIC_STALLED_US: u64 = 250_000;

#[cfg(any(target_vendor = "apple", test))]
#[derive(Clone, Copy, Default)]
struct MicrophoneCheck {
    changed_us: u64,
    route: i32,
    retried: bool,
}

#[cfg(any(target_vendor = "apple", test))]
impl MicrophoneCheck {
    fn changing(self) -> bool {
        self.changed_us == u64::MAX
    }

    fn checking(self, last_pull: u64) -> bool {
        // A dead output must not outlive the quick check just because the
        // next packet arrived late. End it after two seconds of healthy pulls.
        self.changed_us != 0 && last_pull.saturating_sub(self.changed_us) < 2_000_000
    }

    #[cfg(target_os = "ios")]
    fn update(&mut self, changed_us: u64) {
        if self.changed_us != changed_us {
            self.changed_us = changed_us;
            self.retried = false;
            if !self.changing() {
                self.route = crate::ios_bridge::audio_route();
            }
        }
    }
}

/// What the direct CoreAudio output is judged by.
#[cfg(any(target_vendor = "apple", test))]
#[derive(Clone, Copy)]
struct DirectOutput {
    /// iOS and tvOS, where the audio session owns the route.
    mobile: bool,
    /// The spatial mixer renders for the kind of output it was opened on.
    placed: bool,
    /// The app is in the background, or a call or Siri has the sound.
    held: bool,
    /// The system told of another route or device.
    news: bool,
    /// Placed surround was made for another kind of output than the one in use.
    outdated: bool,
    microphone: MicrophoneCheck,
    /// Last callback or the last time the device was excused, whichever is later.
    last_pull: u64,
    now: u64,
}

#[cfg(any(target_vendor = "apple", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direct {
    Keep,
    Reopen,
    /// SDL plays the rest of the stream.
    GiveUp,
}

/// Whether the direct output goes on playing. While the app is held nothing is judged: opening an
/// output then would take the sound back from a call or another app. SDL leaves the stream's
/// audio session to the app (`ios-audio-session-close.patch`), so a healthy output can keep playing.
/// On iOS and tvOS a new route, the end of a call and the way back
/// from the background need a new output; macOS moves it to a new default output itself, but
/// placed surround is made for headphones or for speakers, so it opens again there too, once: SDL
/// and the output watch both tell of the same headphones.
#[cfg(any(target_vendor = "apple", test))]
fn direct_output(output: DirectOutput) -> Direct {
    let mic = output.microphone;
    if output.held || mic.changing() {
        return Direct::Keep;
    }
    if output.news && (output.mobile || output.placed && output.outdated) {
        return Direct::Reopen;
    }
    let checking = output.mobile && mic.checking(output.last_pull);
    // Only wired headphones and the built-in output are known to start
    // quickly. A switch can bring back AirPlay, HDMI or a car's receiver.
    let timeout = if checking && matches!(mic.route, 1 | 2) {
        MIC_STALLED_US
    } else {
        DIRECT_STALLED_US
    };
    if output
        .now
        .saturating_sub(output.last_pull.max(mic.changed_us))
        < timeout
    {
        Direct::Keep
    } else if checking && !mic.retried {
        Direct::Reopen
    } else {
        Direct::GiveUp
    }
}

/// How many stream-rate frames the SDL stream's bound output device pulls at once (0 when unknown).
///
/// Never call it holding the stream's lock (`StreamLock`): `SDL_GetAudioDeviceFormat` takes the
/// device's lock, and SDL takes the device's lock before the stream's when it moves a stream to a
/// new default output (`SDL_DefaultAudioDeviceChanged`, on the OS's audio notification thread,
/// CoreAudio's on macOS). Holding both once deadlocked the two on an output change mid-stream, and
/// every later SDL audio call with them: the sound stopped, and leaving the stream froze the
/// launcher on its first UI sound.
///
/// # Safety
/// `stream` must be a live, non-null `SDL_AudioStream`.
unsafe fn sdl_device_frames(stream: *mut SDL_AudioStream, sample_rate: u32) -> usize {
    // SAFETY: caller guarantees `stream` is live; `device` and `device_frames` are valid out-pointers.
    unsafe {
        let mut device = std::mem::zeroed::<SDL_AudioSpec>();
        let mut device_frames = 0;
        if !SDL_GetAudioDeviceFormat(
            SDL_GetAudioStreamDevice(stream),
            &mut device,
            &mut device_frames,
        ) {
            return 0;
        }
        device_frames.max(0) as usize * (sample_rate as usize).max(1) / device.freq.max(1) as usize
    }
}

/// Formats the SDL audio driver, negotiated stream layout, opened OS device layout, and optional
/// SDL channel map for stream-open diagnostics (used to troubleshoot surround downmixing or
/// channel remapping such as #299).
fn describe_sdl_audio_device(
    driver: &str,
    stream_channels: usize,
    stream_rate: u32,
    device_channels: i32,
    device_rate: i32,
    device_frames: i32,
    channel_map: Option<&[i32]>,
) -> String {
    let map = match channel_map {
        Some(map) => format!("{map:?}"),
        None => "default".to_owned(),
    };
    let downmix = if stream_channels > 2
        && device_channels > 0
        && (device_channels as usize) < stream_channels
    {
        " (OS output has fewer channels than stream; SDL/OS is downmixing)"
    } else {
        ""
    };
    format!(
        "nightjar: audio: SDL {driver}, stream {stream_channels} ch {stream_rate} Hz -> \
         device {device_channels} ch {device_rate} Hz, {device_frames} frames, channel map {map}{downmix}"
    )
}

/// Logs the opened SDL playback device's driver, format, and channel map once on stream open.
/// Must be called without holding `StreamLock` (same lock-ordering rule as [`sdl_device_frames`]).
///
/// # Safety
/// `stream` must be a live, non-null `SDL_AudioStream`.
unsafe fn log_sdl_audio_device(
    stream: *mut SDL_AudioStream,
    stream_channels: usize,
    stream_rate: u32,
) {
    // SAFETY: caller guarantees `stream` is live; pointers returned by SDL are checked for null
    // and freed with `SDL_free` when owned.
    unsafe {
        let devid = SDL_GetAudioStreamDevice(stream);
        let mut device = std::mem::zeroed::<SDL_AudioSpec>();
        let mut device_frames = 0;
        if !SDL_GetAudioDeviceFormat(devid, &mut device, &mut device_frames) {
            return;
        }
        let mut count = 0;
        let map_ptr = SDL_GetAudioDeviceChannelMap(devid, &mut count);
        let channel_map = if !map_ptr.is_null() && count > 0 {
            let slice = std::slice::from_raw_parts(map_ptr, count as usize).to_vec();
            SDL_free(map_ptr.cast());
            Some(slice)
        } else {
            if !map_ptr.is_null() {
                SDL_free(map_ptr.cast());
            }
            None
        };
        eprintln!(
            "{}",
            describe_sdl_audio_device(
                &sdl_audio_driver(),
                stream_channels,
                stream_rate,
                device.channels,
                device.freq,
                device_frames,
                channel_map.as_deref(),
            )
        );
    }
}

/// Opus or PCM to an SDL audio stream, with the queue kept short. What runs dry between packets
/// is concealed from SDL's request callback (see [`Playout`]).
pub struct Audio {
    pub shared: Arc<Shared>,
    playout: Option<Arc<Mutex<Playout>>>,
    /// The passthrough codecs the stream asked for (`passthrough_codecs`).
    passthrough: u8,
    /// Preferred SDL playback device name; empty opens the OS default.
    output_device: String,
    stream: *mut SDL_AudioStream,
    /// SDL device ID that `stream` was opened against (default or explicit device ID).
    opened_device_id: SDL_AudioDeviceID,
    /// The name of the device SDL opened for it.
    opened_device_name: String,
    /// Stream channel count once initialized, for reopening SDL output on hotplug.
    channels: usize,
    /// Stream sample rate in Hz once initialized, for reopening SDL output on hotplug.
    sample_rate: u32,
    /// Hi-Res PCM rate (> 48 kHz) explicitly requested by the player, or `0` when none.
    requested_hires_rate: u32,
    /// Last observed `shared.audio_devices_changed` generation.
    last_device_gen: u64,
    /// The system places the channels around the player, where it can.
    #[cfg_attr(not(any(windows, target_vendor = "apple")), allow(dead_code))]
    place: bool,
    /// "Sound buffer": the least sound waits before the network asks for more.
    floor_us: u32,
    /// "Sound output delay" in the settings.
    period: SoundPeriod,
    /// Where the network settled in this PC's earlier streams, per output.
    known: SoundMemory,
    /// 7.1.4's output, and that of placed surround, instead of `stream`: SDL opens at most 8
    /// channels and places none.
    #[cfg(windows)]
    wasapi: Option<super::super::wasapi::Output>,
    /// Stereo and placed 7.1 on Apple devices, instead of `stream`: SDL queues 25 ms ahead of the device.
    #[cfg(target_vendor = "apple")]
    core_audio: Option<super::super::coreaudio::Output>,
    /// Until when `core_audio` had a reason not to ask for sound.
    #[cfg(target_vendor = "apple")]
    core_audio_excused_us: u64,
    /// When SDL's output last opened.
    #[cfg(target_vendor = "apple")]
    sdl_opened_us: Option<u64>,
    #[cfg(target_vendor = "apple")]
    microphone_check: MicrophoneCheck,
    /// The callback's reference to `playout`, released after the stream is destroyed.
    callback: *const Mutex<Playout>,
    /// "Mute in background" closed the output (`follow_background`).
    let_go: bool,
    /// Set while the output is to open again after that (`come_back`).
    back: Option<Back>,
    /// The no-output-device toast was shown: once per stream, not per reopen attempt.
    no_output_noted: bool,
    /// The same for the toast about an output with two channels.
    stereo_noted: bool,
    /// Scratch list of upgraded controller headphone sinks, reused across `play` calls so we
    /// snapshot `shared.controller_audio` before taking the `sink` or `playout` locks.
    controller_sinks: Vec<Arc<Mutex<crate::controller_audio::Playback>>>,
    /// Reusable PCM buffer for controller-headphone capture/gain scaling, pre-reserved outside
    /// both SDL output and playout locks to avoid per-packet allocations under real-time locks.
    headphone_pcm_scratch: Vec<f32>,
    /// Reusable packed stereo `s16le` downmix buffer fed to controller headphone sinks outside
    /// both SDL output and playout locks.
    headphone_s16le_scratch: Vec<u8>,
    /// Reusable mono `i16` scratch buffer for Audio-to-Haptics (lazily sized outside locks only
    /// when Audio-to-Haptics is enabled, avoiding a 3840-byte stack zero-init per 5 ms packet).
    haptics_mono_scratch: Vec<i16>,
    /// Last effective linear gain (`f32::to_bits()`) applied to `self.stream` via
    /// `SDL_SetAudioStreamGain`, avoiding any FFI call when unmuted at unity (`1.0`).
    last_sdl_gain_bits: u32,
}

// SAFETY: SDL audio streams are thread-safe; the pointers are used by the audio thread and
// SDL's callback only, under the stream's lock.
unsafe impl Send for Audio {}

impl Audio {
    pub fn new(shared: Arc<Shared>, passthrough: u8, output_device: String) -> Self {
        let last_device_gen = shared.audio_devices_changed.load(Ordering::Acquire);
        Self {
            shared,
            playout: None,
            passthrough,
            output_device,
            stream: std::ptr::null_mut(),
            opened_device_id: SDL_AudioDeviceID(0),
            opened_device_name: String::new(),
            channels: 0,
            sample_rate: 48_000,
            requested_hires_rate: 0,
            last_device_gen,
            place: false,
            floor_us: 0,
            period: SoundPeriod::Automatic,
            known: SoundMemory::default(),
            #[cfg(windows)]
            wasapi: None,
            #[cfg(target_vendor = "apple")]
            core_audio: None,
            #[cfg(target_vendor = "apple")]
            core_audio_excused_us: 0,
            #[cfg(target_vendor = "apple")]
            sdl_opened_us: None,
            #[cfg(target_vendor = "apple")]
            microphone_check: MicrophoneCheck::default(),
            callback: std::ptr::null(),
            let_go: false,
            back: None,
            no_output_noted: false,
            stereo_noted: false,
            controller_sinks: Vec::new(),
            headphone_pcm_scratch: Vec::new(),
            headphone_s16le_scratch: Vec::new(),
            haptics_mono_scratch: Vec::new(),
            last_sdl_gain_bits: 1.0_f32.to_bits(),
        }
    }

    fn with_requested_hires_rate(mut self, rate_hz: u32) -> Self {
        self.requested_hires_rate = rate_hz;
        self
    }

    fn placing(mut self, place: bool) -> Self {
        self.place = place;
        self
    }

    fn sound_period(mut self, period: SoundPeriod) -> Self {
        self.period = period;
        self
    }

    fn sound_buffer(mut self, floor_us: u32, known: SoundMemory) -> Self {
        self.floor_us = floor_us;
        self.known = known;
        self
    }

    /// Reads the current effective local playback gain from `shared.stream_gain` / `stream_muted`.
    fn current_local_gain(&self) -> f32 {
        effective_stream_gain(
            self.shared.stream_gain.load(Ordering::Relaxed),
            self.shared.stream_muted.load(Ordering::Relaxed),
        )
    }

    /// Applies local playback gain to the active SDL audio stream when it differs from the last
    /// applied value. Must be called without holding `StreamLock`. Zero overhead when unchanged at `1.0`.
    fn sync_sdl_gain(&mut self) -> f32 {
        let gain = self.current_local_gain();
        let bits = gain.to_bits();
        if !self.stream.is_null() && bits != self.last_sdl_gain_bits {
            // SAFETY: `self.stream` is live on this audio thread and unlocked here.
            if unsafe { SDL_SetAudioStreamGain(self.stream, gain) } {
                self.last_sdl_gain_bits = bits;
            }
        }
        gain
    }

    /// A failed output open: logged as before, and said once per stream as a toast (the
    /// `EchoCancelOff` notice channel is the generic toast-only notice). Silent continuation
    /// left users with a silent stream and no reason.
    fn note_no_output(&mut self) {
        if !self.tried_before() {
            eprintln!("nightjar: no audio output ({})", crate::sdl::error());
        }
        self.say_no_output();
    }

    fn say_no_output(&mut self) {
        // `next_us` is a step after the try that runs now.
        let patient = |back: Back| back.next_us < back.since_us + PATIENT_US + COME_BACK_US;
        if self.back.is_some_and(patient) {
            return;
        }
        self.output_open(false);
        if !self.no_output_noted {
            self.no_output_noted = true;
            self.shared.notify(Notice::EchoCancelOff(
                crate::strings::tr(NO_OUTPUT).to_owned(),
            ));
        }
    }

    /// Says once that this output mixes the stream's surround sound down.
    fn note_stereo_output(&mut self, own: i32, opened: i32) {
        if !self.stereo_noted && mixed_to_stereo(&sdl_audio_driver(), self.channels, own, opened) {
            self.stereo_noted = true;
            self.shared.notify(Notice::EchoCancelOff(
                crate::strings::tr(STEREO_OUTPUT).to_owned(),
            ));
        }
    }

    /// Whether the sound has an output, for the Control Center's first page.
    fn output_open(&self, open: bool) {
        self.shared
            .counters
            .audio_no_output
            .store(!open, Ordering::Relaxed);
    }

    /// Ends the SDL output, if one is open, and its callback's hold on the playout. Another output
    /// gets the playout only after this: two that take from it play it twice.
    fn close_sdl_stream(&mut self) {
        if !self.stream.is_null() {
            // SAFETY: opened on this Audio instance; the callback cannot run after this.
            unsafe { SDL_DestroyAudioStream(self.stream) };
            self.stream = std::ptr::null_mut();
        }
        if !self.callback.is_null() {
            // SAFETY: leaked via Arc::into_raw when that stream was opened, released once.
            drop(unsafe { Arc::from_raw(self.callback) });
            self.callback = std::ptr::null();
        }
    }

    /// Opens (or reopens after audio device hotplug) SDL's playback stream for `self.playout`.
    fn open_sdl_stream(&mut self, device_id: SDL_AudioDeviceID) {
        let Some(playout) = self.playout.as_ref().cloned() else {
            return;
        };
        self.close_sdl_stream();
        self.opened_device_id = SDL_AudioDeviceID(0);
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_F32,
            channels: sdl_channels(self.channels) as i32,
            freq: self.sample_rate as i32,
        };
        let own_channels = sdl_device_channels(device_id);
        // SAFETY: SDL audio subsystem is active; `spec` outlives the call.
        unsafe {
            self.stream = open_output(device_id, &spec, self.period);
            if self.stream.is_null() {
                self.note_no_output();
                self.shared
                    .counters
                    .audio_channels
                    .store(0, Ordering::Relaxed);
                return;
            }
            self.opened_device_id = device_id;
            #[cfg(target_vendor = "apple")]
            {
                self.sdl_opened_us = Some(now_us());
            }
            self.output_open(true);
            self.opened_device_name = sdl_device_name(self.stream);
            log_sdl_audio_device(self.stream, self.channels, self.sample_rate);
            self.note_stereo_output(
                own_channels,
                sdl_device_channels(SDL_GetAudioStreamDevice(self.stream)),
            );
            let device_frames = sdl_device_frames(self.stream, self.sample_rate);
            let level_us = self.known.level_at(&self.opened_device_name);
            {
                let mut guard = lock(&playout);
                guard.set_device_frames(device_frames);
                guard.stop();
                guard.start_at(level_us);
            }
            self.callback = Arc::into_raw(playout);
            if !SDL_SetAudioStreamGetCallback(
                self.stream,
                Some(conceal),
                self.callback as *mut c_void,
            ) {
                eprintln!(
                    "nightjar: late audio plays silence, not concealment ({})",
                    crate::sdl::error()
                );
                lock(&*self.callback).without_requests();
            }
            SDL_ResumeAudioStreamDevice(self.stream);
        }
        self.last_sdl_gain_bits = 1.0_f32.to_bits();
        self.sync_sdl_gain();
        self.shared
            .counters
            .audio_channels
            .store(self.channels as u64, Ordering::Relaxed);
    }

    /// Opens the picked output through SDL. Without one the stream goes on without sound, said
    /// once as a toast.
    fn open_sdl(&mut self) {
        let device = if self.output_device.trim().is_empty() {
            SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK
        } else {
            resolve_playback_device(&self.output_device, &playback_devices())
        };
        self.open_sdl_stream(device);
    }

    /// Moves the sound to the output picked during the stream, if one was. What was queued for the
    /// old output is dropped: it would play late on the new one.
    fn follow_picked_output(&mut self) {
        let Some(output) = lock(&self.shared.audio_output_picked).take() else {
            return;
        };
        if output.trim() == self.output_device.trim() {
            return;
        }
        eprintln!(
            "nightjar: audio: the sound moves to {}",
            if output.trim().is_empty() {
                "the system's default output"
            } else {
                "the output picked"
            }
        );
        self.output_device = output;
        self.no_output_noted = false;
        self.stereo_noted = false;
        if self.channels == 0 || self.is_away() {
            return;
        }
        self.open_picked_output();
    }

    /// "Mute in background": closes the output once the window was in the background for a moment,
    /// so that a headset connected to two devices can play the other one, and opens it again with
    /// the first packet after the window is back. The decoder goes on meanwhile, so the sound is
    /// in step at once. Follows Moonlight V+ PC (see NOTICE).
    fn follow_background(&mut self, now_us: u64) {
        let since = self.shared.output_unused_us.load(Ordering::Acquire);
        let unused = since != 0 && now_us.saturating_sub(since) >= LET_GO_US;
        if unused && !self.let_go && self.channels != 0 {
            eprintln!("nightjar: audio: muted in the background, the output is free for others");
            self.let_go = true;
            self.back = None;
            self.close_output();
        } else if since == 0 && std::mem::take(&mut self.let_go) {
            eprintln!("nightjar: audio: back from the background, opening the output");
            self.back = Some(Back {
                since_us: now_us,
                next_us: now_us,
                tries: 0,
            });
        }
        self.come_back(now_us, Self::open_again);
    }

    /// Tries to open an output every [`COME_BACK_US`] until one is open. `open` learns whether the
    /// window has only just come back.
    fn come_back(&mut self, now_us: u64, open: impl FnOnce(&mut Self, bool)) {
        let Some(back) = self.back.as_mut().filter(|back| now_us >= back.next_us) else {
            return;
        };
        back.next_us = now_us + COME_BACK_US;
        back.tries += 1;
        let just_back = now_us.saturating_sub(back.since_us) < PATIENT_US;
        // What changed meanwhile is part of this opening.
        self.last_device_gen = self.shared.audio_devices_changed.load(Ordering::Acquire);
        open(self, just_back);
        if self.has_output() {
            self.back = None;
        }
    }

    /// An output that was there before the window left mostly comes back in a moment, so SDL takes
    /// the place of a direct one only after that.
    fn open_again(&mut self, just_back: bool) {
        #[cfg(any(windows, target_vendor = "apple"))]
        if just_back && self.wants_direct() {
            self.open_direct();
            return;
        }
        #[cfg(not(any(windows, target_vendor = "apple")))]
        let _ = just_back;
        self.open_picked_output();
    }

    /// "Mute in background" closed the output, and it isn't open again yet.
    fn is_away(&self) -> bool {
        self.let_go || self.back.is_some()
    }

    /// The log has the reason already: only the first of a run of tries says it.
    fn tried_before(&self) -> bool {
        self.back.is_some_and(|back| back.tries > 1)
    }

    fn has_output(&self) -> bool {
        #[cfg(target_vendor = "apple")]
        if self.core_audio.is_some() {
            return true;
        }
        self.on_wasapi() || !self.stream.is_null()
    }

    /// Whether this stream plays through WASAPI or CoreAudio directly wherever that opens.
    #[cfg(any(windows, target_vendor = "apple"))]
    fn wants_direct(&self) -> bool {
        #[cfg(windows)]
        {
            self.channels == super::super::wasapi::CHANNELS || (self.place && self.channels == 8)
        }
        #[cfg(target_vendor = "apple")]
        {
            use super::super::coreaudio::{CHANNELS, RATE, places, switched_off};
            (self.channels == CHANNELS || (self.place && places(self.channels)))
                && self.sample_rate == RATE
                && self.output_device.trim().is_empty()
                && !switched_off()
        }
    }

    /// Opens the direct output. On Windows whatever plays goes on until it is open.
    #[cfg(any(windows, target_vendor = "apple"))]
    fn open_direct(&mut self) -> bool {
        #[cfg(windows)]
        {
            // The old one first: its thread lets go of the playout as it ends.
            drop(self.wasapi.take());
            let playout = self.playout.clone();
            playout.is_some_and(|playout| self.open_wasapi(playout))
        }
        #[cfg(target_vendor = "apple")]
        self.switch_to_direct(Self::open_core_audio)
    }

    /// Whether WASAPI plays, not SDL.
    fn on_wasapi(&self) -> bool {
        #[cfg(windows)]
        {
            self.wasapi.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Closes whatever plays, and with it its hold on the playout.
    fn close_output(&mut self) {
        // Joins the render thread, which then holds no reference to the playout.
        #[cfg(windows)]
        drop(self.wasapi.take());
        // Stops its callback, which then holds no reference to the playout.
        #[cfg(target_vendor = "apple")]
        drop(self.core_audio.take());
        self.close_sdl_stream();
        self.shared.sound_placed.store(false, Ordering::Release);
    }

    /// Opens the picked output for the stream that already plays.
    fn open_picked_output(&mut self) {
        if self.playout.is_none() {
            return;
        }
        self.close_output();
        #[cfg(any(windows, target_vendor = "apple"))]
        if self.wants_direct() {
            if self.open_direct() {
                return;
            }
            #[cfg(windows)]
            {
                if self.channels == super::super::wasapi::CHANNELS {
                    return;
                }
                // The decoder gives WASAPI's rate, whatever plays it.
                self.sample_rate = WASAPI_RATE;
            }
        }
        self.open_sdl();
    }

    #[cfg(any(target_vendor = "apple", test))]
    fn switch_to_direct(&mut self, open: impl FnOnce(&mut Self) -> bool) -> bool {
        self.close_sdl_stream();
        #[cfg(target_vendor = "apple")]
        {
            self.core_audio = None;
        }
        open(self)
    }

    /// Re-evaluates SDL playback device routing when an audio device was added or removed.
    fn maybe_reopen_on_hotplug(&mut self) {
        self.reopen_on_hotplug(
            #[cfg(any(windows, target_vendor = "apple"))]
            Self::open_direct,
        );
    }

    fn reopen_on_hotplug(
        &mut self,
        #[cfg(any(windows, target_vendor = "apple"))] open: impl FnOnce(&mut Self) -> bool,
    ) {
        if self.is_away() {
            return;
        }
        #[cfg(windows)]
        if self.wasapi.is_some() {
            // The WASAPI thread reopens on its own: a default-endpoint change, and (for a named
            // output) a device removal or state change, each re-resolved by name there.
            return;
        }
        #[cfg(target_vendor = "apple")]
        if self.keep_core_audio() {
            return;
        }
        let current_gen = self.shared.audio_devices_changed.load(Ordering::Acquire);
        if current_gen == self.last_device_gen {
            return;
        }
        self.last_device_gen = current_gen;
        if self.channels == 0 || self.playout.is_none() {
            return;
        }
        // The output that fits the stream best may be there again, whatever made it leave.
        #[cfg(target_vendor = "apple")]
        let settles = self
            .sdl_opened_us
            .is_some_and(|at| now_us().saturating_sub(at) < SDL_SETTLES_US);
        #[cfg(windows)]
        let settles = false;
        #[cfg(any(windows, target_vendor = "apple"))]
        if !settles && self.wants_direct() {
            if open(self) {
                return;
            }
            // 7.1.4 is WASAPI's alone on Windows, where no 7.1 is made of it.
            #[cfg(windows)]
            if self.channels == super::super::wasapi::CHANNELS {
                return;
            }
            // Apple's needed SDL's closed first.
            #[cfg(target_vendor = "apple")]
            if self.stream.is_null() {
                self.open_sdl();
                return;
            }
        }
        let named = !self.output_device.trim().is_empty();
        // SAFETY: `self.stream` is checked non-null before querying its bound device.
        let detached =
            !self.stream.is_null() && unsafe { SDL_GetAudioStreamDevice(self.stream).0 == 0 };
        // On iOS, CoreAudio route changes and AVAudioSession interruption/background recovery
        // leave the default-playback SDL audio stream stopped or stale without detaching it,
        // so reopen/resume the stream whenever `audio_devices_changed` bumps.
        if !cfg!(any(target_os = "ios", target_os = "tvos"))
            && !self.stream.is_null()
            && !named
            && !detached
        {
            // SDL3 migrates `SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK` transparently on OS default
            // output or format changes (e.g. macOS speakers <-> Bluetooth), which can change
            // the device period without detaching the stream. It opens the new device with the
            // period every other stream asks for, so ours opens again for its shorter one.
            // SAFETY: `self.stream` is non-null and open until cleanup, which runs on this thread.
            let device = unsafe { sdl_device_name(self.stream) };
            let moved = device != self.opened_device_name;
            if moved && short_period(self.sample_rate, self.period).is_some() {
                eprintln!("nightjar: audio: the output moved; opening it with a 5 ms period");
                self.open_sdl_stream(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK);
            } else {
                self.refresh_device_frames();
                if moved {
                    self.opened_device_name = device;
                    let level_us = self.known.level_at(&self.opened_device_name);
                    if let Some(playout) = &self.playout {
                        lock(playout).start_at(level_us);
                    }
                }
            }
            return;
        }
        let wanted = if named {
            resolve_playback_device(&self.output_device, &playback_devices())
        } else {
            SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK
        };
        if !cfg!(any(target_os = "ios", target_os = "tvos"))
            && !self.stream.is_null()
            && !detached
            && wanted == self.opened_device_id
        {
            self.refresh_device_frames();
            return;
        }
        eprintln!("nightjar: audio output devices changed; reopening playback stream");
        self.open_sdl_stream(wanted);
    }

    /// Hands the playout the period of the device SDL now has the stream on, which a move to a
    /// new default output or a format change can alter.
    ///
    /// The playout's lock alone, never the stream's around it: `sdl_device_frames` takes the
    /// device's lock (see there). `conceal` takes the playout's lock inside the stream's, so
    /// taking it alone keeps that order.
    fn refresh_device_frames(&self) {
        let Some(playout) = self.playout.as_ref() else {
            return;
        };
        if self.stream.is_null() {
            return;
        }
        // SAFETY: `self.stream` is non-null and open until cleanup, which runs on this thread.
        let device_frames = unsafe { sdl_device_frames(self.stream, self.sample_rate) };
        lock(playout).set_device_frames(device_frames);
    }

    /// Where `play` puts what it decoded, locked for the call: the output's lock first, as the
    /// output holds it while it asks the playout for concealment.
    fn sink(&self) -> Sink<'_> {
        #[cfg(windows)]
        if let Some(output) = &self.wasapi {
            return Sink::Pulled(lock(&output.queue));
        }
        #[cfg(target_vendor = "apple")]
        if let Some(output) = &self.core_audio {
            return Sink::Pulled(output.queue());
        }
        if self.stream.is_null() {
            Sink::None
        } else {
            Sink::Sdl {
                stream: self.stream,
                channels: self.channels,
                _locked: StreamLock::new(self.stream),
            }
        }
    }

    /// 7.1.4, or 7.1 for Windows' spatial sound, through WASAPI (`wasapi`). Without an output
    /// 7.1 is left to SDL (false), and 7.1.4 goes on without sound, as a stream on SDL does.
    #[cfg(windows)]
    fn init_wasapi(&mut self, decoder: AudioDecoder, frame_samples: usize) -> bool {
        let decoder = decoder.with_target_rate(self.sample_rate, WASAPI_RATE);
        let playout_frame_samples =
            scaled_frame_samples(self.sample_rate, WASAPI_RATE, frame_samples);
        let mut playout = Playout::with_sample_rate(decoder, WASAPI_RATE, playout_frame_samples, 0);
        playout.set_floor_us(self.floor_us);
        let playout = Arc::new(Mutex::new(playout));
        self.playout = Some(playout.clone());
        if !self.open_wasapi(playout) && self.channels != super::super::wasapi::CHANNELS {
            // The decoder now gives WASAPI's rate, whatever plays it.
            self.sample_rate = WASAPI_RATE;
            return false;
        }
        true
    }

    /// Opens the picked output through WASAPI for `playout`, which gives its rate. WASAPI resolves
    /// the name, falling back to the default output (said in the log) when no active endpoint has
    /// it. False when none opened; 7.1.4, which nothing else plays, says so.
    #[cfg(windows)]
    fn open_wasapi(&mut self, playout: Arc<Mutex<Playout>>) -> bool {
        match super::super::wasapi::Output::open_named(
            &self.output_device,
            self.channels,
            self.place.then(|| self.shared.sound_placed.clone()),
            self.period,
        ) {
            Ok(output) => {
                let period = output.period_frames();
                // Its thread follows the system's default output by itself: which one that is stays
                // unknown here, so only a picked one has a level.
                let level_us = self.known.level_at(self.output_device.trim());
                // SDL may have played until now: only one output takes from the playout.
                self.close_sdl_stream();
                {
                    let mut playout = lock(&playout);
                    playout.stop();
                    playout.set_device_frames(period);
                    playout.start_at(level_us);
                }
                {
                    let mut q = lock(&output.queue);
                    q.playout = Some(playout);
                    q.stream_gain = self.shared.stream_gain.clone();
                    q.stream_muted = self.shared.stream_muted.clone();
                }
                eprintln!(
                    "nightjar: audio: {} channels through WASAPI ({} Hz -> {} Hz), {} frames a period",
                    self.channels, self.sample_rate, WASAPI_RATE, period
                );
                self.wasapi = Some(output);
                self.output_open(true);
                true
            }
            Err(e) => {
                if !self.tried_before() {
                    eprintln!(
                        "nightjar: no WASAPI output for {} channels ({e})",
                        self.channels
                    );
                }
                if self.channels == super::super::wasapi::CHANNELS {
                    self.say_no_output();
                }
                false
            }
        }
    }

    /// Plays `self.playout` through CoreAudio directly. False leaves it to SDL.
    #[cfg(target_vendor = "apple")]
    fn open_core_audio(&mut self) -> bool {
        use super::super::coreaudio::{CHANNELS, Output, RATE};
        self.shared.sound_placed.store(false, Ordering::Release);
        if !self.wants_direct() {
            return false;
        }
        let place = self.channels != CHANNELS;
        let Some(playout) = self.playout.clone() else {
            return false;
        };
        // The old one first: it stops its callback before the playout starts over.
        self.core_audio = None;
        let opened = if place {
            Output::open_placed(self.channels)
        } else {
            Output::open()
        };
        match opened {
            Ok(output) => {
                let level_us = self.known.level_at(super::super::coreaudio::output_kind());
                {
                    let mut playout = lock(&playout);
                    playout.set_device_frames(output.period_frames());
                    playout.stop();
                    playout.start_at(level_us);
                }
                {
                    let mut queue = output.queue();
                    queue.stream_gain = self.shared.stream_gain.clone();
                    queue.stream_muted = self.shared.stream_muted.clone();
                    queue.playout = Some(playout);
                }
                match output.placed() {
                    None => eprintln!("nightjar: audio: stereo through CoreAudio, {RATE} Hz"),
                    Some(placed) => {
                        eprintln!(
                            "nightjar: audio: {} channels through Apple's spatial mixer, {placed}",
                            self.channels
                        );
                        self.shared
                            .sound_placed
                            .store(placed.around_the_player(), Ordering::Release);
                    }
                }
                // Starting the unit can itself block. Measure from when it
                // actually opened, on the new route (including Bluetooth).
                self.core_audio_excused_us = now_us();
                #[cfg(target_os = "ios")]
                {
                    self.microphone_check.route = crate::ios_bridge::audio_route();
                }
                self.core_audio = Some(output);
                self.output_open(true);
                self.shared
                    .counters
                    .audio_channels
                    .store(self.channels as u64, Ordering::Relaxed);
                true
            }
            Err(e) => {
                if !self.tried_before() {
                    eprintln!("nightjar: audio: no direct CoreAudio output ({e})");
                }
                false
            }
        }
    }

    /// Acts on [`direct_output`]. False when SDL plays the stream.
    #[cfg(target_vendor = "apple")]
    fn keep_core_audio(&mut self) -> bool {
        let Some(output) = &self.core_audio else {
            return false;
        };
        let mobile = !cfg!(target_os = "macos");
        #[cfg(target_os = "ios")]
        self.microphone_check
            .update(self.shared.microphone_changed_us.load(Ordering::Acquire));
        let held = crate::ios_bridge::audio_is_interrupted()
            || (mobile && self.shared.background_muted.load(Ordering::Acquire));
        let generation = self.shared.audio_devices_changed.load(Ordering::Acquire);
        let news = generation != self.last_device_gen;
        let now = now_us();
        if held || news || self.microphone_check.changing() {
            self.core_audio_excused_us = now;
        }
        let last_pull = output.asked_us().max(self.core_audio_excused_us);
        let next = direct_output(DirectOutput {
            mobile,
            placed: output.placed().is_some(),
            held,
            news,
            outdated: news && output.placed().is_some_and(|placed| placed.outdated()),
            microphone: self.microphone_check,
            last_pull,
            now,
        });
        if held || self.microphone_check.changing() {
            // A change is still news when the sound is ours again.
            return true;
        }
        self.last_device_gen = generation;
        match next {
            Direct::Keep => {
                // On a Mac the output follows the system's default one by itself.
                let kind = news.then(super::super::coreaudio::output_kind);
                if let Some(kind) = kind.filter(|kind| !self.known.is_at(kind)) {
                    let level_us = self.known.level_at(kind);
                    if let Some(playout) = &self.playout {
                        lock(playout).start_at(level_us);
                    }
                }
                return true;
            }
            Direct::Reopen => {
                self.microphone_check.retried = true;
                if self.open_core_audio() {
                    return true;
                }
            }
            Direct::GiveUp => {}
        }
        eprintln!("nightjar: audio: playing through SDL instead of CoreAudio directly");
        self.core_audio = None;
        super::super::coreaudio::leave_current_thread_workgroup();
        self.shared.sound_placed.store(false, Ordering::Release);
        self.open_sdl_stream(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK);
        true
    }

    fn sink_sample_rate(&self) -> u32 {
        #[cfg(windows)]
        if self.wasapi.is_some() {
            return WASAPI_RATE;
        }
        self.sample_rate
    }

    fn haptics_sample_rate(&self) -> u32 {
        #[cfg(windows)]
        if self.wasapi.is_some() {
            return WASAPI_RATE;
        }
        self.shared
            .counters
            .audio_sample_rate
            .load(Ordering::Relaxed)
            .max(48_000)
    }

    fn play_locked(&mut self, packet: Option<&[u8]>, playout: &Arc<Mutex<Playout>>) {
        /// The reserve changed: it now holds sound for `reserve_ms` of lateness.
        struct LogNote {
            reserve_ms: f64,
            queued_ms: f64,
            concealed: u64,
            skipped: u64,
        }
        // Apply local stream gain / quick-mute outside `StreamLock` (zero overhead at unity 1.0).
        let local_gain = self.sync_sdl_gain();
        // Query controller-headphone routing and pre-reserve reusable scratch buffers OUTSIDE both
        // SDL output and playout locks so `controller_sinks` mutexes are never nested inside
        // `StreamLock` or `Playout`.
        let rate = self.sink_sample_rate().max(1);
        let any_controller_routed = supports_controller_headphones(rate)
            && self.controller_sinks.iter().any(|h| lock(h).is_routed());
        if any_controller_routed {
            let min_samples = HEADPHONE_SCRATCH_MIN_FRAMES * self.channels.max(2);
            if self.headphone_pcm_scratch.capacity() < min_samples {
                let extra = min_samples - self.headphone_pcm_scratch.len();
                self.headphone_pcm_scratch.reserve(extra);
            }
            let min_bytes = HEADPHONE_SCRATCH_MIN_FRAMES * 4;
            if self.headphone_s16le_scratch.capacity() < min_bytes {
                let extra = min_bytes - self.headphone_s16le_scratch.len();
                self.headphone_s16le_scratch.reserve(extra);
            }
        }
        let mut headphone_scratch = std::mem::take(&mut self.headphone_pcm_scratch);
        headphone_scratch.clear();
        let mut headphone_s16le_scratch = std::mem::take(&mut self.headphone_s16le_scratch);
        let mut headphone_channels = 0usize;
        let mut log_note: Option<LogNote> = None;
        let settled;
        let audio_haptics_enabled =
            self.shared.audio_haptics_enabled.load(Ordering::Relaxed) && local_gain > 0.0;
        if audio_haptics_enabled && self.haptics_mono_scratch.len() < 1920 {
            self.haptics_mono_scratch.resize(1920, 0);
        }
        let mut haptics_mono = std::mem::take(&mut self.haptics_mono_scratch);
        let mut haptics_frames = 0usize;
        {
            // The output's lock first, as SDL takes it before calling `conceal`.
            let mut sink = self.sink();
            let mut playout = lock(playout);
            playout.set_muted(self.shared.background_muted.load(Ordering::Relaxed));
            let channels = playout.channels();
            let bytes_per_sample = 4 * channels as i32;
            // Without an output the packets are only decoded, as they are for a controller's.
            let routed = (any_controller_routed || self.is_away()) && channels > 0;
            apply_external_route_transition(&mut playout, routed, || sink.clear());
            let queued = sink.queued();
            let fed = playout.packet(packet, (queued / bytes_per_sample) as usize, now_us());
            let counters = &self.shared.counters;
            let bytes_per_us = f64::from(rate) * f64::from(bytes_per_sample) / 1_000_000.0;
            counters
                .audio_queued_us
                .store((f64::from(queued) / bytes_per_us) as u64, Ordering::Relaxed);
            counters
                .audio_concealed
                .fetch_add(playout.take_concealed(), Ordering::Relaxed);
            let lead = match fed {
                Fed::Play { lead, underrun } => {
                    if underrun {
                        counters.audio_underruns.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(lead)
                }
                Fed::Skipped => {
                    counters.audio_dropped.fetch_add(1, Ordering::Relaxed);
                    None
                }
                Fed::Passed | Fed::Failed => None,
            };
            settled = playout.take_settled();
            if let Some(reserve_ms) = playout.take_reserve_change() {
                log_note = Some(LogNote {
                    reserve_ms,
                    queued_ms: f64::from(queued) / bytes_per_us / 1000.0,
                    concealed: counters.audio_concealed.load(Ordering::Relaxed),
                    skipped: counters.audio_dropped.load(Ordering::Relaxed),
                });
            }
            if let Some(lead) = lead {
                let pcm = playout.pcm();
                if audio_haptics_enabled && channels > 0 {
                    let active = &pcm[lead * channels..];
                    haptics_frames =
                        downmix_haptics_mono(active, channels, local_gain, &mut haptics_mono);
                }
                if routed {
                    let active = &pcm[lead * channels..];
                    if any_controller_routed {
                        scale_pcm_into(active, local_gain, &mut headphone_scratch);
                        headphone_channels = channels;
                    }
                    counters.audio_queued_us.store(0, Ordering::Relaxed);
                } else if !sink.is_none() {
                    sink.put(pcm);
                }
            }
        }
        // Once a minute at most, and outside both locks too.
        if let Some(settled) = settled.and_then(|settled| self.known.settled(settled)) {
            *lock(&self.shared.sound_settled) = Some(settled);
        }
        // Downmix once and feed controller headphone sinks outside both SDL output and playout
        // locks (zero lock nesting, zero steady-state allocations).
        if headphone_channels > 0 && !headphone_scratch.is_empty() {
            crate::controller_audio::downmix_stereo_s16le(
                &headphone_scratch,
                headphone_channels,
                &mut headphone_s16le_scratch,
            );
            for headphones in &self.controller_sinks {
                let mut headphones = lock(headphones);
                headphones.set_headphone_floor_us(self.floor_us);
                headphones.headphones_s16le(&headphone_s16le_scratch);
            }
        }
        self.headphone_pcm_scratch = headphone_scratch;
        self.headphone_s16le_scratch = headphone_s16le_scratch;
        // Perform non-blocking ring push and stderr logging outside SDL's audio stream and
        // playout locks so real-time audio callbacks never stall behind I/O.
        if haptics_frames > 0 {
            let sample_rate = self.haptics_sample_rate();
            self.shared.audio_haptics_ring.try_push_interleaved(
                &haptics_mono[..haptics_frames],
                1,
                sample_rate,
            );
        }
        self.haptics_mono_scratch = haptics_mono;
        if let Some(LogNote {
            reserve_ms,
            queued_ms,
            concealed,
            skipped,
        }) = log_note
        {
            eprintln!(
                "nightjar: audio: holding sound for packets up to {reserve_ms:.1} ms late ({queued_ms:.1} ms queued, so far {concealed} concealed, {skipped} left out)",
            );
        }
    }
}

/// An audio output, locked (`Audio::sink`).
enum Sink<'a> {
    None,
    Sdl {
        stream: *mut SDL_AudioStream,
        /// The playout's; SDL's own are [`sdl_channels`].
        channels: usize,
        _locked: StreamLock,
    },
    #[cfg(any(windows, target_vendor = "apple"))]
    Pulled(std::sync::MutexGuard<'a, super::super::pull_queue::Queue>),
    #[cfg(not(any(windows, target_vendor = "apple")))]
    #[allow(
        dead_code,
        reason = "retains lifetime 'a when the Pulled variant is absent"
    )]
    Unused(std::marker::PhantomData<&'a ()>),
}

impl Sink<'_> {
    fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// Bytes waiting for the device, counted in the playout's channels.
    fn queued(&self) -> i32 {
        match self {
            Self::Sdl {
                stream, channels, ..
            } => {
                // SAFETY: the stream is open until cleanup, which runs on this thread.
                let bytes = unsafe { SDL_GetAudioStreamQueued(*stream) }.max(0);
                let channels = (*channels).max(1);
                bytes / sdl_channels(channels) as i32 * channels as i32
            }
            #[cfg(any(windows, target_vendor = "apple"))]
            Self::Pulled(queue) => (queue.pcm.len() * 4) as i32,
            _ => 0,
        }
    }

    fn clear(&mut self) {
        match self {
            // SAFETY: as above.
            Self::Sdl { stream, .. } => {
                unsafe { SDL_ClearAudioStream(*stream) };
            }
            #[cfg(any(windows, target_vendor = "apple"))]
            Self::Pulled(queue) => queue.pcm.clear(),
            _ => {}
        }
    }

    fn put(&mut self, pcm: &[f32]) {
        match self {
            // SAFETY: as above; pcm is valid for the call.
            Self::Sdl {
                stream, channels, ..
            } => {
                unsafe { put_sdl(*stream, pcm, *channels) };
            }
            #[cfg(any(windows, target_vendor = "apple"))]
            Self::Pulled(queue) => queue.pcm.extend(pcm),
            _ => {}
        }
    }
}

/// The channels SDL plays of a stream's: it has no more than 7.1.
fn sdl_channels(channels: usize) -> usize {
    channels.min(8)
}

/// Hands SDL `pcm` of a stream with so many `channels`. 7.1.4, which only another output than
/// Apple's mixer or WASAPI gets here, goes as 7.1 in pieces on the stack: SDL's callback must not
/// allocate.
///
/// # Safety
/// `stream` is open.
unsafe fn put_sdl(stream: *mut SDL_AudioStream, pcm: &[f32], channels: usize) {
    let put = |pcm: &[f32]| {
        // SAFETY: the caller's stream; pcm is valid for the call.
        unsafe {
            SDL_PutAudioStreamData(
                stream,
                pcm.as_ptr().cast::<c_void>(),
                (pcm.len() * 4) as i32,
            )
        };
    };
    if channels != 12 {
        put(pcm);
        return;
    }
    let mut below = [[0.0; 8]; 128];
    for piece in pcm.as_chunks::<12>().0.chunks(below.len()) {
        for (out, frame) in below.iter_mut().zip(piece) {
            *out = fold_heights(frame);
        }
        put(below[..piece.len()].as_flattened());
    }
}

/// Each height channel in the one below it at -3 dB.
fn fold_heights(frame: &[f32; 12]) -> [f32; 8] {
    let [fl, fr, fc, lfe, bl, br, sl, sr, tfl, tfr, tbl, tbr] = *frame;
    let with = |below: f32, above: f32| {
        (below + above * std::f32::consts::FRAC_1_SQRT_2).clamp(-1.0, 1.0)
    };
    [with(fl, tfl), with(fr, tfr), fc, lfe, with(bl, tbl), with(br, tbr), sl, sr]
}

/// Holds an audio stream's lock (none for a null stream) until dropped.
struct StreamLock(*mut SDL_AudioStream);

impl StreamLock {
    fn new(stream: *mut SDL_AudioStream) -> Self {
        // SAFETY: a non-null stream is open until cleanup, which runs on the same thread.
        if !stream.is_null() && !unsafe { SDL_LockAudioStream(stream) } {
            return Self(std::ptr::null_mut());
        }
        Self(stream)
    }
}

impl Drop for StreamLock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: locked in new.
            unsafe { SDL_UnlockAudioStream(self.0) };
        }
    }
}

/// SDL takes a device period, and wants `additional` bytes more than are queued: conceal them.
/// SDL holds the stream's lock, so this never runs while `play` feeds the stream.
unsafe extern "C" fn conceal(
    userdata: *mut c_void,
    stream: *mut SDL_AudioStream,
    additional: i32,
    _total: i32,
) {
    // SAFETY: userdata is the `Arc` reference `init` leaked; it outlives the stream.
    let mut playout = lock(unsafe { &*(userdata as *const Mutex<Playout>) });
    let now = now_us();
    playout.taken(now);
    if additional <= 0 {
        return;
    }
    let channels = playout.channels();
    let frame_bytes = 4 * sdl_channels(channels);
    let pcm = playout.starve(additional as usize / frame_bytes, now);
    if !pcm.is_empty() {
        // SAFETY: the stream is the one this callback was set on.
        unsafe { put_sdl(stream, pcm, channels) };
    }
}

impl AudioRenderer for Audio {
    fn init(&mut self, setup: &AudioSetup) -> Result<(), i32> {
        self.cleanup();
        self.shared.sound_placed.store(false, Ordering::Release);
        use rubylight_protocol::audio_ext::{CODEC_OPUS, CODEC_PCM};
        let opus = &setup.opus;
        let channels = setup.configuration.channel_count;
        let name = nightjar_core::audio::passthrough::codec_name(setup.codec);
        let pcm_bits = setup.pcm_format.map_or(16, |fmt| fmt.bits);
        let decoder = match setup.codec {
            CODEC_PCM if pcm_bits == 24 => AudioDecoder::pcm24(usize::from(channels)),
            CODEC_PCM => AudioDecoder::Pcm {
                channels: usize::from(channels),
            },
            CODEC_OPUS => AudioDecoder::Opus(media::OpusDecoder::new(
                opus.channel_count,
                opus.streams,
                opus.coupled_streams,
                &opus.mapping,
            )?),
            _ => {
                // Never asked for (`passthrough_codecs`): refuse rather than play noise.
                eprintln!("nightjar: audio: the stream is {name}, which this client cannot play");
                return Err(-1);
            }
        };
        if setup.codec == CODEC_PCM {
            eprintln!(
                "nightjar: audio: PCM passthrough, {channels} channels, {pcm_bits}-bit, {} ms packets",
                setup.packet_duration_ms
            );
        }
        let negotiated_hires_rate = if setup.codec == CODEC_PCM {
            setup.pcm_format.map_or(48_000, |fmt| fmt.rate_hz)
        } else {
            0
        };
        if self.requested_hires_rate > 48_000 && negotiated_hires_rate != self.requested_hires_rate {
            let actual_hz = if setup.codec == CODEC_PCM {
                negotiated_hires_rate
            } else if setup.opus.sample_rate > 0 {
                setup.opus.sample_rate
            } else {
                48_000
            };
            eprintln!(
                "nightjar: audio: requested {} Hz PCM was not negotiated; playing {name} at {actual_hz} Hz",
                self.requested_hires_rate
            );
            self.shared.notify(Notice::HiResFallback {
                requested_hz: self.requested_hires_rate,
                actual_hz,
                opus: setup.codec != CODEC_PCM,
            });
        } else if setup.codec != CODEC_PCM && self.passthrough != 0 {
            eprintln!(
                "nightjar: audio: the PC did not offer PCM audio for {channels} channels; playing Opus"
            );
            self.shared.notify(Notice::PassthroughOpus);
        }
        let channels = decoder.channels();
        let sample_rate = if setup.codec == CODEC_PCM
            && let Some(fmt) = setup.pcm_format
        {
            fmt.rate_hz
        } else if setup.opus.sample_rate > 0 {
            setup.opus.sample_rate
        } else {
            48_000
        };
        let bit_depth = if setup.codec == CODEC_PCM {
            pcm_bits
        } else {
            32
        };
        self.shared
            .counters
            .audio_codec
            .store(setup.codec, Ordering::Relaxed);
        self.shared
            .counters
            .audio_sample_rate
            .store(sample_rate, Ordering::Relaxed);
        self.shared
            .counters
            .audio_bit_depth
            .store(bit_depth, Ordering::Relaxed);
        self.shared.counters.audio_bytes.store(0, Ordering::Relaxed);
        self.channels = channels;
        self.sample_rate = sample_rate;
        self.last_device_gen = self.shared.audio_devices_changed.load(Ordering::Acquire);
        #[cfg(windows)]
        if self.wants_direct() {
            if self.init_wasapi(decoder, setup.samples_per_frame as usize) {
                self.shared
                    .counters
                    .audio_channels
                    .store(channels as u64, Ordering::Relaxed);
            } else {
                self.open_sdl();
            }
            return Ok(());
        }
        // Before the output: it asks the playout for sound as soon as it is open, and tells it
        // how much it takes at once.
        let mut playout =
            Playout::with_sample_rate(decoder, sample_rate, setup.samples_per_frame as usize, 0);
        playout.set_floor_us(self.floor_us);
        self.playout = Some(Arc::new(Mutex::new(playout)));
        #[cfg(target_vendor = "apple")]
        if self.open_core_audio() {
            return Ok(());
        }
        self.open_sdl();
        Ok(())
    }

    fn play(&mut self, packet: Option<&[u8]>) {
        if let Some(bytes) = packet {
            self.shared
                .counters
                .audio_bytes
                .fetch_add(bytes.len() as u64, Ordering::Relaxed);
        }
        self.follow_picked_output();
        self.follow_background(now_us());
        self.maybe_reopen_on_hotplug();
        #[cfg(target_vendor = "apple")]
        if let Some(output) = &self.core_audio {
            output.join_current_thread();
        } else {
            super::super::coreaudio::leave_current_thread_workgroup();
        }
        let Some(playout) = self.playout.as_ref().cloned() else {
            return;
        };
        // Snapshot controller sinks before acquiring `sink`/`playout` locks so we never hold
        // audio playout/stream locks across `shared.controller_audio`.
        self.controller_sinks.clear();
        if supports_controller_headphones(self.sink_sample_rate())
            && self.shared.controller_audio.has_any()
        {
            let guard = lock(&self.shared.controller_audio);
            self.controller_sinks
                .extend(guard.iter().filter_map(std::sync::Weak::upgrade));
        }
        self.play_locked(packet, &playout);
        self.controller_sinks.clear();
    }

    fn can_be_left_behind(&self) -> bool {
        // SDL has one device object per output for the whole process: opening that output again and
        // SDL_Quit both wait for a close that hangs. Without an output now, one plugged in later
        // opens through SDL too. Only the WASAPI output is this stream's own.
        self.on_wasapi()
    }

    fn cleanup(&mut self) {
        self.close_output();
        self.let_go = false;
        self.back = None;
        self.playout = None;
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.cleanup();
    }
}

#[cfg(test)]
mod direct_output_tests {
    use super::*;

    const PHONE: DirectOutput = DirectOutput {
        mobile: true,
        placed: false,
        held: false,
        news: false,
        outdated: false,
        microphone: MicrophoneCheck {
            changed_us: 0,
            route: 0,
            retried: false,
        },
        last_pull: 0,
        now: 0,
    };

    const CHANGED: MicrophoneCheck = MicrophoneCheck {
        changed_us: 400_000,
        route: 2,
        ..PHONE.microphone
    };

    #[test]
    fn a_call_or_the_background_is_no_reason_to_leave_the_direct_output() {
        for news in [false, true] {
            for microphone in [PHONE.microphone, CHANGED] {
                let held = DirectOutput {
                    held: true,
                    news,
                    microphone,
                    now: 60_000_000,
                    ..PHONE
                };
                assert_eq!(direct_output(held), Direct::Keep);
            }
        }
        // The sound is ours again: a new output, however long the old one was silent.
        let back = DirectOutput {
            news: true,
            now: 60_000_000,
            ..PHONE
        };
        assert_eq!(direct_output(back), Direct::Reopen);
    }

    #[test]
    fn changing_sessions_must_not_give_up_the_device_after_400_ms() {
        let changing = MicrophoneCheck {
            changed_us: u64::MAX,
            ..CHANGED
        };
        for news in [false, true] {
            let session = DirectOutput {
                microphone: changing,
                now: 400_000,
                news,
                ..PHONE
            };
            assert_eq!(direct_output(session), Direct::Keep);
            let done = DirectOutput {
                microphone: CHANGED,
                now: 649_999,
                ..session
            };
            assert_eq!(
                direct_output(done),
                if news { Direct::Reopen } else { Direct::Keep }
            );
        }
    }

    #[test]
    fn bluetooth_can_take_1200_ms_to_start_after_an_ios_mic_change() {
        for route in [4, 5] {
            check_slow_route(route);
        }
    }

    #[test]
    fn airplay_car_hdmi_and_unknown_routes_can_take_as_long_as_bluetooth() {
        for route in [0, 3] {
            check_slow_route(route);
        }
    }

    fn check_slow_route(route: i32) {
        for retried in [false, true] {
            let microphone = MicrophoneCheck {
                route,
                retried,
                ..CHANGED
            };
            let opening = DirectOutput {
                microphone,
                last_pull: 500_000,
                now: 1_700_000,
                ..PHONE
            };
            assert_eq!(direct_output(opening), Direct::Keep);
            assert_eq!(
                direct_output(DirectOutput {
                    now: 3_499_999,
                    ..opening
                }),
                Direct::Keep
            );
            assert_eq!(
                direct_output(DirectOutput {
                    now: 3_500_000,
                    ..opening
                }),
                if retried {
                    Direct::GiveUp
                } else {
                    Direct::Reopen
                }
            );
        }
    }

    #[test]
    fn changing_the_microphone_reopens_once_then_keeps_only_a_healthy_output() {
        assert!(!PHONE.microphone.checking(1));
        assert!(CHANGED.checking(1));
        assert!(CHANGED.checking(2_399_999));
        assert!(!CHANGED.checking(2_400_000));
        for placed in [false, true] {
            let stuck = DirectOutput {
                microphone: CHANGED,
                placed,
                now: 650_000,
                ..PHONE
            };
            assert_eq!(direct_output(stuck), Direct::Reopen);
            assert_eq!(
                direct_output(DirectOutput {
                    mobile: false,
                    ..stuck
                }),
                Direct::Keep
            );
            let reopened = DirectOutput {
                microphone: MicrophoneCheck {
                    retried: true,
                    ..CHANGED
                },
                last_pull: 700_000,
                now: 949_999,
                ..stuck
            };
            assert_eq!(direct_output(reopened), Direct::Keep);
            let dead = DirectOutput {
                now: 950_000,
                ..reopened
            };
            assert_eq!(direct_output(dead), Direct::GiveUp);
            assert_eq!(
                direct_output(DirectOutput {
                    last_pull: 945_000,
                    ..dead
                }),
                Direct::Keep
            );
            assert_eq!(
                direct_output(DirectOutput { news: true, ..dead }),
                Direct::Reopen
            );
        }
    }

    #[test]
    fn placed_surround_is_made_again_for_a_new_output_on_a_mac_too() {
        let told = |mobile, placed, outdated| {
            direct_output(DirectOutput {
                mobile,
                placed,
                news: true,
                outdated,
                ..PHONE
            })
        };
        assert_eq!(told(false, true, true), Direct::Reopen);
        assert_eq!(told(false, true, false), Direct::Keep, "told twice of one");
        assert_eq!(told(false, false, false), Direct::Keep);
        for placed in [false, true] {
            assert_eq!(told(true, placed, false), Direct::Reopen, "iOS' route");
        }
    }

    #[test]
    fn an_output_that_never_asks_is_given_up_after_three_seconds() {
        for mobile in [false, true] {
            let waits = |silent_us| {
                direct_output(DirectOutput {
                    mobile,
                    now: silent_us,
                    ..PHONE
                })
            };
            assert_eq!(waits(1_500_000), Direct::Keep, "Bluetooth takes its time");
            assert_eq!(waits(3_000_000), Direct::GiveUp);
        }
    }
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    #[test]
    fn windows_sdl_short_period_is_opt_in() {
        use SoundPeriod::{Automatic, Normal, Short};
        for env in [None, Some(""), Some("invalid")] {
            assert!(!windows_sdl_short_period(env, Automatic), "{env:?}");
            assert!(windows_sdl_short_period(env, Short), "{env:?}");
            assert!(!windows_sdl_short_period(env, Normal), "{env:?}");
        }
        for setting in SoundPeriod::ALL {
            assert!(windows_sdl_short_period(Some(" 1 "), setting));
            assert!(!windows_sdl_short_period(Some(" 0 "), setting));
        }
    }

    #[test]
    fn pipewire_gets_5_ms_periods_and_the_others_keep_10() {
        use SoundPeriod::{Automatic, Normal, Short};
        for (set, setting, short) in [
            (None, Automatic, true),
            (None, Short, true),
            (None, Normal, false),
            (Some(" 0 "), Automatic, false),
            (Some("0"), Short, false),
            (Some("1"), Normal, true),
        ] {
            assert_eq!(
                server_takes_short_period("pipewire", set, setting),
                short,
                "{set:?} {setting:?}"
            );
            // Asked for or not, the short period would starve these.
            for driver in ["pulseaudio", "alsa", "unknown"] {
                assert!(
                    !server_takes_short_period(driver, set, setting),
                    "{driver} {set:?} {setting:?}"
                );
            }
        }
    }

    /// The renderer of the next stream asks for what the settings hold then.
    #[test]
    fn a_stream_opens_its_output_with_the_chosen_period() {
        let shared = Shared::new(Arc::new(|| {}), 4);
        let audio = Audio::new(shared, 0, String::new());
        assert_eq!(audio.period, SoundPeriod::Automatic);
        let audio = audio.sound_period(SoundPeriod::Normal);
        assert_eq!(audio.period, SoundPeriod::Normal);
        #[cfg(any(windows, target_os = "linux"))]
        assert_eq!(short_period(48_000, audio.period), None);
        assert_eq!(short_period(96_000, SoundPeriod::Short), None);
        #[cfg(windows)]
        assert_eq!(short_period(48_000, SoundPeriod::Short), Some(SHORT_PERIOD));
    }

    #[test]
    fn drop_reclaims_leaked_callback_playout_when_cleanup_was_never_called() {
        let shared = Shared::new(Arc::new(|| {}), 4);
        let playout = Arc::new(Mutex::new(Playout::new(
            AudioDecoder::Pcm { channels: 2 },
            5,
            0,
        )));
        let weak = Arc::downgrade(&playout);
        let mut audio = Audio::new(shared, 0, String::new());
        audio.playout = Some(playout.clone());
        audio.callback = Arc::into_raw(playout);
        assert_eq!(
            weak.strong_count(),
            2,
            "playout plus leaked callback reference"
        );

        drop(audio);
        assert_eq!(
            weak.strong_count(),
            0,
            "Drop must release callback Arc::into_raw"
        );
    }

    #[test]
    fn switching_to_direct_releases_the_sdl_callback_first() {
        let shared = Shared::new(Arc::new(|| {}), 4);
        let mut audio = Audio::new(shared, 0, String::new());
        let playout = Arc::new(Mutex::new(Playout::new(
            AudioDecoder::Pcm { channels: 2 },
            5,
            0,
        )));
        audio.callback = Arc::into_raw(playout.clone());
        assert!(audio.switch_to_direct(|audio| {
            assert!(audio.callback.is_null());
            assert_eq!(Arc::strong_count(&playout), 1);
            true
        }));
    }

    /// A stream left its direct output once: every change of the devices tries it again.
    #[cfg(any(windows, target_vendor = "apple"))]
    #[test]
    fn a_device_change_tries_the_direct_output_again() {
        let _guard = crate::sdl::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(windows)]
        let streams = [(8, true), (12, false)];
        #[cfg(target_vendor = "apple")]
        let streams = [(2, false), (8, true), (12, true)];
        for (channels, place) in streams {
            let shared = Shared::new(Arc::new(|| {}), 4);
            let mut audio = Audio::new(shared.clone(), 0, String::new()).placing(place);
            (audio.channels, audio.sample_rate) = (channels, 48_000);
            let playout = Playout::new(AudioDecoder::Pcm { channels }, 5, 0);
            audio.playout = Some(Arc::new(Mutex::new(playout)));
            let mut tried = 0;
            for opened in [false, false, true] {
                shared.audio_devices_changed.fetch_add(1, Ordering::Release);
                audio.reopen_on_hotplug(|_| {
                    tried += 1;
                    opened
                });
            }
            assert_eq!(tried, 3, "{channels} channels");
            audio.reopen_on_hotplug(|_| panic!("nothing changed"));
            #[cfg(target_vendor = "apple")]
            {
                // SDL's own opening tells of a change too.
                audio.sdl_opened_us = Some(now_us());
                shared.audio_devices_changed.fetch_add(1, Ordering::Release);
                audio.reopen_on_hotplug(|_| panic!("SDL has only just opened"));
            }
        }
    }

    /// 7.1.4 on Windows never goes to SDL.
    #[cfg(windows)]
    #[test]
    fn height_channels_stay_wasapis_on_windows() {
        let shared = Shared::new(Arc::new(|| {}), 4);
        let mut audio = Audio::new(shared.clone(), 0, String::new());
        (audio.channels, audio.sample_rate) = (crate::stream::wasapi::CHANNELS, 48_000);
        let playout = Playout::new(AudioDecoder::Pcm { channels: 12 }, 5, 0);
        audio.playout = Some(Arc::new(Mutex::new(playout)));
        shared.audio_devices_changed.fetch_add(1, Ordering::Release);
        audio.reopen_on_hotplug(|_| false);
        assert!(audio.stream.is_null());
    }

    /// Split screen's Control Center picks another output while the stream plays.
    #[test]
    fn a_picked_output_is_taken_once_and_kept_for_the_next_opening() {
        let shared = Shared::new(Arc::new(|| {}), 4);
        let mut audio = Audio::new(shared.clone(), 0, "Speakers".into());
        audio.follow_picked_output();
        assert_eq!(audio.output_device, "Speakers", "nothing was picked");
        *lock(&shared.audio_output_picked) = Some("Headset".into());
        audio.follow_picked_output();
        assert_eq!(audio.output_device, "Headset");
        assert!(lock(&shared.audio_output_picked).is_none(), "taken");
        *lock(&shared.audio_output_picked) = Some(String::new());
        audio.follow_picked_output();
        assert_eq!(audio.output_device, "", "back to the system's default");
    }

    /// A headset can take a while to come back. SDL has no audio here at first, so nothing opens.
    #[test]
    fn back_from_the_background_the_output_is_tried_until_it_opens() {
        let _guard = crate::sdl::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: serialized under `sdl::TEST_LOCK`.
        unsafe { SDL_QuitSubSystem(SDL_INIT_AUDIO) };
        let shared = Shared::new(Arc::new(|| {}), 4);
        // A named output is SDL's on every system.
        let mut audio = Audio::new(shared.clone(), 0, "Headset".into());
        let playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 0);
        (audio.channels, audio.playout) = (2, Some(Arc::new(Mutex::new(playout))));
        audio.let_go = true;
        let no_output = || shared.counters.audio_no_output.load(Ordering::Relaxed);
        let start = 10_000_000;
        let mut tries = 0;
        for at in (0..2_400).map(|ms| start + ms * 1_000) {
            let next = audio.back.map_or(start, |back| back.next_us);
            audio.follow_background(at);
            tries += u32::from(at >= next);
            let back = audio.back.expect("nothing opened");
            assert_eq!(back.tries, tries);
            assert!(audio.is_away() && !audio.has_output());
            assert_eq!(audio.no_output_noted, at >= start + PATIENT_US, "at {at}");
            assert_eq!(no_output(), audio.no_output_noted);
        }
        assert_eq!(tries, 5, "every half second");

        // SAFETY: serialized under `sdl::TEST_LOCK`.
        unsafe {
            let dummy = c"dummy".as_ptr();
            assert!(SDL_SetHintWithPriority(SDL_HINT_AUDIO_DRIVER, dummy, SDL_HINT_OVERRIDE));
            assert!(SDL_InitSubSystem(SDL_INIT_AUDIO));
        }
        audio.follow_background(start + 2_499_999);
        assert!(audio.is_away(), "not before its time");
        audio.follow_background(start + 2_500_000);
        assert!(!audio.is_away() && audio.has_output() && !no_output());
        audio.follow_background(start + 3_000_000);
        assert!(audio.back.is_none());
        drop(audio);
        // SAFETY: serialized under `sdl::TEST_LOCK`; the stream is closed.
        unsafe {
            SDL_QuitSubSystem(SDL_INIT_AUDIO);
            SDL_ResetHint(SDL_HINT_AUDIO_DRIVER);
        }
    }

    /// 7.1.4 made for headphones still plays when the player picks another output, which is SDL's.
    #[test]
    fn height_channels_play_through_sdl_below() {
        let _guard = crate::sdl::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: serialized under `sdl::TEST_LOCK`.
        unsafe {
            SDL_QuitSubSystem(SDL_INIT_AUDIO);
            let dummy = c"dummy".as_ptr();
            assert!(SDL_SetHintWithPriority(SDL_HINT_AUDIO_DRIVER, dummy, SDL_HINT_OVERRIDE));
            assert!(SDL_InitSubSystem(SDL_INIT_AUDIO));
        }
        let mut audio = Audio::new(Shared::new(Arc::new(|| {}), 4), 0, "Speakers".into());
        let playout = Playout::new(AudioDecoder::Pcm { channels: 12 }, 5, 0);
        (audio.channels, audio.playout) = (12, Some(Arc::new(Mutex::new(playout))));
        audio.open_sdl();
        assert!(!audio.stream.is_null() && !audio.no_output_noted);
        // SAFETY: the stream is open; paused, the device takes nothing of what is counted.
        unsafe { SDL_PauseAudioStreamDevice(audio.stream) };
        let mut sink = audio.sink();
        sink.clear();
        sink.put(&[0.0; 240 * 12]);
        assert_eq!(sink.queued(), 240 * 12 * 4, "counted as the playout's own");
        drop(sink);
        drop(audio);
        // SAFETY: serialized under `sdl::TEST_LOCK`; the stream is closed.
        unsafe {
            SDL_QuitSubSystem(SDL_INIT_AUDIO);
            SDL_ResetHint(SDL_HINT_AUDIO_DRIVER);
        }

        let mut frame = [0.0; 12];
        (frame[2], frame[10]) = (0.5, 1.0);
        let back_left = std::f32::consts::FRAC_1_SQRT_2;
        assert_eq!(fold_heights(&frame), [0.0, 0.0, 0.5, 0.0, back_left, 0.0, 0.0, 0.0]);
        assert_eq!(fold_heights(&[-1.0; 12]), [-1.0; 8], "loud above and below");
    }

    /// A headset connected to two devices plays the other one only while nothing here holds it.
    #[test]
    fn muted_in_the_background_the_output_is_let_go_and_comes_back_with_the_window() {
        let _guard = crate::sdl::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: serialized under `sdl::TEST_LOCK`.
        unsafe {
            SDL_QuitSubSystem(SDL_INIT_AUDIO);
            let dummy = c"dummy".as_ptr();
            assert!(SDL_SetHintWithPriority(SDL_HINT_AUDIO_DRIVER, dummy, SDL_HINT_OVERRIDE));
            assert!(SDL_InitSubSystem(SDL_INIT_AUDIO));
        }
        let shared = Shared::new(Arc::new(|| {}), 4);
        // A named output is SDL's on every system.
        let mut audio = Audio::new(shared.clone(), 0, "Headset".into());
        let playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 0);
        (audio.channels, audio.playout) = (2, Some(Arc::new(Mutex::new(playout))));
        audio.open_sdl();
        let packet = vec![0u8; 240 * 2 * 2];
        let external = |audio: &Audio| lock(audio.playout.as_ref().unwrap()).is_external_routed();

        // Another window for a moment: the headset does not start anew.
        shared.output_unused_us.store(1, Ordering::Release);
        audio.follow_background(LET_GO_US);
        audio.play(Some(&packet));
        assert!(!audio.stream.is_null() && !external(&audio));

        audio.follow_background(1 + LET_GO_US);
        audio.play(Some(&packet));
        assert!(audio.stream.is_null() && audio.callback.is_null());
        // A device that comes or goes, or another output picked meanwhile, does not open it.
        shared.audio_devices_changed.fetch_add(1, Ordering::Release);
        *lock(&shared.audio_output_picked) = Some("Speakers".into());
        let late = shared.counters.audio_underruns.load(Ordering::Relaxed);
        for _ in 0..50 {
            audio.play(Some(&packet));
            assert!(audio.stream.is_null());
        }
        assert_eq!(shared.counters.audio_underruns.load(Ordering::Relaxed), late);
        assert_eq!(audio.output_device, "Speakers");

        shared.output_unused_us.store(0, Ordering::Release);
        audio.play(Some(&packet));
        assert!(!audio.stream.is_null() && !external(&audio), "the first packet plays again");
        // Never without an output as far as the player is told.
        assert!(!audio.no_output_noted);
        assert!(!shared.counters.audio_no_output.load(Ordering::Relaxed));
        drop(audio);
        // SAFETY: serialized under `sdl::TEST_LOCK`; the stream is closed.
        unsafe {
            SDL_QuitSubSystem(SDL_INIT_AUDIO);
            SDL_ResetHint(SDL_HINT_AUDIO_DRIVER);
        }
    }

    /// A hung SDL output left behind would hang the next start and the end of the app with it.
    #[test]
    fn an_open_sdl_output_is_never_left_behind() {
        let shared = Shared::new(Arc::new(|| {}), 4);
        let mut audio = Audio::new(shared, 0, String::new());
        assert!(
            !audio.can_be_left_behind(),
            "an output plugged in later opens through SDL"
        );
        audio.stream = std::ptr::NonNull::dangling().as_ptr();
        assert!(!audio.can_be_left_behind());
        // Never a real stream: nothing for the drop to close.
        audio.stream = std::ptr::null_mut();
    }

    #[test]
    fn cleanup_and_drop_are_idempotent() {
        let shared = Shared::new(Arc::new(|| {}), 4);
        let playout = Arc::new(Mutex::new(Playout::new(
            AudioDecoder::Pcm { channels: 2 },
            5,
            0,
        )));
        let weak = Arc::downgrade(&playout);
        let mut audio = Audio::new(shared, 0, String::new());
        audio.playout = Some(playout.clone());
        audio.callback = Arc::into_raw(playout);

        audio.cleanup();
        assert_eq!(weak.strong_count(), 0);
        assert!(audio.callback.is_null());
        assert!(audio.stream.is_null());
        assert!(audio.playout.is_none());

        // Calling cleanup again and then dropping must not double-free.
        audio.cleanup();
        drop(audio);
        assert_eq!(weak.strong_count(), 0);
    }

    #[test]
    fn packed_pcm24_matches_signed_scalar_and_leaves_partial_frames_alone() {
        let bytes: Vec<u8> = (0..256).map(|i| (i * 193) as u8).collect();
        for channels in [1, 2, 6, 8, 12] {
            let mut decoder = AudioDecoder::pcm24(channels);
            for len in 0..=bytes.len() {
                let mut actual = [2.0; 79];
                let frames = (len / (channels * 3)).min(actual.len() / channels);
                assert_eq!(
                    decoder.decode(Some(&bytes[..len]), &mut actual),
                    frames as i32
                );
                for (value, chunk) in actual[..frames * channels]
                    .iter()
                    .zip(bytes.as_chunks::<3>().0)
                {
                    let signed = i32::from_le_bytes([0, chunk[0], chunk[1], chunk[2]]) >> 8;
                    assert_eq!(*value, signed as f32 / 8_388_608.0);
                }
                assert!(actual[frames * channels..].iter().all(|v| *v == 2.0));
            }
        }
    }

    #[test]
    fn hires_pcm24_decodes_signed_samples_and_scales_96khz_playout() {
        let mut decoder = AudioDecoder::pcm24(2);
        // +0.5 (+4194304 = 0x400000 -> [0x00, 0x00, 0x40]) and -1.0 (-8388608 = 0x800000 -> [0x00, 0x00, 0x80])
        let packet = [0x00, 0x00, 0x40, 0x00, 0x00, 0x80];
        let mut out = [0.0f32; 4];
        assert_eq!(decoder.decode(Some(&packet), &mut out), 1);
        assert!((out[0] - 0.5).abs() < 1e-6, "got {}", out[0]);
        assert!((out[1] - (-1.0)).abs() < 1e-6, "got {}", out[1]);

        // Stereo 24-bit v2 Hi-Res PCM carries 192 frames/packet (1152 bytes, Traverse IPv6 1280 MTU).
        let mut playout = Playout::with_sample_rate(AudioDecoder::pcm24(2), 96_000, 192, 0);
        let wire_pkt = vec![0u8; 192 * 2 * 3];
        let fed = playout.packet(Some(&wire_pkt), 0, 0);
        // 10 ms lead at 96 kHz = 960 frames, plus 192 decoded frames = 1152 frames.
        assert_eq!(
            fed,
            Fed::Play {
                lead: 960,
                underrun: false
            }
        );
        assert_eq!(playout.pcm().len(), (960 + 192) * 2);
    }

    #[test]
    fn pcm24_lost_packet_micro_fades_instead_of_hard_zero_step() {
        let mut decoder = AudioDecoder::pcm24(2);
        let pkt = [0x00, 0x00, 0x40, 0x00, 0x00, 0xC0]; // +0.5, -0.5
        let mut decoded = [0.0f32; 2];
        assert_eq!(decoder.decode(Some(&pkt), &mut decoded), 1);
        let mut concealed = [1.0f32; 40]; // 20 stereo frames
        assert_eq!(decoder.decode(None, &mut concealed), 20);
        assert!(concealed[0] > 0.4 && concealed[0] < 0.5, "L start {}", concealed[0]);
        assert!(concealed[1] < -0.4 && concealed[1] > -0.5, "R start {}", concealed[1]);
        assert!(concealed[30] > 0.0 && concealed[30] < concealed[0]);
        assert_eq!(concealed[32], 0.0);
        assert_eq!(concealed[33], 0.0);
    }

    #[test]
    fn hires_714_wasapi_resampler_converts_all_hires_rates_to_48khz() {
        for (src_rate, packet_frames) in [(44_100u32, 220usize), (88_200, 220), (96_000, 200)] {
            let channels = 12usize;
            let decoder = AudioDecoder::pcm24(channels).with_target_rate(src_rate, WASAPI_RATE);
            let scaled = scaled_frame_samples(src_rate, WASAPI_RATE, packet_frames);
            let mut playout = Playout::with_sample_rate(decoder, WASAPI_RATE, scaled, 0);

            // Feed 10 packets of a +0.5 constant ramp (each channel constant +0.5 -> [0x00, 0x00, 0x40])
            // and verify WASAPI receives valid 48 kHz frames at expected scaled rate without clipping.
            let mut pkt = Vec::with_capacity(packet_frames * channels * 3);
            for _ in 0..packet_frames * channels {
                pkt.extend_from_slice(&[0x00, 0x00, 0x40]);
            }
            let mut total_out_frames = 0usize;
            for i in 0..10u64 {
                let fed = playout.packet(Some(&pkt), if i == 0 { 0 } else { 480 }, i * 2_000);
                let lead = match fed {
                    Fed::Play { lead, .. } => lead,
                    other => panic!("{src_rate} Hz packet {i} unexpected status: {other:?}"),
                };
                let pcm = &playout.pcm()[lead * channels..];
                assert!(!pcm.is_empty());
                assert!(pcm.iter().all(|&s| (s - 0.5).abs() < 1e-4));
                total_out_frames += pcm.len() / channels;
            }
            let expected = (10 * packet_frames) * WASAPI_RATE as usize / src_rate as usize;
            assert!(
                total_out_frames.abs_diff(expected) <= 2,
                "{src_rate} Hz resampled {total_out_frames} vs expected ~{expected}"
            );
        }
    }

    #[test]
    fn resampler_phase_stays_clamped_after_output_truncation() {
        let mut decoder = AudioDecoder::Pcm { channels: 1 }.with_target_rate(96_000, 48_000);
        // 100 s16le frames at +0.5 (16384 = 0x4000), fed into a 10-frame buffer to force early truncation.
        let pkt: Vec<u8> = std::iter::repeat_n([0x00u8, 0x40], 100).flatten().collect();
        let mut tiny_out = [0.0f32; 10];
        assert_eq!(decoder.decode(Some(&pkt), &mut tiny_out), 10);
        if let AudioDecoder::Resample { phase, .. } = &decoder {
            assert!(
                *phase >= -1.0,
                "phase must never fall below -1.0, got {phase}"
            );
        }
        // Next packet steps from 0.25 to 0.75: if phase were < -1.0, interpolation would extrapolate
        // well outside [0.25, 0.75].
        let next_pkt: Vec<u8> = (0..100)
            .flat_map(|i| {
                let sample = if i == 0 { 8192i16 } else { 24576i16 };
                sample.to_le_bytes()
            })
            .collect();
        let mut full_out = [0.0f32; 128];
        let frames = decoder.decode(Some(&next_pkt), &mut full_out) as usize;
        assert!(frames > 0);
        assert!(
            full_out[..frames]
                .iter()
                .all(|&s| (0.24..=0.76).contains(&s)),
            "truncated resampler phase extrapolated out of bounds: {:?}",
            &full_out[..frames.min(8)]
        );
    }

    #[test]
    fn sdl_device_summary_reports_channel_map_and_flags_surround_downmix() {
        let exact = describe_sdl_audio_device("pipewire", 8, 48_000, 8, 48_000, 256, None);
        assert!(exact.contains("SDL pipewire, stream 8 ch 48000 Hz -> device 8 ch 48000 Hz"));
        assert!(exact.contains("channel map default"));
        assert!(!exact.contains("downmixing"));

        let mapped = describe_sdl_audio_device(
            "pipewire",
            8,
            48_000,
            8,
            48_000,
            512,
            Some(&[0, 1, 2, 3, 4, 5, 6, 7]),
        );
        assert!(mapped.contains("channel map [0, 1, 2, 3, 4, 5, 6, 7]"));
        assert!(!mapped.contains("downmixing"));

        let downmixed = describe_sdl_audio_device("pipewire", 8, 48_000, 2, 48_000, 256, None);
        assert!(downmixed.contains("downmixing"));
    }

    #[test]
    fn only_surround_on_an_output_known_to_be_stereo_is_said() {
        // PipeWire opens what it is asked for; the sink's own channels tell.
        assert!(mixed_to_stereo("pipewire", 6, 2, 6));
        assert!(mixed_to_stereo("pulseaudio", 8, 1, 8));
        assert!(!mixed_to_stereo("pipewire", 6, 6, 6));
        assert!(!mixed_to_stereo("pipewire", 8, 6, 8), "7.1 on 5.1");
        assert!(!mixed_to_stereo("pipewire", 2, 2, 2));
        assert!(!mixed_to_stereo("pipewire", 6, 0, 6), "no such device");
        // Windows opens the device's own layout, ALSA what the device took.
        assert!(mixed_to_stereo("wasapi", 6, 2, 2));
        assert!(!mixed_to_stereo("alsa", 6, 2, 6));
        #[cfg(target_vendor = "apple")]
        assert_eq!(
            mixed_to_stereo("coreaudio", 6, 2, 6),
            cfg!(target_os = "macos"),
            "iOS has no channel count before it opens"
        );
    }

    #[test]
    fn surround_51_and_71_pcm_preserve_channel_isolation_through_playout() {
        for (channels, frame_samples) in [(6usize, 96usize), (8usize, 48usize)] {
            for active_ch in 0..channels {
                let mut playout = Playout::with_sample_rate(
                    AudioDecoder::Pcm { channels },
                    48_000,
                    frame_samples,
                    0,
                );
                let mut wire = Vec::with_capacity(frame_samples * channels * 2);
                for _ in 0..frame_samples {
                    for ch in 0..channels {
                        let sample: i16 = if ch == active_ch { 16384 } else { 0 };
                        wire.extend_from_slice(&sample.to_le_bytes());
                    }
                }
                let Fed::Play { lead, .. } = playout.packet(Some(&wire), 0, 0) else {
                    panic!("expected Play for {channels}ch channel {active_ch}");
                };
                let active_pcm = &playout.pcm()[lead * channels..];
                assert_eq!(active_pcm.len(), frame_samples * channels);
                for frame in active_pcm.chunks_exact(channels) {
                    for (ch, &sample) in frame.iter().enumerate() {
                        if ch == active_ch {
                            assert!(
                                (sample - 0.5).abs() < 1e-4,
                                "{channels}ch ch {ch}: {sample}"
                            );
                        } else {
                            assert_eq!(sample, 0.0, "{channels}ch crosstalk into ch {ch}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_subwoofer_tone_comes_out_of_the_hosts_opus_on_its_own_channel() {
        use std::ffi::{c_int, c_uchar};
        unsafe extern "C" {
            fn opus_multistream_encoder_create(
                rate: c_int,
                channels: c_int,
                streams: c_int,
                coupled: c_int,
                mapping: *const c_uchar,
                application: c_int,
                error: *mut c_int,
            ) -> *mut c_void;
            fn opus_multistream_encoder_ctl(encoder: *mut c_void, request: c_int, ...) -> c_int;
            fn opus_multistream_encode_float(
                encoder: *mut c_void,
                pcm: *const f32,
                frame_size: c_int,
                data: *mut c_uchar,
                max: c_int,
            ) -> c_int;
            fn opus_multistream_encoder_destroy(encoder: *mut c_void);
        }
        const LOW_DELAY: c_int = 2051;
        const SET_BITRATE: c_int = 4002;
        const TONES: [f64; 8] = [400.0, 500.0, 600.0, 40.0, 700.0, 800.0, 900.0, 1000.0];
        // The layouts and bitrates of `butterpollo_media_policy::audio::OpusLayout`.
        for (channels, streams, coupled, mapping, bitrate) in [
            (6usize, 4, 2, &[0u8, 1, 4, 5, 2, 3][..], 256_000),
            (6, 6, 0, &[0, 1, 4, 5, 2, 3], 1_536_000),
            (8, 5, 3, &[0, 1, 6, 7, 2, 3, 4, 5], 450_000),
            (8, 8, 0, &[0, 1, 6, 7, 2, 3, 4, 5], 2_048_000),
        ] {
            const FRAMES: usize = 240;
            let decoder =
                media::OpusDecoder::new(channels as u8, streams as u8, coupled as u8, mapping)
                    .unwrap();
            let mut playout =
                Playout::with_sample_rate(AudioDecoder::Opus(decoder), 48_000, FRAMES, 0);
            let mut heard = vec![];
            // SAFETY: `mapping` has an entry per channel, the buffers hold what is passed, and the
            // encoder is destroyed once after its last use.
            unsafe {
                let mut error = 0;
                let encoder = opus_multistream_encoder_create(
                    48_000,
                    channels as c_int,
                    streams,
                    coupled,
                    mapping.as_ptr(),
                    LOW_DELAY,
                    &mut error,
                );
                assert_eq!(error, 0);
                opus_multistream_encoder_ctl(encoder, SET_BITRATE, bitrate as c_int);
                for packet in 0..220 {
                    let pcm: Vec<f32> = (0..FRAMES * channels)
                        .map(|i| {
                            let at = (packet * FRAMES + i / channels) as f64 / 48_000.0;
                            let phase = std::f64::consts::TAU * TONES[i % channels] * at;
                            (0.1 * phase.sin()) as f32
                        })
                        .collect();
                    let mut data = [0u8; 4000];
                    let length = opus_multistream_encode_float(
                        encoder,
                        pcm.as_ptr(),
                        FRAMES as c_int,
                        data.as_mut_ptr(),
                        data.len() as c_int,
                    );
                    assert!(length > 0);
                    // On time and in order: a packet's worth queued ahead of each.
                    let Fed::Play { lead, .. } = playout.packet(
                        Some(&data[..length as usize]),
                        FRAMES,
                        packet as u64 * 5_000,
                    ) else {
                        panic!("packet {packet} was not played");
                    };
                    if packet >= 20 {
                        heard.extend_from_slice(&playout.pcm()[lead * channels..]);
                    }
                }
                opus_multistream_encoder_destroy(encoder);
            }
            let frames = heard.len() / channels;
            assert_eq!(frames, 48_000, "one second");
            for output in 0..channels {
                let (mut re, mut im) = (0.0, 0.0);
                for (at, frame) in heard.chunks_exact(channels).enumerate() {
                    let phase = std::f64::consts::TAU * 40.0 * at as f64 / 48_000.0;
                    re += f64::from(frame[output]) * phase.cos();
                    im += f64::from(frame[output]) * phase.sin();
                }
                let gain = 2.0 * re.hypot(im) / frames as f64 / 0.1;
                let wanted = if output == 3 { 1.0 } else { 0.0 };
                assert!(
                    (gain - wanted).abs() < 0.03,
                    "{channels} channels, {streams} streams: 40 Hz on {output} is {gain}"
                );
            }
        }
    }

    #[test]
    fn surround_51_and_71_preserve_channel_isolation_through_sdl_postmix() {
        use std::sync::Condvar;
        use std::time::{Duration, Instant};

        let _guard = crate::sdl::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        struct SdlAudioGuard;
        impl Drop for SdlAudioGuard {
            fn drop(&mut self) {
                // SAFETY: serialized under `sdl::TEST_LOCK`.
                unsafe {
                    SDL_QuitSubSystem(SDL_INIT_AUDIO);
                    SDL_ResetHint(SDL_HINT_AUDIO_DRIVER);
                }
            }
        }

        struct PostmixStreamGuard {
            stream: *mut SDL_AudioStream,
            devid: SDL_AudioDeviceID,
        }
        impl Drop for PostmixStreamGuard {
            fn drop(&mut self) {
                // SAFETY: clears postmix callback and destroys stream (stopping device thread)
                // before `capture` drops, even if an assertion unwinds.
                unsafe {
                    if self.devid.0 != 0 {
                        let _ = SDL_SetAudioPostmixCallback(self.devid, None, std::ptr::null_mut());
                    }
                    if !self.stream.is_null() {
                        SDL_DestroyAudioStream(self.stream);
                    }
                }
            }
        }

        struct Capture {
            channels: usize,
            peaks: Vec<f32>,
            saw_signal: bool,
        }

        unsafe extern "C" fn postmix(
            userdata: *mut c_void,
            spec: *const SDL_AudioSpec,
            buffer: *mut f32,
            buflen: i32,
        ) {
            if userdata.is_null() || spec.is_null() || buffer.is_null() || buflen <= 0 {
                return;
            }
            // SAFETY: userdata points to the live `(Mutex<Capture>, Condvar)` until `PostmixStreamGuard` drops.
            let pair = unsafe { &*(userdata as *const (Mutex<Capture>, Condvar)) };
            let spec = unsafe { &*spec };
            let count = (buflen as usize) / std::mem::size_of::<f32>();
            let samples = unsafe { std::slice::from_raw_parts(buffer, count) };
            let ch_count = spec.channels.max(0) as usize;
            let mut state = pair.0.lock().unwrap_or_else(|e| e.into_inner());
            if state.channels == 0 {
                state.channels = ch_count;
                state.peaks.resize(ch_count, 0.0);
            }
            if ch_count == state.channels && ch_count > 0 {
                for frame in samples.chunks_exact(ch_count) {
                    for (ch, &s) in frame.iter().enumerate() {
                        let a = s.abs();
                        if a > state.peaks[ch] {
                            state.peaks[ch] = a;
                        }
                        if a > 0.25 {
                            state.saw_signal = true;
                        }
                    }
                }
            }
            if state.saw_signal {
                pair.1.notify_all();
            }
        }

        // SAFETY: serialized under `sdl::TEST_LOCK` with override priority so an ambient
        // `SDL_AUDIO_DRIVER=dummy` environment variable never fails `SDL_SetHint`.
        unsafe {
            SDL_QuitSubSystem(SDL_INIT_AUDIO);
            assert!(SDL_SetHintWithPriority(
                SDL_HINT_AUDIO_DRIVER,
                c"dummy".as_ptr(),
                SDL_HINT_OVERRIDE,
            ));
            assert!(SDL_InitSubSystem(SDL_INIT_AUDIO));
            let drv = SDL_GetCurrentAudioDriver();
            assert!(!drv.is_null());
            assert_eq!(
                std::ffi::CStr::from_ptr(drv).to_str().unwrap_or(""),
                "dummy"
            );
        }
        let _sdl_guard = SdlAudioGuard;

        for (channels, frame_samples) in [(6usize, 96usize), (8usize, 48usize)] {
            for active_ch in 0..channels {
                let mut playout = Playout::with_sample_rate(
                    AudioDecoder::Pcm { channels },
                    48_000,
                    frame_samples,
                    0,
                );
                let mut wire = Vec::with_capacity(frame_samples * channels * 2);
                for _ in 0..frame_samples {
                    for ch in 0..channels {
                        let sample: i16 = if ch == active_ch { 16384 } else { 0 };
                        wire.extend_from_slice(&sample.to_le_bytes());
                    }
                }
                let Fed::Play { lead, .. } = playout.packet(Some(&wire), 0, 0) else {
                    panic!("expected Play for {channels}ch channel {active_ch}");
                };
                let active_pcm = playout.pcm()[lead * channels..].to_vec();

                let spec = SDL_AudioSpec {
                    format: SDL_AUDIO_F32,
                    channels: channels as i32,
                    freq: 48_000,
                };
                // Declared strictly BEFORE `stream_guard` so `stream_guard` always drops first.
                let capture = Box::new((
                    Mutex::new(Capture {
                        channels: 0,
                        peaks: Vec::new(),
                        saw_signal: false,
                    }),
                    Condvar::new(),
                ));
                let capture_ptr = (&*capture as *const (Mutex<Capture>, Condvar)) as *mut c_void;

                // SAFETY: SDL audio initialized on dummy driver; `stream_guard` clears postmix
                // and stops the audio thread before `capture` drops even on unwind.
                let raw_stream = unsafe {
                    SDL_OpenAudioDeviceStream(
                        SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK,
                        &spec,
                        None,
                        std::ptr::null_mut(),
                    )
                };
                assert!(
                    !raw_stream.is_null(),
                    "failed to open {channels}ch SDL stream"
                );
                let devid = unsafe { SDL_GetAudioStreamDevice(raw_stream) };
                let stream_guard = PostmixStreamGuard {
                    stream: raw_stream,
                    devid,
                };
                unsafe {
                    assert!(SDL_SetAudioPostmixCallback(
                        stream_guard.devid,
                        Some(postmix),
                        capture_ptr
                    ));
                    // Push ~60 ms of PCM so the dummy audio thread mixes multiple device callbacks.
                    let repeat = (48_000 / 16) / frame_samples + 1;
                    let byte_len = std::mem::size_of_val(active_pcm.as_slice()) as i32;
                    for _ in 0..repeat {
                        assert!(SDL_PutAudioStreamData(
                            stream_guard.stream,
                            active_pcm.as_ptr().cast(),
                            byte_len
                        ));
                    }
                    assert!(SDL_ResumeAudioStreamDevice(stream_guard.stream));
                }

                let deadline = Instant::now() + Duration::from_secs(2);
                let mut state = capture.0.lock().unwrap_or_else(|e| e.into_inner());
                while !state.saw_signal {
                    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    let (guard, timeout) = capture
                        .1
                        .wait_timeout(state, rem)
                        .unwrap_or_else(|e| e.into_inner());
                    state = guard;
                    if timeout.timed_out() {
                        break;
                    }
                }
                let result_channels = state.channels;
                let peaks = state.peaks.clone();
                let saw_signal = state.saw_signal;
                drop(state);
                drop(stream_guard);

                assert!(
                    saw_signal,
                    "{channels}ch ch {active_ch}: postmix saw no audio"
                );
                assert_eq!(
                    result_channels, channels,
                    "{channels}ch ch {active_ch}: SDL postmix downmixed to {result_channels}ch"
                );
                assert!(
                    (peaks[active_ch] - 0.5).abs() < 0.02,
                    "{channels}ch ch {active_ch}: expected ~0.5 peak, got {:?}",
                    peaks
                );
                for (ch, &peak) in peaks.iter().enumerate() {
                    if ch != active_ch {
                        assert!(
                            peak < 1e-4,
                            "{channels}ch ch {active_ch}: crosstalk into ch {ch}: {:?}",
                            peaks
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn controller_headphones_guard_only_routes_48khz_streams() {
        assert!(supports_controller_headphones(48_000));
        for rate in [44_100, 88_200, 96_000, 176_400, 192_000] {
            assert!(
                !supports_controller_headphones(rate),
                "{rate} Hz Hi-Res PCM must bypass 48 kHz DualSense USB headphones"
            );
        }
    }

    #[test]
    fn unplugging_controller_headphones_primes_the_first_speaker_packet() {
        let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
        let mut audio = Audio::new(Shared::new(Arc::new(|| {}), 4), 0, String::new());
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_F32,
            channels: 2,
            freq: 48_000,
        };
        // SAFETY: both specs live through the call. Audio owns the unbound
        // stream, so no callback drains the queue between the two packets.
        audio.stream = unsafe { SDL_CreateAudioStream(&spec, &spec) };
        assert!(!audio.stream.is_null(), "{}", crate::sdl::error());
        let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 480);
        playout.set_floor_us(120_000);
        playout.set_external_routed(true);
        let playout = Arc::new(Mutex::new(playout));
        // The pad is still registered but the jack is now empty.
        audio.controller_sinks.push(Arc::default());
        let packet = [1u8; 240 * 2 * 2];
        for count in 1..=2 {
            audio.play_locked(Some(&packet), &playout);
            // 120 ms + half a packet + one device period, less the first packet.
            assert_eq!(audio.sink().queued() / 8, 6120 + count * 240);
        }
    }

    #[test]
    fn external_route_transitions_clear_once_on_entry_and_stop_only_on_exit() {
        let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 480);
        let pkt: Vec<u8> = (0..480).flat_map(|_| 8192i16.to_le_bytes()).collect();
        assert!(matches!(
            playout.packet(Some(&pkt), 0, 0),
            Fed::Play { lead: 480, .. }
        ));

        // false -> true: clears main sink once, marks playout externally routed without stopping.
        let mut clears = 0usize;
        apply_external_route_transition(&mut playout, true, || clears += 1);
        assert_eq!(clears, 1);
        assert!(playout.is_external_routed());

        // true -> true across steady packets and lost packets: never clears main sink again.
        for _ in 0..5 {
            assert_eq!(
                playout.packet(None, 0, 0),
                Fed::Play {
                    lead: 0,
                    underrun: false,
                }
            );
            apply_external_route_transition(&mut playout, true, || clears += 1);
        }
        assert_eq!(
            clears, 1,
            "steady external routing must not clear sink per packet"
        );
        assert!(playout.is_external_routed());
        assert!(playout.starve(480, 0).is_empty());

        // true -> false: stops playout once so main sink restarts with fresh silence lead.
        apply_external_route_transition(&mut playout, false, || clears += 1);
        assert_eq!(clears, 1);
        assert!(!playout.is_external_routed());
        assert_eq!(
            playout.packet(Some(&pkt), 0, 0),
            Fed::Play {
                lead: 480,
                underrun: false,
            }
        );
    }

    #[test]
    fn effective_stream_gain_clamps_mutes_and_handles_non_finite() {
        assert_eq!(effective_stream_gain(1.0_f32.to_bits(), false), 1.0);
        assert_eq!(effective_stream_gain(0.5_f32.to_bits(), false), 0.5);
        assert_eq!(effective_stream_gain(0.0_f32.to_bits(), false), 0.0);
        assert_eq!(effective_stream_gain(2.5_f32.to_bits(), false), 1.0);
        assert_eq!(effective_stream_gain((-0.4_f32).to_bits(), false), 0.0);
        assert_eq!(effective_stream_gain(f32::NAN.to_bits(), false), 1.0);
        assert_eq!(effective_stream_gain(f32::INFINITY.to_bits(), false), 1.0);
        // Mute overrides any stored gain cleanly.
        assert_eq!(effective_stream_gain(1.0_f32.to_bits(), true), 0.0);
        assert_eq!(effective_stream_gain(0.75_f32.to_bits(), true), 0.0);

        let mut dst = Vec::new();
        scale_pcm_into(&[0.5, -0.5, 1.0], 0.5, &mut dst);
        assert_eq!(dst, [0.25, -0.25, 0.5]);
        scale_pcm_into(&[0.5, -0.5, 1.0], 0.0, &mut dst);
        assert_eq!(dst, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn audio_haptics_downmix_silences_when_muted_and_scales_with_local_gain() {
        let pcm = [0.8f32, 0.4, -0.6, -0.2];
        let mut out = [999i16; 4];

        // Muted (local_gain <= 0.0) writes 0 frames so audio_haptics_ring is skipped.
        assert_eq!(downmix_haptics_mono(&pcm, 2, 0.0, &mut out), 0);
        assert_eq!(downmix_haptics_mono(&pcm, 2, -0.5, &mut out), 0);

        // Unity gain writes full stereo downmix: (0.8+0.4)/2 = 0.6, (-0.6-0.2)/2 = -0.4.
        let n_unity = downmix_haptics_mono(&pcm, 2, 1.0, &mut out);
        assert_eq!(n_unity, 2);
        assert!((i32::from(out[0]) - (0.6 * 32767.0) as i32).abs() <= 1);
        assert!((i32::from(out[1]) - (-0.4 * 32767.0) as i32).abs() <= 1);

        // Half gain scales haptics amplitude cleanly by 0.5.
        let n_half = downmix_haptics_mono(&pcm, 2, 0.5, &mut out);
        assert_eq!(n_half, 2);
        assert!((i32::from(out[0]) - (0.3 * 32767.0) as i32).abs() <= 1);
        assert!((i32::from(out[1]) - (-0.2 * 32767.0) as i32).abs() <= 1);
    }

    #[test]
    fn headphone_pcm_scratch_reuses_reserved_allocation_across_packets() {
        let mut scratch = Vec::with_capacity(HEADPHONE_SCRATCH_MIN_FRAMES * 2);
        let initial_ptr = scratch.as_ptr();
        let initial_cap = scratch.capacity();

        let packet = vec![0.5f32; 480];
        for gain in [0.5f32, 0.25, 0.0, 0.8] {
            scale_pcm_into(&packet, gain, &mut scratch);
            assert_eq!(scratch.len(), packet.len());
            assert_eq!(
                scratch.as_ptr(),
                initial_ptr,
                "reusable headphone scratch must not reallocate under audio/playout locks"
            );
            assert_eq!(scratch.capacity(), initial_cap);
        }
    }
}
