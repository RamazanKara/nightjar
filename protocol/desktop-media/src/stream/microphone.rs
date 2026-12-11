use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;

use sdl3_sys::everything::*;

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

impl Encoder {
    /// A mono VoIP encoder taking 10 ms frames at `rate` (48 kHz from SDL, 16 kHz from Windows'
    /// echo canceller); the PC's decoder runs at 48 kHz whatever rate the packets were made at.
    fn new(rate: i32) -> Result<Self, String> {
        let mut error = 0;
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
            let result = unsafe { opus_encoder_ctl(encoder.0.as_ptr(), request, value) };
            if result != 0 {
                return Err(format!("Microphone encoder setting {request} failed ({result})."));
            }
        }
        Ok(encoder)
    }

    fn encode(&mut self, samples: &[f32]) -> Result<Vec<u8>, String> {
        let mut packet = vec![0; 1275];
        let length = unsafe {
            opus_encode_float(
                self.0.as_ptr(),
                samples.as_ptr(),
                samples.len() as i32,
                packet.as_mut_ptr(),
                packet.len() as i32,
            )
        };
        if length < 0 {
            return Err(format!("Microphone encoding failed ({length})."));
        }
        packet.truncate(length as usize);
        Ok(packet)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { opus_encoder_destroy(self.0.as_ptr()) };
    }
}

struct Capture {
    encoder: Encoder,
    sender: SyncSender<Vec<u8>>,
    shared: Arc<Shared>,
    failed: bool,
    /// Noise suppression and automatic gain, when either is on (`mic_dsp`).
    dsp: Option<MicDsp>,
    /// "Microphone gain" in percent ([`apply_gain`]).
    gain: u32,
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
    let bytes = std::mem::size_of_val(&samples) as i32;
    // SAFETY: `stream` is the live SDL audio stream passed to this callback.
    while unsafe { SDL_GetAudioStreamAvailable(stream) } >= bytes {
        let result = if unsafe { SDL_GetAudioStreamData(stream, samples.as_mut_ptr().cast(), bytes) } != bytes
        {
            Err(format!(
                "Microphone capture failed: {}",
                crate::sdl::error()
            ))
        } else {
            clean(&mut samples, capture.dsp.as_mut(), capture.gain).and_then(|()| capture.encoder.encode(&samples))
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
    ["echo-cancel", "echo cancel"].iter().any(|mark| name.contains(mark))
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
        recording.iter().position(|name| is_echo_cancel_source(name)).map_or(Source::Default, Source::EchoCanceller)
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
                (id, if name.is_null() { String::new() } else { std::ffi::CStr::from_ptr(name).to_string_lossy().into_owned() })
            })
            .collect();
        SDL_free(ids.cast());
        devices
    }
}

/// The System Settings pane for the microphone TCC grant, opened from the denial toast path.
#[cfg(target_os = "macos")]
pub(crate) const MACOS_MICROPHONE_SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// The actionable denial text shared by the pre-open gate and an SDL open failure under a
/// denied TCC status.
#[cfg(target_os = "macos")]
fn macos_microphone_denied(reason: &str) -> String {
    crate::strings::trf(
        "Microphone blocked by macOS: allow Nightjar in System Settings › Privacy & Security › Microphone, then turn the microphone on again. ({reason})",
        &[&reason],
    )
}

/// macOS: asks for microphone access before SDL opens anything. `Ok(())` when authorized (or
/// the prompt just granted it); the denial text when TCC blocks recording. Best-effort opens
/// the Microphone pane so the toast's path is one click away in the browser-less notices path
/// (there is no action-button notice; the URL is also named in [`macos_microphone_denied`]'s
/// path text the user can follow by hand).
#[cfg(target_os = "macos")]
fn macos_microphone_gate() -> Result<(), String> {
    use super::macos_activity::{microphone_access, request_microphone_access, MicrophoneAccess};
    let access = match microphone_access() {
        MicrophoneAccess::NotDetermined => request_microphone_access(),
        access => access,
    };
    if access.is_blocked() {
        eprintln!("nightjar: microphone blocked by macOS TCC ({access:?})");
        let _ = crate::sdl::open_url(MACOS_MICROPHONE_SETTINGS_URL);
        return Err(macos_microphone_denied("macOS denied microphone access"));
    }
    Ok(())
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

/// Matches a saved recording device name against `devices`.
pub fn resolve_recording_device(
    wanted: &str,
    devices: &[(SDL_AudioDeviceID, String)],
) -> Option<SDL_AudioDeviceID> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return None;
    }
    devices.iter().find(|(_, name)| name == wanted).map(|(id, _)| *id)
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
    Running { _capture: super::voice_capture::VoiceCapture, failed: Receiver<String> },
}

pub struct Microphone {
    stream: Option<NonNull<SDL_AudioStream>>,
    _capture: Option<Box<Capture>>,
    #[cfg(windows)]
    voice: Voice,
    #[cfg(windows)]
    _default_watch: Option<super::voice_capture::DefaultAudioWatch>,
    shared: Arc<Shared>,
    sender: SyncSender<Vec<u8>>,
    pub packets: Receiver<Vec<u8>>,
    /// "Microphone gain" in percent, for whichever capture runs.
    gain: u32,
    /// Noise suppression and automatic gain, for whichever capture runs: sonora's on SDL's
    /// frames, the Voice Capture DSP's own with Windows' echo cancellation.
    cleanup: Choice,
    /// Echo cancellation mode and chosen device name, used to decide whether hotplug should reopen.
    echo: MicEcho,
    input_device: String,
    /// Set by `IMMNotificationClient` or SDL audio hotplug events when capture should reopen.
    reopen_requested: Arc<std::sync::atomic::AtomicBool>,
}

impl Microphone {
    fn new(shared: Arc<Shared>, gain: u32, cleanup: Choice, echo: MicEcho, input_device: &str) -> Self {
        let (sender, packets) = sync_channel(4);
        Self {
            stream: None,
            _capture: None,
            #[cfg(windows)]
            voice: Voice::None,
            #[cfg(windows)]
            _default_watch: None,
            shared,
            sender,
            packets,
            gain,
            cleanup,
            echo,
            input_device: input_device.trim().to_owned(),
            reopen_requested: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Marks the microphone for reopen after an SDL audio hotplug event when it uses a named
    /// device, `MicEcho::Auto`/AEC, or its active SDL stream became detached.
    pub fn note_audio_devices_changed(&mut self) {
        let detached = self.stream.is_some_and(|s| {
            // SAFETY: `s` is a live SDL audio stream owned by `self`.
            unsafe { SDL_GetAudioStreamDevice(s.as_ptr()).0 == 0 }
        });
        if detached || !self.input_device.is_empty() || self.echo != MicEcho::Off {
            self.reopen_requested.store(true, Ordering::Release);
        }
    }

    /// Returns whether audio endpoint hotplug asked to reopen this microphone.
    pub fn take_reopen_requested(&self) -> bool {
        self.reopen_requested.swap(false, Ordering::AcqRel)
    }

    /// Opens the microphone with echo cancellation as `echo` asks, where this system has it. On
    /// Windows the echo canceller opens on a thread of its own, so the caller (the render thread,
    /// when the microphone is turned on mid-stream) never waits for it: [`Self::poll`] takes its
    /// answer. `gain` is "Microphone gain" in percent; `cleanup` is Noise suppression and
    /// Automatic gain.
    pub fn open(shared: Arc<Shared>, echo: MicEcho, gain: u32, cleanup: Choice, input_device: &str) -> Result<Self, String> {
        // macOS TCC choke point: every microphone open (default, chosen device, settings toggle
        // reopening through here) asks AVFoundation first, so a denial says where to allow
        // Nightjar instead of SDL's bare "could not open".
        #[cfg(target_os = "macos")]
        if let Err(error) = macos_microphone_gate() {
            return Err(error);
        }
        let chosen = input_device.trim();
        if !chosen.is_empty() {
            let devices = recording_devices();
            if let Some(id) = resolve_recording_device(chosen, &devices) {
                eprintln!("nightjar: the microphone records from chosen device {chosen:?}");
                let mut microphone = Self::new(shared, gain, cleanup, echo, chosen);
                microphone.start_sdl(id)?;
                if named_device_loses_echo(chosen, echo) {
                    eprintln!("nightjar: the microphone records from chosen device {chosen:?} as-is: no echo cancellation on a named device");
                    without_echo_cancellation(&microphone.shared, tr("No echo cancellation: a chosen microphone device is recorded as-is. Choose the system default microphone to have echo cancellation where this system offers it.").to_owned());
                }
                return Ok(microphone);
            }
            eprintln!("nightjar: microphone {chosen:?} not found; falling back to system default");
        }
        #[cfg(windows)]
        if echo != MicEcho::Off {
            return Self::open_voice(shared, echo, gain, cleanup, chosen);
        }
        let wanted = cfg!(target_os = "linux") && echo.wanted(false);
        let devices = if wanted { recording_devices() } else { Vec::new() };
        let names: Vec<String> = devices.iter().map(|(_, name)| name.clone()).collect();
        let mut microphone = Self::new(shared, gain, cleanup, echo, chosen);
        match plan(wanted, false, &names) {
            Source::EchoCanceller(index) => {
                let (id, name) = &devices[index];
                eprintln!("nightjar: the microphone records from {name:?}, the echo-cancel source");
                microphone.start_sdl(*id)?;
                return Ok(microphone);
            }
            Source::Default if wanted => {
                eprintln!("nightjar: the microphone is sent without echo cancellation: no echo-cancel source (PipeWire's libpipewire-module-echo-cancel or PulseAudio's module-echo-cancel)");
                without_echo_cancellation(&microphone.shared, tr("No echo cancellation: this system has no echo-cancel source. Load PipeWire’s or PulseAudio’s echo-cancel module to have one.").to_owned());
            }
            Source::Default if echo.wanted(false) => {
                // No system echo canceller on this platform (macOS): the default microphone is
                // recorded as-is, and that is said, never silent (Android's AEC3 has no desktop
                // equivalent here yet: it needs the playout as its reference).
                eprintln!("nightjar: the microphone is sent without echo cancellation: this platform has no system echo canceller for the default microphone");
                without_echo_cancellation(&microphone.shared, tr("No echo cancellation: the default microphone is recorded as-is on this system.").to_owned());
            }
            Source::Default | Source::VoiceCapture => {}
        }
        microphone.start_sdl(SDL_AUDIO_DEVICE_DEFAULT_RECORDING)?;
        Ok(microphone)
    }

    /// Takes the answer of the echo canceller's opening (Windows): it runs from now on, or the
    /// plain microphone starts. Call before reading `packets`; an error ends the microphone.
    pub fn poll(&mut self) -> Result<(), String> {
        #[cfg(windows)]
        if let Voice::Opening(answer) = &self.voice {
            match answer.try_recv() {
                Ok(Opened::Voice(voice, failed)) => self.voice = Voice::Running { _capture: voice, failed },
                Ok(Opened::Plain(why)) => {
                    self.voice = Voice::None;
                    if let Some(why) = why {
                        without_echo_cancellation(&self.shared, crate::strings::trf("Echo cancellation could not start: {}. The microphone is sent without it.", &[&why]));
                    } else if self.echo == MicEcho::Auto && self._default_watch.is_none() {
                        self._default_watch = super::voice_capture::DefaultAudioWatch::start(
                            self.reopen_requested.clone(),
                            self.shared.waker(),
                        );
                    }
                    self.start_sdl(SDL_AUDIO_DEVICE_DEFAULT_RECORDING)?;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.voice = Voice::None;
                    return Err("The microphone's echo cancellation ended before it started.".into());
                }
            }
        }
        #[cfg(windows)]
        if let Voice::Running { failed, .. } = &self.voice
            && let Ok(error) = failed.try_recv() {
                // Windows' canceller can fail long after it opened (0x87CC000A): the plain
                // microphone goes on, and the toast says the echo cancellation is gone.
                eprintln!("nightjar: Windows' echo cancellation stopped ({error}); the microphone is sent without it");
                self.voice = Voice::None;
                self.shared.notify(Notice::EchoCancelOff(crate::strings::trf("Echo cancellation stopped: {}. The microphone is sent without it.", &[&error])));
                self.start_sdl(SDL_AUDIO_DEVICE_DEFAULT_RECORDING)?;
            }
        Ok(())
    }

    #[cfg(windows)]
    fn open_voice(shared: Arc<Shared>, echo: MicEcho, gain: u32, cleanup: Choice, chosen: &str) -> Result<Self, String> {
        let mut microphone = Self::new(shared.clone(), gain, cleanup, echo, chosen);
        let (answer, opening) = std::sync::mpsc::channel();
        let sender = microphone.sender.clone();
        let reopen_requested = microphone.reopen_requested.clone();
        let spawned = std::thread::Builder::new().name("nightjar-mic-open".into()).spawn(move || {
            let wanted = echo.wanted(echo == MicEcho::Auto && super::voice_capture::private_output());
            let opened = if plan(wanted, true, &[]) == Source::VoiceCapture {
                match Self::start_voice(shared.clone(), sender, gain, cleanup, reopen_requested) {
                    Ok((voice, failed)) => Opened::Voice(voice, failed),
                    Err(error) => {
                        eprintln!("nightjar: Windows' echo cancellation cannot run ({error}); the microphone is sent without it");
                        Opened::Plain(Some(error))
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
                eprintln!("nightjar: Windows' echo cancellation cannot start a thread ({error}); the microphone is sent without it");
                without_echo_cancellation(&microphone.shared, crate::strings::trf("Echo cancellation could not start: {}. The microphone is sent without it.", &[&error]));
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
        sender: SyncSender<Vec<u8>>,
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
                Ok(packet) => {
                    if sender.try_send(packet).is_ok() {
                        frames_shared.wake();
                    }
                    true
                }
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
            if cleanup.noise_suppression { "on" } else { "off" },
            if cleanup.auto_gain { "on" } else { "off" },
        );
        Ok((voice, failed))
    }

    /// Records `device` through SDL into `packets`.
    fn start_sdl(&mut self, device: SDL_AudioDeviceID) -> Result<(), String> {
        let dsp = MicDsp::new(self.cleanup, 48000);
        if dsp.is_some() {
            eprintln!(
                "nightjar: the microphone runs with{}{}{} (adds {:.2} ms)",
                if self.cleanup.noise_suppression { " noise suppression" } else { "" },
                if self.cleanup.noise_suppression && self.cleanup.auto_gain { " and" } else { "" },
                if self.cleanup.auto_gain { " automatic gain" } else { "" },
                super::mic_dsp::delay_samples(self.cleanup) as f64 / 48.0,
            );
        }
        let mut capture = Box::new(Capture {
            encoder: Encoder::new(48000)?,
            sender: self.sender.clone(),
            shared: self.shared.clone(),
            failed: false,
            dsp,
            gain: self.gain,
        });
        let spec = SDL_AudioSpec {
            format: SDL_AUDIO_F32,
            channels: 1,
            freq: 48000,
        };
        let stream = unsafe {
            SDL_OpenAudioDeviceStream(
                device,
                &spec,
                Some(record),
                (&mut *capture as *mut Capture).cast(),
            )
        };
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
        let choice = Choice { noise_suppression: true, auto_gain: true };
        let (mut sent, mut twin) = (MicDsp::new(choice, 48000).unwrap(), MicDsp::new(choice, 48000).unwrap());
        let mut seed = 1u32;
        for frame in 0..100 {
            let recorded: [f32; 480] = std::array::from_fn(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let t = (frame * 480 + i) as f32 / 48000.0;
                (std::f32::consts::TAU * 220.0 * t).sin() * 0.05 + ((seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0) * 0.01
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
        assert_eq!(plain, recorded, "both off: the frame goes to Opus as recorded");
        clean(&mut plain, None, 200).unwrap();
        let mut doubled = recorded;
        apply_gain(&mut doubled, 200);
        assert_eq!(plain, doubled);
    }

    #[test]
    fn a_processor_failure_ends_the_frame_before_opus() {
        let mut dsp = MicDsp::new(Choice { noise_suppression: true, auto_gain: false }, 16000).unwrap();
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
        assert_eq!(unsafe { opus_encoder_ctl(encoder.0.as_ptr(), request, &mut value as *mut i32) }, 0);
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
                (1..=100).map(|k| (std::f32::consts::TAU * 160.0 * k as f32 * t).sin() * 0.05 / k as f32).sum()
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
        let mut decoded = [0.0; 480];
        assert_eq!(decoder.decode(Some(&packet), &mut decoded), 480);
    }

    #[test]
    fn echo_cancellation_picks_the_system_canceller_or_says_there_is_none() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let plain = names(&["Built-in Audio Analog Stereo", "USB Microphone"]);
        let pipewire = names(&["Built-in Audio Analog Stereo", "Echo-Cancel Source"]);
        let pulse = names(&["Built-in Audio Analog Stereo (echo cancelled with Built-in Audio Analog Stereo)"]);
        assert_eq!(plan(true, true, &[]), Source::VoiceCapture, "Windows: the Voice Capture DSP");
        assert_eq!(plan(false, true, &[]), Source::Default, "off, or automatic with headphones");
        assert_eq!(plan(true, false, &pipewire), Source::EchoCanceller(1));
        assert_eq!(plan(true, false, &pulse), Source::EchoCanceller(0));
        assert_eq!(plan(true, false, &plain), Source::Default, "no echo-cancel source: none, said in the log");
        assert_eq!(plan(false, false, &pipewire), Source::Default, "off records the default device as it is");
    }

    #[test]
    fn a_microphone_without_the_asked_echo_cancellation_says_so_once_a_stream() {
        let shared = Shared::new(Arc::new(|| {}), 2);
        without_echo_cancellation(&shared, "first".into());
        without_echo_cancellation(&shared, "again, the microphone turned on a second time".into());
        let notices = std::mem::take(&mut *shared.notices.lock().unwrap());
        assert!(matches!(&notices[..], [Notice::EchoCancelOff(text)] if text == "first"), "one toast a stream");
        let next = Shared::new(Arc::new(|| {}), 2);
        without_echo_cancellation(&next, "next stream".into());
        assert_eq!(next.notices.lock().unwrap().len(), 1, "the next stream says it again");
    }

    #[test]
    fn a_named_microphone_that_is_no_echo_cancel_source_loses_the_asked_echo_cancellation() {
        assert!(named_device_loses_echo("USB Microphone", MicEcho::On));
        assert!(named_device_loses_echo("USB Microphone", MicEcho::Auto));
        assert!(!named_device_loses_echo("USB Microphone", MicEcho::Off), "off asks for none");
        assert!(!named_device_loses_echo("Echo-Cancel Source", MicEcho::On), "the chosen echo-cancel source cancels");
        assert!(!named_device_loses_echo("", MicEcho::On), "the default device takes the system path");
    }

    #[test]
    fn microphone_only_runs_without_echo_cancellation_whatever_the_setting() {
        for setting in [MicEcho::Auto, MicEcho::On, MicEcho::Off] {
            assert_eq!(echo_for(true, setting), MicEcho::Off, "{setting:?}");
            assert_eq!(echo_for(false, setting), setting, "a stream keeps the setting");
        }
    }

    #[test]
    fn a_canceller_failing_while_it_runs_is_handed_to_poll_not_ended_as_a_microphone_failure() {
        let shared = Shared::new(Arc::new(|| {}), 2);
        let (fail, failed) = std::sync::mpsc::channel();
        canceller_failed(&fail, &shared, "0x87CC000A".into());
        assert_eq!(failed.try_recv().as_deref(), Ok("0x87CC000A"));
        assert!(shared.notices.lock().unwrap().is_empty(), "no MicrophoneFailed: poll reopens the plain microphone");
        drop(failed);
        canceller_failed(&fail, &shared, "after the microphone went".into());
    }

    #[test]
    fn automatic_echo_cancellation_stays_off_only_for_headphones() {
        assert_eq!(MicEcho::default(), MicEcho::Auto, "on by default with the microphone, as on Android");
        assert!(MicEcho::Auto.wanted(false) && !MicEcho::Auto.wanted(true));
        assert!(MicEcho::On.wanted(true) && !MicEcho::Off.wanted(false));
    }
}
