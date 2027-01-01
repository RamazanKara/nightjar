//! Nightjar interface sounds and subtle SDL3 gamepad micro-rumble.
//!
//! Plays the seven cues of the chosen sound set (`nightjar_policy::ui_feedback_contract`) through one
//! lazily-opened SDL3 playback device with six bound streams, which SDL3 mixes together. Focus
//! varies in turn through each stream's speed and gain. A taken voice fades its oldest sound over
//! about 10 ms instead of cutting it, and the interface thread never waits for audio. Gamepad motor
//! ticks answer the interface when a controller is actively navigating the launcher.
//!
//! Hard stream-mute contract: whenever a stream is active (`stream_active == true`) or
//! [`UiFeedbackPlayer::suspend_for_stream`] is called, the SDL device and all its streams are
//! destroyed immediately and all sounds and menu haptics stay strictly silent so the audio device
//! and gamepad motors belong exclusively to the running game.

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
mod worker;
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
pub(crate) use worker::LauncherFeedback;
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(crate) type LauncherFeedback = UiFeedbackPlayer;

use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nightjar_policy::ui_feedback_contract::{Feedback, Haptic, Sound};
use sdl3_sys::everything::*;

const SAMPLE_RATE_HZ: i32 = 48_000;
/// Six voices may overlap; a seventh sound fades out and reuses the oldest one.
const VOICES: usize = 6;
/// The files are 48 kHz mono 16-bit PCM in `client/design/sounds`: 44-byte header.
const WAV_HEADER_LEN: usize = 44;
/// One turn of focus: playback speed and level change in dB, played in order.
const FOCUS_TURNS: [(f32, f32); 4] = [(1.0, 0.0), (0.985, -1.0), (1.012, -0.4), (0.993, -1.4)];
/// Reuse a voice only after its oldest sound faded over about this many output frames (10 ms).
const FADE_FRAMES: usize = 480;
/// Upper bound on one callback's render buffer (8 KiB of i16 on the audio thread stack).
const MAX_CHUNK_FRAMES: usize = 4096;
/// Wait before retrying audio device init after a transient open failure (e.g. device sleep/switch).
const AUDIO_RETRY_COOLDOWN: Duration = Duration::from_secs(5);

/// True whenever launcher/Work SDL playback must stay muted and its SDL playback device closed
/// (both while a stream is running and while any connection worker — active or ending after
/// cancel/timeout — may still open or tear down streaming audio), and while the last stream still
/// ends: SDL lets nobody open an output whose close hangs, so a launcher sound would freeze the
/// window for good.
pub(crate) fn launcher_audio_suppressed(
    streaming: bool,
    attempt_busy: bool,
    teardown_pending: bool,
) -> bool {
    streaming || attempt_busy || teardown_pending
}

/// iOS and iPadOS share one `AVAudioSession` physical playback device across SDL logical devices.
/// Suspending interface sounds around active Work playback audio lets SDL close the `ambient`
/// physical device before Work opens under the default playback category and prevents launcher
/// taps from holding that playback session open after Work stops.
pub(crate) const ISOLATE_WORK_AUDIO: bool = cfg!(target_os = "ios");

/// True when interface sounds must stay closed so Work playback audio owns the physical playback
/// device with the default `AVAudioSession` category instead of inheriting `ambient`.
pub(crate) fn work_audio_suppresses_interface_sounds(
    isolate_work_audio: bool,
    work_playback_active: bool,
) -> bool {
    isolate_work_audio && work_playback_active
}

/// Select the pre-rendered cue on the launcher thread. The callback keeps this exact
/// slice until its voice fades out, even when the player changes sets in the meantime.
fn clip(set: nightjar_policy::plugin::Sounds, sound: Sound, turn: usize) -> &'static [u8] {
    use nightjar_policy::plugin::Sounds;
    macro_rules! wav {
        ($name:expr) => {
            include_bytes!(concat!("../../../design/sounds/", $name, ".wav")) as &[u8]
        };
    }
    const FOCUS: [&[u8]; 4] = [
        wav!("calm_focus_1"),
        wav!("calm_focus_2"),
        wav!("calm_focus_3"),
        wav!("calm_focus_4"),
    ];
    macro_rules! bank {
        ($prefix:literal, $tick:expr) => {
            match sound {
                Sound::Tick => $tick,
                Sound::Select => wav!(concat!($prefix, "confirm")),
                Sound::Back => wav!(concat!($prefix, "back")),
                Sound::Toggle => wav!(concat!($prefix, "toggle")),
                Sound::Snap => wav!(concat!($prefix, "snap")),
                Sound::Reject => wav!(concat!($prefix, "reject")),
                Sound::Launch => wav!(concat!($prefix, "launch")),
            }
        };
    }
    match set {
        Sounds::Calm => bank!("calm_", FOCUS[turn % FOCUS.len()]),
        Sounds::Glass => bank!("glass_", wav!("glass_focus")),
        Sounds::Arcade => bank!("arcade_", wav!("arcade_focus")),
        Sounds::Wood => bank!("wood_", wav!("wood_focus")),
        Sounds::Facet => bank!("", wav!("focus")),
    }
}

#[cfg(test)]
fn wav(sound: Sound) -> &'static [u8] {
    clip(Default::default(), sound, 0)
}

/// The PCM payload after the standard RIFF header.
#[cfg(test)]
fn pcm(sound: Sound) -> &'static [u8] {
    wav(sound).get(WAV_HEADER_LEN..).unwrap_or(&[])
}

#[cfg(test)]
fn sample(sound: Sound, frame: usize) -> Option<i16> {
    sample_at(pcm(sound), frame)
}

fn sample_at(pcm: &[u8], frame: usize) -> Option<i16> {
    let at = frame * 2;
    let bytes = pcm.get(at..at + 2)?;
    Some(i16::from_le_bytes([bytes[0], bytes[1]]))
}

#[cfg(test)]
fn frames(sound: Sound) -> usize {
    pcm(sound).len() / 2
}

/// One sound being fed to a voice's SDL stream.
struct Playback {
    samples: &'static [u8],
    next_frame: usize,
    started: u64,
    gain: f32,
}

/// An older sound being faded out under a newer one on the same voice.
struct Fade {
    samples: &'static [u8],
    next_frame: usize,
    remaining: usize,
    total: usize,
    /// The stream now carries the new sound's gain; scale the old sound back to its own.
    gain_ratio: f32,
}

#[derive(Default)]
struct VoiceState {
    current: Option<Playback>,
    fades: Vec<Fade>,
}

impl VoiceState {
    /// Queues `data` as this voice's current sound. If another sound is still playing here, it
    /// becomes a fade-out starting at its current position instead of being cut.
    fn start(&mut self, data: &'static [u8], gain: f32, speed: f32, started: u64) {
        if let Some(old) = self.current.take() {
            let remaining = (old.samples.len() / 2).saturating_sub(old.next_frame);
            if remaining > 0 {
                let total = ((FADE_FRAMES as f32 * speed).round() as usize).clamp(1, remaining);
                self.fades.push(Fade {
                    samples: old.samples,
                    next_frame: old.next_frame,
                    remaining: total,
                    total,
                    gain_ratio: old.gain / gain,
                });
            }
        }
        self.current = Some(Playback {
            samples: data.get(WAV_HEADER_LEN..).unwrap_or(&[]),
            next_frame: 0,
            started,
            gain,
        });
    }

    /// Renders up to `out.len()` mono i16 frames, summing the current sound and any fading old
    /// sounds. Returns the number of frames written (zero when the voice is idle).
    fn render(&mut self, out: &mut [i16]) -> usize {
        let mut produced = 0;
        for slot in out.iter_mut() {
            let mut sum = 0.0f32;
            let mut active = false;
            if let Some(play) = self.current.as_mut()
                && let Some(sample) = sample_at(play.samples, play.next_frame)
            {
                sum += f32::from(sample);
                play.next_frame += 1;
                active = true;
            }
            if self
                .current
                .as_ref()
                .is_some_and(|play| play.next_frame >= play.samples.len() / 2)
            {
                self.current = None;
            }
            for fade in self.fades.iter_mut() {
                if fade.remaining == 0 {
                    continue;
                }
                if let Some(sample) = sample_at(fade.samples, fade.next_frame) {
                    let elapsed = (fade.total - fade.remaining) as f32;
                    let envelope =
                        0.5 + 0.5 * (std::f32::consts::PI * elapsed / fade.total as f32).cos();
                    sum += f32::from(sample) * fade.gain_ratio * envelope;
                    fade.next_frame += 1;
                    fade.remaining -= 1;
                    active = true;
                } else {
                    fade.remaining = 0;
                }
            }
            if !active {
                break;
            }
            *slot = sum.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
            produced += 1;
        }
        self.fades.retain(|fade| fade.remaining > 0);
        produced
    }
}

struct Voice {
    stream: *mut SDL_AudioStream,
    state: Arc<Mutex<VoiceState>>,
}

/// Fills a voice's bound stream with its next chunk of mixed PCM when SDL asks for it. Runs on
/// SDL's audio thread with the stream's lock already held, so the callback may put data back.
unsafe extern "C" fn voice_get_callback(
    userdata: *mut c_void,
    stream: *mut SDL_AudioStream,
    additional_amount: i32,
    _total_amount: i32,
) {
    if userdata.is_null() || stream.is_null() || additional_amount <= 0 {
        return;
    }
    let frames_requested = (additional_amount as usize / 2).min(MAX_CHUNK_FRAMES);
    if frames_requested == 0 {
        return;
    }
    // SAFETY: `userdata` points into the `Arc<Mutex<VoiceState>>` kept alive by the player while
    // this stream (and therefore this callback) exists.
    let state = unsafe { &*userdata.cast::<Mutex<VoiceState>>() };
    let mut buffer = [0i16; MAX_CHUNK_FRAMES];
    let produced = {
        let mut voice = state.lock().unwrap_or_else(|e| e.into_inner());
        voice.render(&mut buffer[..frames_requested])
    };
    if produced > 0 {
        // SAFETY: `buffer` holds `produced` i16 frames and SDL copies them before returning.
        unsafe {
            SDL_PutAudioStreamData(stream, buffer.as_ptr().cast(), (produced * 2) as i32);
        }
    }
}

/// Hidden and minimized windows skip rendering, so close audio before that early return.
pub(crate) fn window_visibility(player: &mut LauncherFeedback, shown: bool) {
    if !shown {
        player.suspend_for_stream();
    }
}

/// Plays the committed interface WAV files over up to six SDL3 streams on one lazily-opened device.
pub(crate) struct UiFeedbackPlayer {
    device: SDL_AudioDeviceID,
    voices: Vec<Voice>,
    focus_turn: usize,
    next_order: u64,
    audio_retry_after: Option<Instant>,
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
    /// Starts with no SDL device or streams; audio opens on the first sound.
    pub(crate) fn new() -> Self {
        Self {
            device: SDL_AudioDeviceID(0),
            voices: Vec::new(),
            focus_turn: 0,
            next_order: 0,
            audio_retry_after: None,
        }
    }

    /// Whether the interface's own audio device is open.
    pub(crate) fn is_open(&self) -> bool {
        self.device != 0
    }

    /// Destroys the SDL streams and playback device immediately so nothing of the interface holds
    /// audio during a stream or after `SDL_Quit()`.
    pub(crate) fn suspend_for_stream(&mut self) {
        let audio_ready = unsafe { SDL_WasInit(SDL_INIT_AUDIO) != 0 };
        for voice in self.voices.drain(..) {
            if !voice.stream.is_null() && audio_ready {
                // SAFETY: owned bound stream, destroyed before `SDL_CloseAudioDevice` on the owning
                // thread; the stream callback's state Arc outlives the stream.
                unsafe {
                    let _ = SDL_ClearAudioStream(voice.stream);
                    SDL_DestroyAudioStream(voice.stream);
                }
            }
        }
        if self.device != 0 && audio_ready {
            // SAFETY: owned device returned by `SDL_OpenAudioDevice`.
            unsafe {
                SDL_CloseAudioDevice(self.device);
            }
        }
        self.device = SDL_AudioDeviceID(0);
    }

    /// Clears any transient audio-open retry cooldown after a stream ends or the app returns
    /// to the foreground so launcher feedback can reopen immediately on the next UI action.
    #[cfg(any(test, target_os = "ios", target_os = "tvos"))]
    pub(crate) fn resume_after_stream(&mut self) {
        self.audio_retry_after = None;
    }

    /// Plays a frame's drained feedback batch. Strictly no-op and releases audio when
    /// `stream_active`; also releases the audio stream immediately when `!sounds_enabled`.
    #[cfg(any(test, target_os = "ios", target_os = "tvos"))]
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
            self.play_sound(sound, crate::theme::sound_set());
        }
        if gamepad_rumble_allowed && let Some(haptic) = best_haptic {
            pulse_connected_gamepads(haptic);
        }
    }

    fn should_skip_open(&self, now: Instant) -> bool {
        self.audio_retry_after.is_some_and(|until| now < until)
    }

    fn note_open_failed(&mut self, now: Instant) {
        self.audio_retry_after = Some(now + AUDIO_RETRY_COOLDOWN);
    }

    /// Opens the device once and binds six streams to it. On any failure the partial setup is
    /// released and audio stays silent until the retry cooldown expires.
    fn open_device(&mut self) -> bool {
        if self.is_open() {
            return true;
        }
        let now = Instant::now();
        if self.should_skip_open(now) {
            return false;
        }
        // SAFETY: lazily initializing SDL audio on the owning thread; macOS/iOS defer audio init
        // until needed so launching never grabs audio sessions prematurely.
        unsafe {
            if SDL_WasInit(SDL_INIT_AUDIO) == 0 && !SDL_InitSubSystem(SDL_INIT_AUDIO) {
                self.note_open_failed(now);
                return false;
            }
        }
        let device_spec = SDL_AudioSpec {
            format: SDL_AUDIO_F32,
            channels: 2,
            freq: SAMPLE_RATE_HZ,
        };
        // SAFETY: `device_spec` is valid; opens the default playback device once.
        let device = crate::sdl::with_interface_audio_category(|| unsafe {
            SDL_OpenAudioDevice(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &device_spec)
        });
        if device == 0 {
            self.note_open_failed(now);
            return false;
        }
        let source_spec = SDL_AudioSpec {
            format: SDL_AUDIO_S16,
            channels: 1,
            freq: SAMPLE_RATE_HZ,
        };
        let mut voices = Vec::with_capacity(VOICES);
        for _ in 0..VOICES {
            let state = Arc::new(Mutex::new(VoiceState {
                current: None,
                fades: Vec::with_capacity(2),
            }));
            // SAFETY: `source_spec` is valid; destination format is set when bound to `device`.
            let stream = unsafe { SDL_CreateAudioStream(&source_spec, std::ptr::null()) };
            if stream.is_null() {
                break;
            }
            // SAFETY: state Arc is kept in `voices` until after the stream is destroyed.
            let userdata = Arc::as_ptr(&state).cast_mut().cast::<c_void>();
            // SAFETY: `stream` is live and `voice_get_callback` may run only while it is bound.
            let callback_set = unsafe {
                SDL_SetAudioStreamGetCallback(stream, Some(voice_get_callback), userdata)
            };
            if !callback_set {
                // SAFETY: unbound stream created above.
                unsafe { SDL_DestroyAudioStream(stream) };
                break;
            }
            voices.push(Voice { stream, state });
        }
        let mut opened = voices.len() == VOICES;
        if opened {
            let streams: Vec<*mut SDL_AudioStream> =
                voices.iter().map(|voice| voice.stream).collect();
            // SAFETY: all streams are live, unbound, and bound atomically.
            opened =
                unsafe { SDL_BindAudioStreams(device, streams.as_ptr(), streams.len() as i32) };
        }
        if !opened {
            for voice in voices.drain(..) {
                // SAFETY: stream was created above; not bound or atomically left unbound.
                unsafe { SDL_DestroyAudioStream(voice.stream) };
            }
            // SAFETY: device opened above.
            unsafe { SDL_CloseAudioDevice(device) };
            self.note_open_failed(now);
            return false;
        }
        self.device = device;
        self.voices = voices;
        self.audio_retry_after = None;
        true
    }

    /// Picks a free voice (preferring one without a fade tail), or the voice whose current
    /// sound started earliest.
    fn pick_voice(&self) -> usize {
        let mut free_with_fades = None;
        let mut oldest: Option<(usize, u64)> = None;
        for (index, voice) in self.voices.iter().enumerate() {
            let state = voice.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(current) = state.current.as_ref() {
                if oldest.is_none_or(|(_, order)| current.started < order) {
                    oldest = Some((index, current.started));
                }
            } else if state.fades.is_empty() {
                return index;
            } else if free_with_fades.is_none() {
                free_with_fades = Some(index);
            }
        }
        free_with_fades
            .or(oldest.map(|(index, _)| index))
            .unwrap_or(0)
    }

    fn play_sound(&mut self, sound: Sound, bank: nightjar_policy::plugin::Sounds) {
        if !self.open_device() {
            return;
        }
        let focus = sound == Sound::Tick;
        let (speed, gain) = if focus {
            let (speed, gain_db) = FOCUS_TURNS[self.focus_turn % FOCUS_TURNS.len()];
            (speed, 10f32.powf(gain_db / 20.0))
        } else {
            (1.0, 1.0)
        };
        let started = self.next_order;
        self.next_order = self.next_order.wrapping_add(1);
        let index = self.pick_voice();
        let Some(voice) = self.voices.get(index) else {
            return;
        };
        let stream = voice.stream;
        let state = Arc::clone(&voice.state);
        // Hold the stream lock across the voice update and SDL's gain/ratio change, matching the
        // audio thread's stream-then-voice lock order so a callback sees a whole transition.
        // SAFETY: `stream` is live and owned by this player on its audio thread.
        let locked = unsafe { SDL_LockAudioStream(stream) };
        if !locked {
            return;
        }
        {
            let mut voice_state = state.lock().unwrap_or_else(|e| e.into_inner());
            let data = clip(bank, sound, self.focus_turn);
            voice_state.start(data, gain, speed, started);
        }
        // SAFETY: stream lock is held on this thread; SDL's stream mutex is recursive.
        unsafe {
            let _ = SDL_SetAudioStreamFrequencyRatio(stream, speed);
            let _ = SDL_SetAudioStreamGain(stream, gain);
            let _ = SDL_UnlockAudioStream(stream);
        }
        if focus {
            self.focus_turn = (self.focus_turn + 1) % FOCUS_TURNS.len();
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

/// What a phone answers a frame's feedback with while a finger works the launcher, as a style of
/// `ios_bridge::tap_haptic`. The last event counts, as for sounds: a Back button reports a press,
/// then Back. A finger moves no focus itself, so a focus move is not felt.
pub(crate) fn touch_style(items: &[Feedback]) -> Option<i32> {
    let felt = items.iter().rev().filter_map(|f| f.haptic);
    felt.filter_map(|haptic| match haptic {
        Haptic::Tick => None,
        Haptic::Click => Some(0),
        Haptic::Press => Some(1),
        Haptic::Double => Some(3),
        Haptic::Rise => Some(4),
    })
    .next()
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

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_SOUNDS: [Sound; 7] = [
        Sound::Tick,
        Sound::Select,
        Sound::Back,
        Sound::Toggle,
        Sound::Snap,
        Sound::Reject,
        Sound::Launch,
    ];

    #[test]
    fn plugin_sound_sets_are_distinct_mono_pcm_for_every_action() {
        use nightjar_policy::plugin::Sounds;
        for sound in ALL_SOUNDS {
            let original = wav(sound);
            assert_eq!(clip(Sounds::Calm, sound, 0), original);
            let mut seen = vec![original];
            for bank in [Sounds::Facet, Sounds::Glass, Sounds::Wood, Sounds::Arcade] {
                let data = clip(bank, sound, 0);
                assert!(data.len() > WAV_HEADER_LEN + 1000);
                assert_eq!(&data[8..40], &original[8..40]);
                assert!(!seen.contains(&data));
                seen.push(data);
            }
        }
    }

    #[test]
    fn android_and_sdl_embed_the_same_immediate_cues() {
        let android = include_str!("../../../app/src/main/java/com/limelight/ui/UiSoundscape.java");
        let table = android
            .split_once("int[] CALM = {")
            .unwrap()
            .1
            .split_once('}')
            .unwrap()
            .0;
        let names = table
            .split(',')
            .map(|s| s.trim().strip_prefix("R.raw.").unwrap());
        let cues = ALL_SOUNDS
            .into_iter()
            .map(|sound| (sound, 0))
            .chain((1..4).map(|turn| (Sound::Tick, turn)));
        let mut count = 0;
        for (name, (sound, turn)) in names.zip(cues) {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../design/sounds")
                .join(format!("{name}.wav"));
            let data = clip(Default::default(), sound, turn);
            assert_eq!(std::fs::read(path).unwrap(), data, "{name}");
            assert_eq!(&data[8..40], &wav(Sound::Tick)[8..40], "{name}");
            let samples = data[WAV_HEADER_LEN..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| i16::from_le_bytes(*pair).unsigned_abs());
            let peak = samples.clone().max().unwrap();
            assert!(
                peak > 1000 && samples.take(144).any(|s| s >= peak / 16),
                "{name} must reach −24 dB relative to peak within 3 ms"
            );
            assert!(data.ends_with(&[0, 0]), "{name} must fade to silence");
            count += 1;
        }
        assert_eq!(count, 10);
    }

    #[test]
    fn calm_focus_cycles_four_distinct_recordings() {
        let turns = [0, 1, 2, 3, 4].map(|turn| clip(Default::default(), Sound::Tick, turn));
        for i in 0..4 {
            assert!(!turns[..i].contains(&turns[i]));
        }
        assert_eq!(turns[0], turns[4]);
    }

    /// Serializes a test on SDL's dummy audio driver behind `TEST_LOCK`; the guard quits the
    /// subsystem and resets the driver hint after the test.
    pub(super) fn with_dummy_audio<T>(test: impl FnOnce() -> T) -> T {
        let _lock = crate::sdl::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                // SAFETY: serialized under `sdl::TEST_LOCK`.
                unsafe {
                    SDL_QuitSubSystem(SDL_INIT_AUDIO);
                    SDL_ResetHint(SDL_HINT_AUDIO_DRIVER);
                }
            }
        }
        // SAFETY: serialized under `sdl::TEST_LOCK` with override priority so an ambient
        // `SDL_AUDIO_DRIVER=dummy` environment variable never causes `SDL_SetHint` to fail.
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
        let _guard = Guard;
        test()
    }

    pub(super) fn batch(sound: Sound) -> [Feedback; 1] {
        [Feedback {
            haptic: None,
            sound: Some(sound),
        }]
    }

    fn sound_frames(sound: Sound) -> Vec<i16> {
        (0..frames(sound))
            .filter_map(|i| sample(sound, i))
            .collect()
    }

    #[test]
    fn every_sound_embeds_a_valid_48k_mono_16_bit_calm_wav_and_is_distinct() {
        let mut shapes = Vec::new();
        for sound in ALL_SOUNDS {
            let wav = wav(sound);
            assert_eq!(&wav[0..4], b"RIFF", "{sound:?}");
            assert_eq!(&wav[8..12], b"WAVE", "{sound:?}");
            assert_eq!(&wav[12..16], b"fmt ", "{sound:?}");
            assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
            assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
            assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
            assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 48_000);
            assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 96_000);
            assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
            assert_eq!(&wav[36..40], b"data", "{sound:?}");
            assert_eq!(
                u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
                wav.len() - WAV_HEADER_LEN,
                "{sound:?}"
            );
            assert!(frames(sound) > 500, "{sound:?} too short");
            let pcm = sound_frames(sound);
            let mut peak = 0i16;
            for &value in &pcm {
                peak = peak.max(value.saturating_abs());
            }
            assert!(peak > 1000, "{sound:?} is silent");
            shapes.push(pcm);
        }
        for (a, b) in [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6)] {
            assert_ne!(shapes[a], shapes[b], "sounds {a} and {b} must differ");
        }
        assert!(
            shapes[6].len() > shapes[0].len(),
            "launch lasts longer than focus"
        );
    }

    #[test]
    fn a_voice_plays_the_file_at_its_own_level() {
        let mut voice = VoiceState::default();
        voice.start(wav(Sound::Tick), 1.0, 1.0, 0);
        let expected = sound_frames(Sound::Tick);
        let mut out = vec![0i16; expected.len()];
        assert_eq!(voice.render(&mut out), expected.len());
        assert_eq!(out, expected, "the file must play at its own level");
        assert!(
            voice.render(&mut [0i16; 4]) == 0,
            "voice is free afterwards"
        );
    }

    #[test]
    fn stealing_a_voice_fades_the_old_sound_over_ten_ms_while_new_starts() {
        let old = Sound::Back;
        let new = Sound::Select;
        let old_pcm = sound_frames(old);
        let new_pcm = sound_frames(new);
        let played = 100usize;
        let mut voice = VoiceState::default();
        voice.start(wav(old), 1.0, 1.0, 0);
        let mut intro = vec![0i16; played];
        assert_eq!(voice.render(&mut intro), played);
        assert_eq!(intro, old_pcm[..played]);

        voice.start(wav(new), 1.0, 1.0, 1);
        assert_eq!(voice.fades.len(), 1);
        assert_eq!(voice.fades[0].total, FADE_FRAMES);
        let mut out = vec![0i16; played + 1000];
        assert_eq!(voice.render(&mut out), played + 1000);
        for (i, &actual) in out[..FADE_FRAMES].iter().enumerate() {
            let elapsed = i as f32;
            let envelope = 0.5 + 0.5 * (std::f32::consts::PI * elapsed / FADE_FRAMES as f32).cos();
            let expected = (f32::from(old_pcm[played + i]) * envelope + f32::from(new_pcm[i]))
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
            assert!(
                (i32::from(actual) - i32::from(expected)).abs() <= 1,
                "frame {i}: {actual} vs {expected}"
            );
        }
        assert!(
            voice.fades.is_empty(),
            "the fade ends after 10 ms instead of cutting"
        );
        let expected_new = &new_pcm[FADE_FRAMES..played + 1000];
        assert_eq!(&out[FADE_FRAMES..], expected_new);
    }

    #[test]
    fn startup_focus_turns_match_the_four_speeds_and_levels() {
        assert_eq!(FOCUS_TURNS[0], (1.0, 0.0));
        assert_eq!(FOCUS_TURNS[1], (0.985, -1.0));
        assert_eq!(FOCUS_TURNS[2], (1.012, -0.4));
        assert_eq!(FOCUS_TURNS[3], (0.993, -1.4));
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
    fn a_phone_feels_the_last_event_and_no_focus_move() {
        let felt = |haptics: &[Haptic]| {
            let items: Vec<_> = haptics
                .iter()
                .map(|haptic| Feedback {
                    haptic: Some(*haptic),
                    sound: None,
                })
                .collect();
            touch_style(&items)
        };
        assert_eq!(felt(&[]), None);
        assert_eq!(felt(&[Haptic::Tick]), None, "a focus move");
        assert_eq!(felt(&[Haptic::Press, Haptic::Tick]), Some(1), "a button");
        assert_eq!(felt(&[Haptic::Press, Haptic::Click]), Some(0), "Back");
        assert_eq!(felt(&[Haptic::Double]), Some(3), "no");
        assert_eq!(felt(&[Haptic::Press, Haptic::Rise]), Some(4), "a game");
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
            !player.is_open(),
            "device must never open while stream_active"
        );
        player.play_batch(&batch, false, false, false);
        assert!(
            !player.is_open(),
            "device must never open while ui_sounds is disabled"
        );
        player.suspend_for_stream();
        assert!(!player.is_open());
        assert!(player.voices.is_empty());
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

    #[test]
    fn launcher_audio_suppressed_covers_active_or_ending_attempts_and_streaming() {
        assert!(!launcher_audio_suppressed(false, false, false));
        // Active connecting attempt or cancelled/timed-out ending worker (`attempts.is_busy()`).
        assert!(launcher_audio_suppressed(false, true, false));
        assert!(launcher_audio_suppressed(true, false, false));
        assert!(launcher_audio_suppressed(true, true, false));
        // Back in the launcher while the last stream's sound output still closes.
        assert!(launcher_audio_suppressed(false, false, true));
    }

    #[test]
    fn two_quick_sounds_both_get_a_voice_and_suspending_leaves_none() {
        with_dummy_audio(|| {
            let mut player = UiFeedbackPlayer::new();
            player.play_batch(&batch(Sound::Tick), false, true, false);
            assert!(player.is_open());
            // Freeze consumption so both sounds are still active while checked.
            // SAFETY: `player.device` is a live logical device under `TEST_LOCK`.
            unsafe { SDL_PauseAudioDevice(player.device) };
            player.play_batch(&batch(Sound::Select), false, true, false);
            let active = player
                .voices
                .iter()
                .filter(|voice| {
                    voice
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .current
                        .is_some()
                })
                .count();
            assert_eq!(active, 2, "two sounds overlap on separate streams");
            for voice in &player.voices {
                // SAFETY: live streams; nothing is queued at the SDL stream itself.
                assert_eq!(unsafe { SDL_GetAudioStreamQueued(voice.stream) }, 0);
            }
            player.suspend_for_stream();
            assert!(!player.is_open());
            assert!(player.voices.is_empty());
        });
    }

    #[test]
    fn focus_cycles_speed_and_gain_on_the_sdl_stream() {
        with_dummy_audio(|| {
            let mut player = UiFeedbackPlayer::new();
            for turn in 0..5 {
                player.play_batch(&batch(Sound::Tick), false, true, false);
                if turn == 0 {
                    // SAFETY: `player.device` is live under `TEST_LOCK`.
                    unsafe { SDL_PauseAudioDevice(player.device) };
                }
                let voice = player
                    .voices
                    .iter()
                    .find(|voice| {
                        voice
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .current
                            .as_ref()
                            .is_some_and(|current| current.started == turn as u64)
                    })
                    .expect("focus got a voice");
                let expected = clip(Default::default(), Sound::Tick, turn);
                assert_eq!(
                    voice
                        .state
                        .lock()
                        .unwrap()
                        .current
                        .as_ref()
                        .unwrap()
                        .samples,
                    &expected[WAV_HEADER_LEN..]
                );
                let (speed, gain_db) = FOCUS_TURNS[turn % FOCUS_TURNS.len()];
                let expected_gain = 10f32.powf(gain_db / 20.0);
                // SAFETY: `voice.stream` is live and bound; getters lock the stream.
                unsafe {
                    let ratio = SDL_GetAudioStreamFrequencyRatio(voice.stream);
                    let gain = SDL_GetAudioStreamGain(voice.stream);
                    assert!(
                        (ratio - speed).abs() < 1e-5,
                        "turn {turn}: ratio {ratio} != {speed}"
                    );
                    assert!(
                        (gain - expected_gain).abs() < 1e-5,
                        "turn {turn}: gain {gain} != {expected_gain}"
                    );
                }
            }
            player.suspend_for_stream();
        });
    }

    #[test]
    fn callback_feeds_the_sound_to_the_mixing_device() {
        with_dummy_audio(|| {
            let mut player = UiFeedbackPlayer::new();
            assert!(player.open_device());
            let device = player.device;
            // SAFETY: `device` is live under `TEST_LOCK`; freeze mixing until the postmix hook is
            // installed and the sound is queued so the first mixed buffer starts at frame zero.
            assert!(unsafe { SDL_PauseAudioDevice(device) });

            struct Capture {
                samples: Vec<f32>,
                saw_signal: bool,
            }
            let capture = Arc::new((
                Mutex::new(Capture {
                    samples: Vec::new(),
                    saw_signal: false,
                }),
                std::sync::Condvar::new(),
            ));
            let capture_ptr =
                (&*capture as *const (Mutex<Capture>, std::sync::Condvar)) as *mut c_void;

            unsafe extern "C" fn postmix(
                userdata: *mut c_void,
                spec: *const SDL_AudioSpec,
                buffer: *mut f32,
                buflen: i32,
            ) {
                if userdata.is_null() || spec.is_null() || buffer.is_null() || buflen <= 0 {
                    return;
                }
                // SAFETY: SDL passes a live spec and `buflen` bytes of F32 samples.
                let channels = unsafe { (*spec).channels }.max(1) as usize;
                let samples = unsafe { std::slice::from_raw_parts(buffer, buflen as usize / 4) };
                let state = unsafe { &*(userdata as *const (Mutex<Capture>, std::sync::Condvar)) };
                let mut capture = state.0.lock().unwrap_or_else(|e| e.into_inner());
                if capture.samples.len() < 2048 {
                    for frame in samples.chunks(channels) {
                        let left = frame[0];
                        capture.samples.push(left);
                        if frame.iter().any(|value| value.abs() > 1e-4) {
                            capture.saw_signal = true;
                        }
                    }
                }
                if capture.saw_signal {
                    state.1.notify_all();
                }
            }

            // SAFETY: `capture` outlives the registered callback (cleared before `player` closes).
            assert!(unsafe { SDL_SetAudioPostmixCallback(device, Some(postmix), capture_ptr) });
            player.play_batch(&batch(Sound::Snap), false, true, false);
            // SAFETY: `device` is live under `TEST_LOCK`.
            assert!(unsafe { SDL_ResumeAudioDevice(device) });

            let deadline = Instant::now() + Duration::from_secs(2);
            let (lock, ready) = &*capture;
            let mut capture_state = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !capture_state.saw_signal {
                let Some(wait) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                capture_state = ready
                    .wait_timeout(capture_state, wait)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            let samples = capture_state.samples.clone();
            drop(capture_state);
            // SAFETY: clears the callback before `capture` drops or the device closes.
            unsafe { SDL_SetAudioPostmixCallback(device, None, std::ptr::null_mut()) };
            player.suspend_for_stream();

            assert!(samples.iter().any(|value| value.abs() > 1e-4));
            let pcm = sound_frames(Sound::Snap);
            for (index, &actual) in samples.iter().take(480.min(pcm.len())).enumerate() {
                let expected = f32::from(pcm[index]) / 32768.0;
                assert!(
                    (actual - expected).abs() < 1e-5,
                    "frame {index}: {actual} vs {expected}"
                );
            }
        });
    }

    #[test]
    fn seventh_sound_fades_oldest_voice_and_reuses_it() {
        with_dummy_audio(|| {
            let mut player = UiFeedbackPlayer::new();
            for _ in 0..VOICES {
                player.play_batch(&batch(Sound::Back), false, true, false);
            }
            // SAFETY: `player.device` is live under `TEST_LOCK`.
            unsafe { SDL_PauseAudioDevice(player.device) };
            player.play_batch(&batch(Sound::Back), false, true, false);
            let active = player
                .voices
                .iter()
                .filter(|voice| {
                    voice
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .current
                        .is_some()
                })
                .count();
            assert_eq!(active, VOICES);
            let oldest = player.voices[0]
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let fade = oldest
                .fades
                .first()
                .expect("oldest voice fades its previous sound");
            assert_eq!(fade.total, FADE_FRAMES);
            assert_eq!(
                oldest.current.as_ref().expect("new sound starts").started,
                VOICES as u64
            );
            drop(oldest);
            player.suspend_for_stream();
        });
    }

    #[test]
    fn suspend_before_stream_open_lets_51_and_71_open_native_channels() {
        use nightjar_desktop_media::workstation::audio::{SdlWorkAudioSink, WorkAudioSink};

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

        struct StreamGuard(*mut SDL_AudioStream);
        impl Drop for StreamGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: owned stream destroyed before SDL audio subsystem quits.
                    unsafe {
                        SDL_DestroyAudioStream(self.0);
                    }
                }
            }
        }

        // SAFETY: serialized under `sdl::TEST_LOCK` with override priority so an ambient
        // `SDL_AUDIO_DRIVER=dummy` environment variable never causes `SDL_SetHint` to fail.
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

        for channels in [6i32, 8i32] {
            let mut player = UiFeedbackPlayer::new();
            let mut work_sink = SdlWorkAudioSink::new();
            let batch = [Feedback {
                haptic: None,
                sound: Some(Sound::Select),
            }];
            player.play_batch(&batch, false, true, false);
            assert!(
                player.is_open(),
                "launcher UI sound must open an SDL device"
            );
            // SAFETY: serialized under `TEST_LOCK`; the interface open must have restored the
            // hint before any stream, microphone or Work audio opens.
            unsafe {
                assert!(SDL_GetHint(SDL_HINT_AUDIO_CATEGORY).is_null());
                assert!(SDL_SetHint(SDL_HINT_AUDIO_CATEGORY, c"ambient".as_ptr()));
            }
            work_sink
                .set_active(true)
                .expect("work sink must open on dummy audio driver");
            // SAFETY: the Work sink resets the hint before opening its stream.
            unsafe {
                assert!(SDL_GetHint(SDL_HINT_AUDIO_CATEGORY).is_null());
            }
            assert!(work_sink.is_open());

            // Releasing BOTH launcher feedback and active Workstation playback before the
            // connection worker opens surround audio lets SDL3 close the 2-channel physical
            // device and reopen natively at 6 or 8 channels (#299).
            player.suspend_for_stream();
            work_sink.flush_and_stop();
            assert!(!player.is_open());
            assert!(!work_sink.is_open());

            let spec = SDL_AudioSpec {
                format: SDL_AUDIO_F32,
                channels,
                freq: SAMPLE_RATE_HZ,
            };
            // SAFETY: SDL audio is initialized with the dummy driver and `spec` is valid.
            let stream = StreamGuard(unsafe {
                SDL_OpenAudioDeviceStream(
                    SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK,
                    &spec,
                    None,
                    std::ptr::null_mut(),
                )
            });
            assert!(
                !stream.0.is_null(),
                "surround {channels}ch stream failed to open"
            );

            let mut src = unsafe { std::mem::zeroed::<SDL_AudioSpec>() };
            let mut dst = unsafe { std::mem::zeroed::<SDL_AudioSpec>() };
            let mut dev = unsafe { std::mem::zeroed::<SDL_AudioSpec>() };
            let mut dev_frames = 0;
            // SAFETY: `stream.0` is live.
            unsafe {
                assert!(SDL_GetAudioStreamFormat(stream.0, &mut src, &mut dst));
                let devid = SDL_GetAudioStreamDevice(stream.0);
                assert!(SDL_GetAudioDeviceFormat(devid, &mut dev, &mut dev_frames));
            }
            drop(stream);

            assert_eq!(src.channels, channels, "input stream channels");
            assert_eq!(
                dst.channels, channels,
                "output stream channels must not downmix to stereo"
            );
            assert_eq!(
                dev.channels, channels,
                "physical device channels must reopen natively at {channels}ch"
            );

            // Confirm launcher feedback reopens cleanly after stream end / cancel.
            player.resume_after_stream();
            player.play_batch(&batch, false, true, false);
            assert!(
                player.is_open(),
                "launcher feedback should recover after stream teardown"
            );
            player.suspend_for_stream();
        }
    }

    #[test]
    fn ios_work_audio_suspends_and_suppresses_interface_sounds_until_work_stops() {
        use nightjar_desktop_media::workstation::audio::{SdlWorkAudioSink, WorkAudioSink};

        assert!(!work_audio_suppresses_interface_sounds(false, false));
        assert!(!work_audio_suppresses_interface_sounds(false, true));
        assert!(!work_audio_suppresses_interface_sounds(true, false));
        assert!(work_audio_suppresses_interface_sounds(true, true));

        with_dummy_audio(|| {
            let mut player = UiFeedbackPlayer::new();
            let mut work_sink = SdlWorkAudioSink::new();
            let batch = [Feedback {
                haptic: None,
                sound: Some(Sound::Select),
            }];

            // Launcher tap opens the interface device under `ambient`.
            player.play_batch(&batch, false, true, false);
            assert!(player.is_open());

            // Before Work playback opens on iOS/iPadOS, interface sounds suspend so SDL closes
            // the `ambient` physical device before Work opens under the default category.
            let suppressed = work_audio_suppresses_interface_sounds(true, true);
            assert!(suppressed);
            player.suspend_for_stream();
            assert!(!player.is_open());

            work_sink
                .set_active(true)
                .expect("work sink must open cleanly after interface player suspends");
            assert!(work_sink.is_open());

            // Launcher taps while Work playback is active must not reopen the interface device.
            player.play_batch(&batch, false, !suppressed, false);
            assert!(
                !player.is_open(),
                "interface sounds must stay closed while Work playback owns the iOS audio session"
            );

            // Once Work playback stops, launcher sounds reopen on the next tap.
            work_sink.flush_and_stop();
            assert!(!work_sink.is_open());
            let suppressed_after = work_audio_suppresses_interface_sounds(true, false);
            assert!(!suppressed_after);
            player.play_batch(&batch, false, !suppressed_after, false);
            assert!(
                player.is_open(),
                "interface sounds must reopen after Work playback stops"
            );
            player.suspend_for_stream();
        });
    }
}
