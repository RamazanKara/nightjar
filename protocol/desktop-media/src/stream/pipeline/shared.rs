//! Shared stream pipeline state exchanged between worker threads and the UI thread:
//! decoded picture queues, UI notices, atomic counters, GPU device handles and session events.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::{GuardedList, lock};
use crate::hosts::Waker;
use crate::media::Picture;
use nightjar_core::control::ControlEvent;
use nightjar_core::http::native_api::session::GameTarget;
use nightjar_core::route::WaitingFor;
use nightjar_core::session::{Listener, Stage, VideoSetup};

use crate::stream::macos_vt::VtAcceleration;

/// Decoder name and VideoToolbox status published together by the pipeline.
#[derive(Clone, Debug, Default)]
pub(in crate::stream) struct DecoderDescription {
    pub name: String,
    pub vt_acceleration: Option<VtAcceleration>,
}

impl Shared {
    #[cfg(target_os = "ios")]
    pub(in crate::stream) fn changing_microphone(&self) {
        // Only the UI thread changes the session and opens/closes SDL input.
        // Its next mobile tick forwards any route news before starting the timer.
        self.microphone_changed_us
            .store(u64::MAX, Ordering::Release);
    }

    #[cfg(target_os = "ios")]
    pub(in crate::stream) fn microphone_route_forwarded(&self) {
        if self.microphone_changed_us.load(Ordering::Relaxed) == u64::MAX {
            self.microphone_changed_us
                .store(nightjar_core::session::now_us().max(1), Ordering::Release);
        }
    }

    pub(in crate::stream) fn set_decoder(
        &self,
        name: String,
        vt_acceleration: Option<VtAcceleration>,
    ) {
        *lock(&self.decoder) = DecoderDescription {
            name,
            vt_acceleration,
        };
    }

    pub(super) fn clear_vt_decoder(&self) {
        let mut decoder = lock(&self.decoder);
        if decoder.vt_acceleration.is_some() {
            *decoder = DecoderDescription::default();
        }
    }
}

/// A decoded picture waiting to be shown.
pub struct Decoded {
    pub picture: Picture,
    pub setup: VideoSetup,
    pub rtp: u32,
    /// The host's frame number.
    pub number: u32,
    /// The frame's first packet arrived (session clock, µs).
    pub receive_us: u64,
    /// The frame was complete and queued for decoding.
    pub enqueue_us: u64,
    /// The frame went to the decoder.
    pub input_us: u64,
    /// Decoding finished; the picture can be shown from here on.
    pub ready_us: u64,
    /// Host processing latency in 1/10 ms (0 when the host does not report it).
    pub host_latency: u16,
    /// Host capture-start timestamp in microseconds (capture-timing extension), 0 when absent.
    pub capture_start_host_us: u64,
    /// How early decode went for this frame: 0 off or not PyroWave, 1 early, 2 fell back to
    /// decoding the whole frame (the timing CSV's `early`).
    pub early: u8,
    /// When its first block was decoded, before the frame completed (session clock, µs); 0
    /// unless `early` is 1.
    pub first_block_us: u64,
    /// The part of the picture that is the stream, without an encoder's alignment padding, as
    /// `Streaming::pump` works it out when the picture arrives; None for the whole picture.
    pub visible: Option<(i32, i32)>,
}

/// How many bytes the last frames took, by their number, for frame generation (`frame_gen`) and the
/// pointer's refreshes (`pointer_refresh`), which know repeats by them.
#[derive(Debug, Default)]
pub struct FrameSizes([AtomicU64; 16]);

impl FrameSizes {
    pub fn note(&self, number: u32, bytes: usize) {
        let value = u64::from(number) << 32 | bytes.min(u32::MAX as usize) as u64;
        self.0[number as usize % self.0.len()].store(value, Ordering::Relaxed);
    }

    /// 0 when it is not known any more.
    pub fn of(&self, number: u32) -> u32 {
        let value = self.0[number as usize % self.0.len()].load(Ordering::Relaxed);
        if (value >> 32) as u32 == number {
            value as u32
        } else {
            0
        }
    }
}

/// Something the UI should know about.
pub enum Notice {
    Reconnecting(usize),
    /// The next attempt waits for this first.
    WaitingFor(WaitingFor),
    Stage(Stage),
    /// The PC holds the start back until this is done.
    StartWaits(nightjar_core::connect::join_wait::StartWait),
    Started,
    Terminated(i32),
    Control(ControlEvent),
    /// The stream is decoded in software from here on: a toast, and a badge for a few seconds.
    DecoderFallback(String),
    /// Hardware still decodes the stream, but another decoder or on a longer way: a toast only.
    DecoderChanged(String),
    /// Automatic's GPU check left this stream to FFmpeg: a toast, always shown once.
    NativeFallback(String),
    /// The GPU PyroWave decoder broke, or a decoder kept failing with no picture; the stream
    /// ends with this message (nothing falls back).
    DecoderFailed(String),
    /// A D3D11 device reset/removal stopped decoding on the renderer device; Windows recovers it.
    RenderDeviceLost(String),
    /// HDR peak measurement stopped after repeated histogram read-back failures; the
    /// stream goes on with the static peak, and the text says so.
    HistogramFailed(String),
    MicrophoneFailed(String),
    /// The microphone runs, without the echo cancellation its setting asked for; the text says why.
    EchoCancelOff(String),
    /// Audio passthrough was asked for, but the PC sends Opus; the stream plays on with a message.
    PassthroughOpus,
    /// A requested Hi-Res PCM rate (> 48 kHz) could not be used; the stream plays another format.
    HiResFallback {
        requested_hz: u32,
        actual_hz: u32,
        opus: bool,
    },
    /// The PC started the stream after a setup fallback (`<clientWarning>`); shown once.
    LaunchWarning(nightjar_core::http::LaunchWarning),
    Clipboard(Result<Option<String>, String>),
    /// An image sent to the PC (`None`) or taken from it, ready for the clipboard here; the
    /// error is the text to show.
    ClipboardImage(Result<Option<crate::clipboard::Prepared>, String>),
    /// Background HTTPS/file-staging result for live automatic clipboard sync.
    ClipboardSyncAsync(super::super::clipboard_sync::AsyncDone),
    /// Keyboard layout read off the UI thread.
    KeyboardLayout(Option<rubylight_protocol::keyboard_layout::KeyboardLayout>),
    ServerCommand(Result<Vec<u8>, String>),
    /// The host's answer to opening its menu; the error is the text to show.
    HostMenu(Result<(), String>),
    /// The PC's night mode and headphone surround, read or changed from the stream controls.
    HostAudio(super::super::menu_extras::AudioAnswer),
    /// What this device's output is now, for Spatial sound.
    SpatialSound(super::super::spatial_sound::Look),
    /// Couch Party Audio state read or written over the native API.
    PartyAudio(super::super::party_audio::PartyAudioAnswer),
    /// The guests of this device's game, read or changed.
    Guests(super::super::guests::GuestsAnswer),
    Bitrate {
        requested: u32,
        result: Result<u32, String>,
    },
    AdaptiveBitrate(Result<(u32, u32), String>),
    /// A Foundation PC turned its own bitrate controller on; None when it has none.
    HostAbr(Result<Option<nightjar_core::http::foundation::AbrConfigured>, String>),
    /// A Foundation PC's answer to a network report; None when the report failed.
    HostAbrAction(Option<nightjar_core::http::foundation::AbrAction>),
    /// A step of the stream doctor's bitrate trial came back.
    HealthTrial(super::super::doctor::TrialOutcome, bool),
    /// The Stream Doctor's read of the host's doctor, or the host's answer to a remedy.
    Doctor(super::super::doctor_v2::Answer),
    /// The network watcher saw this device change networks; true when it came back after the
    /// route toward the PC was gone (`NetworkLost`).
    NetworkChanged(nightjar_core::session::NetworkHint, bool),
    /// The network watcher lost the route toward the PC.
    NetworkLost,
    /// The host's hardware readings for the overlay, answering poll `generation`.
    HardwareMetrics {
        generation: u32,
        result: Result<nightjar_core::http::HardwareMetrics, nightjar_core::http::HostApiError>,
    },
    /// A client start or end command failed or did not finish; the text is the short notice.
    ClientCommand(String),
    /// The game started without a USB device that comes along; the text says which and why.
    UsbMissing(String),
}

#[derive(Default)]
pub struct Counters {
    pub decoded: AtomicU64,
    pub decode_errors: AtomicU64,
    /// Pictures dropped because a newer one was ready before they were shown.
    pub replaced: AtomicU64,
    /// Cumulative decode duration (µs) and sample count (one per decoded picture on
    /// FFmpeg/PyroWave/VA-API/V4L2/VideoToolbox, one per submitted AU on native Vulkan/D3D12VA),
    /// updated and snapshotted together under a single lock so reporting windows never split a
    /// duration from its sample count across decoder transitions or AV1 multi-picture AUs.
    decode_totals: Mutex<(u64, u64)>,
    /// How long the chip decodes, where the decoder hands its pictures on before their end.
    pub chip: super::chip_time::ChipTimes,
    /// The header's processing times (100 us units) of the received frames that carried one, and
    /// how many did: the overlay's Host processing, counted like Artemis does, before any decode.
    pub host_latency_total: AtomicU64,
    pub host_latency_frames: AtomicU64,
    /// Video payload bytes of the frames handed to the decoder: the overlay's Mbps.
    pub video_bytes: AtomicU64,
    /// PyroWave early decode: frames whose blocks were decoded while they arrived, frames
    /// whose chunks did not match and decoded whole, and the time spent decoding chunks.
    pub early_frames: AtomicU64,
    pub early_fallbacks: AtomicU64,
    pub early_us_total: AtomicU64,
    pub audio_dropped: AtomicU64,
    /// Audio waiting in SDL's stream at the last packet, in microseconds.
    pub audio_queued_us: AtomicU64,
    /// Times the device ran dry and silence was added.
    pub audio_underruns: AtomicU64,
    /// Packets' time filled with Opus concealment: lost, or late for the device.
    pub audio_concealed: AtomicU64,
    /// The stream's sound has no output here: none could be opened, or the one it had is gone.
    pub audio_no_output: std::sync::atomic::AtomicBool,
    /// Output channels, 0 without an audio device.
    pub audio_channels: AtomicU64,
    /// Active audio codec (`rubylight_protocol::audio_ext::CODEC_*`, 0 while unknown).
    pub audio_codec: AtomicU8,
    /// Active audio sample rate in Hz (e.g. 48000).
    pub audio_sample_rate: AtomicU32,
    /// Active audio sample bit depth (16 for s16le PCM, 32 for f32 decoded Opus; 0 while unknown).
    pub audio_bit_depth: AtomicU8,
    /// Live Hi-Res PCM rate status reported by the PC (`0` = none/unknown, `1` = exact, `2` = converted).
    pub audio_hires_status: AtomicU8,
    /// Cumulative received audio payload bytes (wire packets handed to the audio renderer).
    pub audio_bytes: AtomicU64,
}

impl Counters {
    /// Accumulates one decode duration (µs) and increments the decode sample count together under
    /// a single lock so reporting windows always snapshot matching `(total_us, samples)` pairs
    /// across every decoder path and mid-stream fallback.
    pub fn record_decode_us(&self, us: u64) {
        let mut totals = self.decode_totals.lock().unwrap_or_else(|e| e.into_inner());
        totals.0 = totals.0.saturating_add(us);
        totals.1 = totals.1.saturating_add(1);
    }

    /// Returns a consistent `(decode_us_total, decode_samples)` snapshot.
    pub fn decode_totals(&self) -> (u64, u64) {
        *self.decode_totals.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts one received frame's header processing time; frames without one are not counted.
    pub fn count_host_latency(&self, units: u16) {
        if units != 0 {
            self.host_latency_total
                .fetch_add(u64::from(units), Ordering::Relaxed);
            self.host_latency_frames.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub struct Shared {
    pub fps_millihz: AtomicU32,
    pub decode_window: Mutex<DecodeWindow>,
    pub host_client: Mutex<Option<Arc<nightjar_core::http::HostClient>>>,
    /// The launch reply identifies this stream's game, even after a Home poll finds another.
    pub game_target: Mutex<(bool, Option<GameTarget>)>,
    /// The launch reply says that this stream shows the PC's desktop, not a game.
    pub desktop: std::sync::atomic::AtomicBool,
    pub frames: Mutex<VecDeque<Decoded>>,
    pub frame_sizes: FrameSizes,
    /// The pacer's queue (`Pacer::with_backlog`), reachable from the decoder thread for `evict_oldest`.
    pub pacer_backlog: Arc<Mutex<VecDeque<super::super::present::Pending>>>,
    pub notices: Mutex<Vec<Notice>>,
    /// Why the last failed attempt of an automatic recovery failed, for the message when the
    /// recovery gives up (`connect::recovery_gave_up`).
    pub last_failure: Mutex<Option<String>>,
    /// Why the PC ended the stream, when the session already asked it ([`Listener::host_failure`]):
    /// the end's message does not ask again.
    pub host_reason: Mutex<Option<String>>,
    /// The game another device plays, which this start would close: named in the question.
    pub replaces: Mutex<Option<nightjar_core::http::PlayingOn>>,
    /// The named game and generation for this particular replacement question.
    pub pause_offer: Mutex<Option<nightjar_policy::quick_suspend::PauseOffer>>,
    /// The connect attempt whose listener may still end the stream; changed only with
    /// `notices` locked, so a late termination of an earlier attempt is dropped, not queued.
    attempt: AtomicU32,
    pub(in crate::stream) decoder: Mutex<DecoderDescription>,
    pub native_fallback: std::sync::atomic::AtomicBool,
    /// The coded size of a packed full chroma stream whose pictures are rebuilt from memory
    /// (`packed_from_memory`), for the stream doctor.
    pub packed_from_memory: Mutex<Option<(i32, i32)>>,
    pub controller_audio: GuardedList<std::sync::Weak<Mutex<crate::controller_audio::Playback>>>,
    pub counters: Counters,
    /// Most pictures held before the oldest is dropped.
    pub queue_limit: usize,
    /// The pacer schedules by host times ("PC's frame times") and holds pictures until due.
    pub host_times: std::sync::atomic::AtomicBool,
    /// Client roaming's network watcher while a session runs; dropping it stops it.
    pub roam_watch: Mutex<Option<crate::network::RoamWatch>>,
    /// Sessions whose connect attempt stopped for them (a recovery that gave up, a launch that
    /// waited too long for the previous session): the app takes these and joins them before the
    /// renderer goes.
    pub teardowns: Mutex<Vec<super::super::Teardown>>,
    /// The toast that the microphone runs without the echo cancellation asked for was shown.
    pub echo_cancel_noted: std::sync::atomic::AtomicBool,
    /// A microphone failure was already told this stream: producers retry a dead microphone and
    /// must not re-toast the same failure per attempt. Set where the notice is consumed
    /// (`notices.rs`), reset by construction: a `Shared` is made per stream, like the echo flag.
    pub mic_failed_noted: std::sync::atomic::AtomicBool,
    /// Deferred USB capability check (`usb_ask`) so slow hosts never delay the first video frame.
    pub usb_pending: std::sync::atomic::AtomicBool,
    pub usb_native: Mutex<Option<Result<nightjar_core::http::NativeCapabilities, String>>>,
    /// The devices that were attached before the launch, for the stream to go on with.
    pub usb_ahead: Mutex<Option<crate::usb::Panel>>,
    /// When the last of the pictures in a row the presenter could not show was ready (session
    /// clock, us; 0 for none): the decoder that made it gives way (`Decoder::presenter_refused`).
    pub present_refused: AtomicU64,
    /// Latched true when a decoder thread observes `VK_ERROR_DEVICE_LOST` on the shared GPU
    /// device, so stream exit or post-exit teardown always triggers renderer recovery even if
    /// another exit won `Streaming::exit` first.
    pub render_device_lost: Arc<std::sync::atomic::AtomicBool>,
    /// Monotonic counter incremented on `SDL_EVENT_AUDIO_DEVICE_ADDED`/`REMOVED` so the audio
    /// thread reopens hotplugged or recovered output streams without waiting for restart.
    pub audio_devices_changed: AtomicU64,
    /// Another sound output picked during the stream, by the name the pickers list it under (empty:
    /// the system's default), until the audio thread has moved the sound there.
    pub audio_output_picked: Mutex<Option<String>>,
    /// What "Sound buffer: Automatic" settled on, and the way the sound takes
    /// (`audio_memory::way`), until the app has kept it with the PC.
    pub sound_settled: Mutex<Option<(String, nightjar_policy::audio_memory::Settled)>>,
    /// The output places the stream's surround around the player right now (Spatial sound).
    pub sound_placed: Arc<std::sync::atomic::AtomicBool>,
    /// Recheck that RemoteIO is pulling promptly after SDL opens or closes the iOS microphone.
    #[cfg(target_os = "ios")]
    pub microphone_changed_us: AtomicU64,
    /// The stream ends into a reconnect (`Streaming::keep_decoder_for_reconnect`): the decoder's
    /// device and codec context are kept for the session that follows it, when they serve it
    /// (`Decoder::cleanup`).
    pub keep_decoder: std::sync::atomic::AtomicBool,
    /// "Mute in background": the window is not focused, and the audio plays silence
    /// (`Streaming::audio_follows_focus`, `Playout::set_muted`).
    pub background_muted: std::sync::atomic::AtomicBool,
    /// Since when (`now_us`) "Mute in background" leaves the sound output without use, 0 while it
    /// is in use. After a moment the stream closes it for others
    /// (`Audio::follow_background`).
    pub output_unused_us: AtomicU64,
    /// Local stream playback gain stored as `f32::to_bits()` in `0.0..=1.0` (default `1.0`).
    pub stream_gain: Arc<AtomicU32>,
    /// Local stream quick-mute toggle (independent of background/host mute).
    pub stream_muted: Arc<std::sync::atomic::AtomicBool>,
    /// Enable lock-free PCM tap into `audio_haptics_ring` for Audio-to-Haptics synthesis.
    pub audio_haptics_enabled: std::sync::atomic::AtomicBool,
    /// Lock-free SPSC stereo PCM ring feeding `nightjar_policy::audio_haptics::AudioHapticsDsp`.
    pub audio_haptics_ring: Arc<nightjar_policy::audio_haptics::SpscPcmRing>,
    waker: Waker,
}

#[derive(Default)]
pub struct DecodeWindow {
    pub record_loss_milli: u64,
    pub record_samples: u32,
    pub samples: u32,
    pub late: u32,
    pub first_us: u64,
    pub last_us: u64,
    pub decoder_queue_us: u64,
}

impl Shared {
    pub fn quit_target(&self) -> Result<Option<GameTarget>, nightjar_core::http::Error> {
        let (targeted, game) = lock(&self.game_target).clone();
        if targeted && game.is_none() {
            return Err(nightjar_core::http::Error::Status {
                code: 409,
                message: crate::strings::tr("The running app changed").into(),
            });
        }
        Ok(game)
    }

    /// The devices that were attached before the launch. A PC that takes none after all gives them back at once.
    pub fn take_usb_ahead(&self, offer: crate::usb::Offer) -> Option<crate::usb::Panel> {
        let ahead = lock(&self.usb_ahead).take();
        ahead.filter(|_| offer.availability.is_supported())
    }

    pub fn new(waker: Waker, queue_limit: usize) -> Arc<Self> {
        Arc::new(Self {
            fps_millihz: AtomicU32::new(60_000),
            decode_window: Mutex::new(DecodeWindow::default()),
            host_client: Mutex::new(None),
            game_target: Mutex::new((true, None)),
            desktop: std::sync::atomic::AtomicBool::new(false),
            frames: Mutex::new(VecDeque::new()),
            frame_sizes: FrameSizes::default(),
            pacer_backlog: Default::default(),
            notices: Mutex::new(Vec::new()),
            last_failure: Mutex::new(None),
            host_reason: Mutex::new(None),
            replaces: Mutex::new(None),
            pause_offer: Mutex::new(None),
            attempt: AtomicU32::new(0),
            decoder: Mutex::default(),
            native_fallback: std::sync::atomic::AtomicBool::new(false),
            packed_from_memory: Mutex::new(None),
            controller_audio: GuardedList::new(),
            counters: Counters::default(),
            queue_limit,
            host_times: std::sync::atomic::AtomicBool::new(false),
            roam_watch: Mutex::new(None),
            teardowns: Mutex::new(Vec::new()),
            echo_cancel_noted: std::sync::atomic::AtomicBool::new(false),
            mic_failed_noted: std::sync::atomic::AtomicBool::new(false),
            usb_pending: std::sync::atomic::AtomicBool::new(false),
            usb_native: Mutex::new(None),
            usb_ahead: Mutex::new(None),
            present_refused: AtomicU64::new(0),
            render_device_lost: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            audio_devices_changed: AtomicU64::new(0),
            audio_output_picked: Mutex::new(None),
            sound_settled: Mutex::new(None),
            sound_placed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(target_os = "ios")]
            microphone_changed_us: AtomicU64::new(0),
            keep_decoder: std::sync::atomic::AtomicBool::new(false),
            background_muted: std::sync::atomic::AtomicBool::new(false),
            output_unused_us: AtomicU64::new(0),
            stream_gain: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            stream_muted: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            audio_haptics_enabled: std::sync::atomic::AtomicBool::new(false),
            audio_haptics_ring: Arc::new(nightjar_policy::audio_haptics::SpscPcmRing::new()),
            waker,
        })
    }

    /// Clones the SDL main-loop wake callback for background input/audio workers.
    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.waker.clone()
    }

    /// Frees a GPU plane set when the decoder has none: the oldest picture still waiting for the
    /// presenter goes, first from the pacer (which, scheduling by host times, can hold many
    /// pictures that are not due yet, all older than those in `frames`), then from `frames`. The
    /// frame being decoded is not queued yet, so it is never the one dropped. True if a picture
    /// was dropped.
    pub fn evict_oldest(&self) -> bool {
        let pending = lock(&self.pacer_backlog).pop_front();
        let dropped = pending
            .map(|p| p.decoded)
            .or_else(|| lock(&self.frames).pop_front());
        if dropped.is_some() {
            self.counters.replaced.fetch_add(1, Ordering::Relaxed);
        }
        dropped.is_some()
    }

    /// Counts how the frame's blocks were decoded (see `Decoded::early`); returns the `early` code.
    pub(super) fn count_source(&self, source: super::super::pyrowave::Source) -> u8 {
        match source {
            super::super::pyrowave::Source::Frame => 0,
            super::super::pyrowave::Source::Early => {
                self.counters.early_frames.fetch_add(1, Ordering::Relaxed);
                1
            }
            super::super::pyrowave::Source::Fallback => {
                if self
                    .counters
                    .early_fallbacks
                    .fetch_add(1, Ordering::Relaxed)
                    == 0
                {
                    eprintln!(
                        "nightjar: PyroWave: early chunks did not match the frame, decoding it whole (counted, not repeated)"
                    );
                }
                2
            }
        }
    }

    pub fn notify(&self, notice: Notice) {
        if matches!(notice, Notice::RenderDeviceLost(_)) {
            self.render_device_lost.store(true, Ordering::Release);
        }
        lock(&self.notices).push(notice);
        self.wake();
    }

    /// A failed attempt is being retried: its notices are dropped, and so is anything its
    /// listener sends from now on.
    pub fn next_attempt(&self) {
        let mut notices = lock(&self.notices);
        self.attempt.fetch_add(1, Ordering::SeqCst);
        notices.clear();
    }

    /// Queues `notice` if it comes from the current connect attempt; false if it was dropped.
    fn notify_from(&self, attempt: u32, notice: Notice) -> bool {
        {
            let mut notices = lock(&self.notices);
            if self.attempt.load(Ordering::SeqCst) != attempt {
                return false;
            }
            if matches!(notice, Notice::RenderDeviceLost(_)) {
                self.render_device_lost.store(true, Ordering::Release);
            }
            notices.push(notice);
        }
        self.wake();
        true
    }

    pub fn wake(&self) {
        (self.waker)();
    }

    /// Queues a picture holding a surface of the hardware decoder's fixed pool, which has spares
    /// for `limit` waiting pictures ([`super::ffmpeg::pool_waiting`]). Should more wait all the same, the pacer's
    /// oldest held picture is made due now, so the presenter shows it early and frees its surface
    /// instead of the decoder failing the next frame. With every pacer picture due already, the
    /// pacer's oldest goes; with none in the pacer, the oldest queued one.
    pub(super) fn queue_pooled(&self, decoded: Decoded, limit: usize) {
        self.enqueue(decoded, Some(limit));
    }

    /// The pictures waiting for the presenter, in its queue and in the pacer.
    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        let frames = lock(&self.frames);
        frames.len() + lock(&self.pacer_backlog).len()
    }

    /// Queues a picture for the presenter, which loses the oldest past the queue's limit, and wakes
    /// it when the queue was empty. A picture that joins others needs no wake of its own: the
    /// presenter takes the whole queue under this lock (`Streaming::pump`) after each wake it
    /// gets, and the wake of the picture that found the queue empty is sent (below) after that
    /// picture is in it, so it takes this one too. A wake that comes after the presenter already
    /// took the picture only finds a queue to pump that is empty.
    pub(super) fn queue(&self, decoded: Decoded) {
        self.enqueue(decoded, None);
    }

    fn enqueue(&self, decoded: Decoded, pool_limit: Option<usize>) {
        // Count and insert under one frames lock. Release pictures outside both
        // locks, since freeing a hardware surface can call into the driver.
        let mut frames = lock(&self.frames);
        let from_pool = pool_limit.and_then(|limit| {
            let mut pacer = lock(&self.pacer_backlog);
            if frames.len() + pacer.len() < limit {
                return None;
            }
            if pacer.is_empty() {
                return frames.pop_front();
            }
            if let Some(held) = pacer.iter_mut().find(|p| p.present_us > p.decoded.ready_us) {
                held.present_us = held.decoded.ready_us;
                held.hold_us = 0;
                return None;
            }
            // With every pacer picture due, making one due frees nothing.
            pacer.pop_front().map(|p| p.decoded)
        });
        let was_empty = frames.is_empty();
        // This is the only producer. The presenter swaps in an empty queue, so
        // adding one picture can only exceed the fixed limit by one.
        debug_assert!(frames.len() <= self.queue_limit);
        frames.push_back(decoded);
        let from_queue = if frames.len() > self.queue_limit {
            frames.pop_front()
        } else {
            None
        };
        drop(frames);
        let replaced = u64::from(from_pool.is_some()) + u64::from(from_queue.is_some());
        if replaced != 0 {
            self.counters
                .replaced
                .fetch_add(replaced, Ordering::Relaxed);
            drop(from_pool);
            drop(from_queue);
        }
        if was_empty {
            self.wake();
        }
    }
}

/// The renderer's GPU device, lent to the decoder thread: the `ID3D11Device` on Windows (the SDK
/// decoder shares textures with it), the `SDL_GPUDevice` on Linux (a marker that the renderer can
/// draw decoded planes; the SDK decodes on its own Vulkan device). The renderer outlives the
/// stream and D3D11 devices are free-threaded.
#[derive(Clone, Copy)]
pub struct GpuDevice(pub *mut c_void);

// SAFETY: See above; the decoder thread only AddRefs the device.
unsafe impl Send for GpuDevice {}

pub struct Events {
    shared: Arc<Shared>,
    /// The connect attempt this listener belongs to.
    attempt: u32,
    /// What the PC answered [`Listener::host_failure`].
    said: Mutex<Option<String>>,
}

impl Events {
    /// The listener of the current connect attempt.
    pub fn new(shared: Arc<Shared>) -> Self {
        let attempt = shared.attempt.load(Ordering::SeqCst);
        Self {
            shared,
            attempt,
            said: Mutex::new(None),
        }
    }

    /// A listener whose PC has given `reason` for the end.
    #[cfg(test)]
    pub(super) fn answered(shared: Arc<Shared>, reason: &str) -> Self {
        let events = Self::new(shared);
        *lock(&events.said) = Some(reason.to_owned());
        events
    }
}

impl Listener for Events {
    fn stage_starting(&self, stage: Stage) {
        self.shared.notify(Notice::Stage(stage));
    }

    fn connection_started(&self) {
        self.shared.notify(Notice::Started);
    }

    fn connection_terminated(&self, error: i32) {
        if self.shared.attempt.load(Ordering::SeqCst) == self.attempt {
            // A connection only lost reconnects, or says so itself.
            let ended = nightjar_policy::launch::host_ended_stream(error);
            *lock(&self.shared.host_reason) = lock(&self.said).take().filter(|_| ended);
        }
        if !self
            .shared
            .notify_from(self.attempt, Notice::Terminated(error))
        {
            eprintln!("nightjar: dropped the end ({error}) of an earlier connection attempt");
        }
    }

    fn host_failure(&self) -> Option<String> {
        let client = lock(&self.shared.host_client).clone()?;
        // The app may cancel this client's requests as it leaves the stream.
        let said = client.detached().failure_reason();
        lock(&self.said).clone_from(&said);
        said
    }

    fn control_event(&self, event: ControlEvent) {
        self.shared.notify(Notice::Control(event));
    }

    fn log(&self, message: &str) {
        eprintln!("nightjar: {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_quit_keeps_the_launch_target_and_never_promotes_a_guest() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let target = GameTarget::parse("7.321cc676-7410-4bdf-bd40-ad077d399d19.1").unwrap();
        *lock(&shared.game_target) = (true, Some(target.clone()));
        let queued = shared.quit_target().unwrap();
        *lock(&shared.game_target) = (true, None);
        assert!(shared.quit_target().is_err());
        assert_eq!(queued, Some(target));
        *lock(&shared.game_target) = (false, None);
        assert_eq!(shared.quit_target().unwrap(), None);
    }

    #[test]
    fn decode_totals_never_split_duration_from_sample_count() {
        const US_PER_SAMPLE: u64 = 1_750;
        const SAMPLES: u64 = 4_000;
        let counters = Arc::new(Counters::default());
        let writer = Arc::clone(&counters);
        let handle = std::thread::spawn(move || {
            for _ in 0..SAMPLES {
                writer.record_decode_us(US_PER_SAMPLE);
            }
        });
        loop {
            let (total_us, samples) = counters.decode_totals();
            assert_eq!(
                total_us,
                samples * US_PER_SAMPLE,
                "snapshot must never split a recorded duration from its sample count"
            );
            if samples == SAMPLES {
                break;
            }
            std::thread::yield_now();
        }
        handle.join().unwrap();
        assert_eq!(counters.decode_totals(), (SAMPLES * US_PER_SAMPLE, SAMPLES));
    }
}
