//! Synthesized launcher UI soundscape and subtle SDL3 gamepad micro-rumble.
//!
//! Plays lightweight procedurally synthesized tactile cues (`nightjar_policy::ui_feedback_contract`)
//! over a lazily-opened SDL3 playback audio stream and triggers brief gamepad motor ticks when a
//! controller is actively navigating the launcher.
//!
//! Hard stream-mute contract: whenever a stream is active (`stream_active == true`) or
//! [`UiFeedbackPlayer::suspend_for_stream`] is called, the SDL audio stream is destroyed immediately
//! and all sounds and menu haptics stay strictly silent so the audio device and gamepad motors
//! belong exclusively to the running game.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use nightjar_policy::ui_feedback_contract::{Feedback, Haptic, Sound};
use sdl3_sys::everything::*;

const SAMPLE_RATE: f32 = 48_000.0;
const SAMPLE_RATE_HZ: i32 = 48_000;
/// Cap queued UI audio to ~100 ms so rapid D-pad navigation stays snappy without lagging behind.
const MAX_QUEUED_BYTES: i32 = 4800 * 4;
/// Wait before retrying audio device init after a transient open failure (e.g. device sleep/switch).
const AUDIO_RETRY_COOLDOWN: Duration = Duration::from_secs(5);

/// Pre-synthesized mono `f32` PCM waveforms for each [`Sound`] cue plus lazy SDL3 audio stream.
pub(crate) struct UiFeedbackPlayer {
    stream: *mut SDL_AudioStream,
    audio_retry_after: Option<Instant>,
    tick: Vec<f32>,
    select: Vec<f32>,
    back: Vec<f32>,
    toggle: Vec<f32>,
    snap: Vec<f32>,
    reject: Vec<f32>,
    launch: Vec<f32>,
}

impl Default for UiFeedbackPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for UiFeedbackPlayer {
    fn drop(&mut self) {
        self.suspend_for_stream();
    }
}

impl UiFeedbackPlayer {
    /// Pre-synthesizes all 7 launcher cues in memory (no disk I/O, no audio device opened yet).
    pub(crate) fn new() -> Self {
        Self {
            stream: std::ptr::null_mut(),
            audio_retry_after: None,
            tick: synthesize(Sound::Tick),
            select: synthesize(Sound::Select),
            back: synthesize(Sound::Back),
            toggle: synthesize(Sound::Toggle),
            snap: synthesize(Sound::Snap),
            reject: synthesize(Sound::Reject),
            launch: synthesize(Sound::Launch),
        }
    }

    /// Destroys the SDL audio stream immediately so the playback device is never held during a
    /// stream or after `SDL_Quit()`.
    pub(crate) fn suspend_for_stream(&mut self) {
        if !self.stream.is_null() {
            // SAFETY: check that SDL's audio subsystem is still initialized before destroying
            // `self.stream` so Drop running after `SDL_Quit()` never causes a UAF.
            unsafe {
                if SDL_WasInit(SDL_INIT_AUDIO) != 0 {
                    SDL_DestroyAudioStream(self.stream);
                }
            }
            self.stream = std::ptr::null_mut();
        }
    }

    /// Clears any transient audio-open retry cooldown after a stream ends or the app returns
    /// to the foreground so launcher feedback can reopen immediately on the next UI action.
    pub(crate) fn resume_after_stream(&mut self) {
        self.audio_retry_after = None;
    }

    /// Plays a frame's drained feedback batch. Strictly no-op and releases audio when
    /// `stream_active`; also releases the audio stream immediately when `!sounds_enabled`.
    pub(crate) fn play_batch(
        &mut self,
        items: &[Feedback],
        stream_active: bool,
        sounds_enabled: bool,
        gamepad_rumble_allowed: bool,
    ) {
        if stream_active {
            self.suspend_for_stream();
            return;
        }
        if !sounds_enabled {
            self.suspend_for_stream();
        }
        if items.is_empty() {
            return;
        }
        // When multiple events fire in one frame (e.g. focus + confirm), play the strongest cue.
        let best_sound = if sounds_enabled {
            items.iter().rev().find_map(|f| f.sound)
        } else {
            None
        };
        let best_haptic = items.iter().filter_map(|f| f.haptic).max();

        if let Some(sound) = best_sound {
            self.play_sound(sound);
        }
        if gamepad_rumble_allowed && let Some(haptic) = best_haptic {
            pulse_connected_gamepads(haptic);
        }
    }

    fn waveform(&self, sound: Sound) -> &[f32] {
        match sound {
            Sound::Tick => &self.tick,
            Sound::Select => &self.select,
            Sound::Back => &self.back,
            Sound::Toggle => &self.toggle,
            Sound::Snap => &self.snap,
            Sound::Reject => &self.reject,
            Sound::Launch => &self.launch,
        }
    }

    fn should_skip_open(&self, now: Instant) -> bool {
        self.audio_retry_after.is_some_and(|until| now < until)
    }

    fn note_open_failed(&mut self, now: Instant) {
        self.audio_retry_after = Some(now + AUDIO_RETRY_COOLDOWN);
    }

    fn ensure_stream(&mut self) -> *mut SDL_AudioStream {
        if !self.stream.is_null() {
            return self.stream;
        }
        let now = Instant::now();
        if self.should_skip_open(now) {
            return std::ptr::null_mut();
        }
        // SAFETY: querying / lazily initializing SDL audio subsystem on the main thread (macOS/iOS
        // defer audio init until needed so launching never grabs audio sessions prematurely).
        unsafe {
            if SDL_WasInit(SDL_INIT_AUDIO) == 0 && !SDL_InitSubSystem(SDL_INIT_AUDIO) {
                self.note_open_failed(now);
                return std::ptr::null_mut();
            }
        }
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_F32,
            channels: 1,
            freq: SAMPLE_RATE_HZ,
        };
        // SAFETY: valid spec pointer; opens default playback device with push-only stream (no callback).
        let stream = unsafe {
            SDL_OpenAudioDeviceStream(
                SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK,
                &spec,
                None,
                std::ptr::null_mut(),
            )
        };
        if stream.is_null() {
            self.note_open_failed(now);
            return std::ptr::null_mut();
        }
        self.audio_retry_after = None;
        // SAFETY: `stream` is live.
        unsafe {
            SDL_ResumeAudioStreamDevice(stream);
        }
        self.stream = stream;
        stream
    }

    fn play_sound(&mut self, sound: Sound) {
        let stream = self.ensure_stream();
        if stream.is_null() {
            return;
        }
        let pcm = self.waveform(sound);
        let byte_len = std::mem::size_of_val(pcm) as i32;
        // SAFETY: `stream` is a live SDL3 audio stream owned by `self` on the main thread.
        unsafe {
            if SDL_GetAudioStreamQueued(stream) > MAX_QUEUED_BYTES {
                SDL_ClearAudioStream(stream);
            }
            SDL_PutAudioStreamData(stream, pcm.as_ptr().cast(), byte_len);
        }
    }
}

/// Maps each contract haptic strength to a crisp, subtle `(low_freq, high_freq, duration_ms)` pulse.
pub(crate) fn rumble_params(haptic: Haptic) -> (u16, u16, u32) {
    match haptic {
        Haptic::Tick => (0, 6_400, 14),
        Haptic::Click => (4_200, 11_500, 20),
        Haptic::Press => (8_500, 15_500, 28),
        Haptic::Double => (12_000, 18_000, 34),
        Haptic::Rise => (14_500, 22_000, 48),
    }
}

fn pulse_connected_gamepads(haptic: Haptic) {
    // SAFETY: querying SDL subsystem state and currently-opened gamepads on the main thread.
    unsafe {
        if SDL_WasInit(SDL_INIT_GAMEPAD) == 0 {
            return;
        }
        let mut count: i32 = 0;
        let ids = SDL_GetGamepads(&mut count);
        if ids.is_null() || count <= 0 {
            if !ids.is_null() {
                SDL_free(ids.cast());
            }
            return;
        }
        let (low, high, ms) = rumble_params(haptic);
        let slice = std::slice::from_raw_parts(ids, count as usize);
        for &id in slice {
            let pad = SDL_GetGamepadFromID(id);
            if !pad.is_null() {
                SDL_RumbleGamepad(pad, low, high, ms);
            }
        }
        SDL_free(ids.cast());
    }
}

/// Smooth percussive envelope with fast click-free attack and exponential decay.
fn env(t: f32, attack: f32, decay: f32) -> f32 {
    let a = if t < attack {
        0.5 - 0.5 * (std::f32::consts::PI * (t / attack)).cos()
    } else {
        1.0
    };
    a * (-t / decay).exp()
}

/// Synthesizes a clean, warm, tactile mono 48 kHz `f32` PCM cue (bounded peak <= 0.35).
pub(crate) fn synthesize(sound: Sound) -> Vec<f32> {
    match sound {
        // Subtle soft glass tick (22 ms) for focus movement.
        Sound::Tick => {
            let n = (SAMPLE_RATE * 0.022) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f32 / SAMPLE_RATE;
                    let f = 760.0 + 180.0 * (-t * 110.0).exp();
                    let s = (TAU * f * t).sin() + 0.22 * (TAU * (f * 2.0) * t).sin();
                    (0.14 * s * env(t, 0.0015, 0.0055)).clamp(-0.35, 0.35)
                })
                .collect()
        }
        // Crisp rising harmonic confirm click (48 ms).
        Sound::Select => {
            let n = (SAMPLE_RATE * 0.048) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f32 / SAMPLE_RATE;
                    let f1 = 523.25 + 135.0 * (1.0 - (-t * 70.0).exp());
                    let s = 0.72 * (TAU * f1 * t).sin() + 0.28 * (TAU * 1046.5 * t).sin();
                    (0.22 * s * env(t, 0.002, 0.014)).clamp(-0.35, 0.35)
                })
                .collect()
        }
        // Gentle descending wood/glass back chime (46 ms).
        Sound::Back => {
            let n = (SAMPLE_RATE * 0.046) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f32 / SAMPLE_RATE;
                    let f = 490.0 - 130.0 * (1.0 - (-t * 65.0).exp());
                    let s = (TAU * f * t).sin() + 0.18 * (TAU * (f * 1.5) * t).sin();
                    (0.19 * s * env(t, 0.002, 0.013)).clamp(-0.35, 0.35)
                })
                .collect()
        }
        // Tactile switch snap-chime (38 ms).
        Sound::Toggle => {
            let n = (SAMPLE_RATE * 0.038) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f32 / SAMPLE_RATE;
                    let s = 0.65 * (TAU * 660.0 * t).sin() + 0.35 * (TAU * 990.0 * t).sin();
                    (0.20 * s * env(t, 0.0015, 0.011)).clamp(-0.35, 0.35)
                })
                .collect()
        }
        // Tight detent snap (18 ms).
        Sound::Snap => {
            let n = (SAMPLE_RATE * 0.018) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f32 / SAMPLE_RATE;
                    let s = (TAU * 1120.0 * t).sin() + 0.3 * (TAU * 2240.0 * t).sin();
                    (0.16 * s * env(t, 0.001, 0.0042)).clamp(-0.35, 0.35)
                })
                .collect()
        }
        // Muted low double-thud (86 ms).
        Sound::Reject => {
            let n = (SAMPLE_RATE * 0.086) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f32 / SAMPLE_RATE;
                    let p1 = env(t, 0.002, 0.012);
                    let p2 = if t >= 0.036 {
                        env(t - 0.036, 0.002, 0.014)
                    } else {
                        0.0
                    };
                    let s = (TAU * 215.0 * t).sin() + 0.25 * (TAU * 322.5 * t).sin();
                    (0.22 * s * (p1 + 0.85 * p2)).clamp(-0.35, 0.35)
                })
                .collect()
        }
        // Warm ascending obsidian-ruby chord shimmer (135 ms) when launching a game.
        Sound::Launch => {
            let n = (SAMPLE_RATE * 0.135) as usize;
            (0..n)
                .map(|i| {
                    let t = i as f32 / SAMPLE_RATE;
                    let e1 = env(t, 0.004, 0.048);
                    let e2 = if t >= 0.028 {
                        env(t - 0.028, 0.004, 0.052)
                    } else {
                        0.0
                    };
                    let s1 = (TAU * 440.0 * t).sin() + 0.35 * (TAU * 659.25 * t).sin();
                    let s2 = (TAU * 554.37 * t).sin() + 0.45 * (TAU * 880.0 * t).sin();
                    (0.16 * (s1 * e1 + s2 * e2)).clamp(-0.35, 0.35)
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_synthesizes_finite_bounded_distinct_pcm() {
        let all = [
            Sound::Tick,
            Sound::Select,
            Sound::Back,
            Sound::Toggle,
            Sound::Snap,
            Sound::Reject,
            Sound::Launch,
        ];
        let mut shapes = Vec::new();
        for sound in all {
            let pcm = synthesize(sound);
            assert!(pcm.len() >= 500, "{sound:?} too short: {}", pcm.len());
            let mut peak = 0.0f32;
            for &sample in &pcm {
                assert!(sample.is_finite(), "{sound:?} had non-finite sample");
                peak = peak.max(sample.abs());
            }
            assert!(
                peak > 0.05 && peak <= 0.351,
                "{sound:?} peak out of range: {peak}"
            );
            shapes.push(pcm);
        }
        assert_ne!(shapes[0], shapes[1], "Tick and Select must be distinct");
        assert_ne!(shapes[1], shapes[2], "Select and Back must be distinct");
        assert!(
            shapes[6].len() > shapes[0].len(),
            "Launch lasts longer than Tick"
        );
    }

    #[test]
    fn rumble_intensity_and_duration_increase_with_haptic_strength() {
        let tick = rumble_params(Haptic::Tick);
        let click = rumble_params(Haptic::Click);
        let press = rumble_params(Haptic::Press);
        let rise = rumble_params(Haptic::Rise);
        assert!(tick.2 < click.2 && click.2 < press.2 && press.2 < rise.2);
        assert!(tick.1 < click.1 && click.1 < press.1 && press.1 < rise.1);
    }

    #[test]
    fn stream_active_and_sounds_off_gates_stay_silent_and_safe_without_sdl() {
        let mut player = UiFeedbackPlayer::new();
        let batch = [Feedback {
            haptic: Some(Haptic::Press),
            sound: Some(Sound::Select),
        }];
        player.play_batch(&batch, true, true, true);
        assert!(
            player.stream.is_null(),
            "stream must never open while stream_active"
        );
        player.play_batch(&batch, false, false, false);
        assert!(
            player.stream.is_null(),
            "stream must never open while ui_sounds is disabled"
        );
        player.suspend_for_stream();
        assert!(player.stream.is_null());
    }

    #[test]
    fn audio_open_failure_uses_retry_cooldown_instead_of_permanent_latch() {
        let mut player = UiFeedbackPlayer::new();
        let t0 = Instant::now();
        assert!(!player.should_skip_open(t0));
        player.note_open_failed(t0);
        assert!(player.should_skip_open(t0 + Duration::from_secs(1)));
        assert!(!player.should_skip_open(t0 + AUDIO_RETRY_COOLDOWN + Duration::from_millis(1)));
    }

    #[test]
    fn resume_after_stream_clears_retry_cooldown() {
        let mut player = UiFeedbackPlayer::new();
        let t0 = Instant::now();
        player.note_open_failed(t0);
        assert!(player.should_skip_open(t0 + Duration::from_secs(1)));
        player.resume_after_stream();
        assert!(!player.should_skip_open(t0 + Duration::from_secs(1)));
    }
}
