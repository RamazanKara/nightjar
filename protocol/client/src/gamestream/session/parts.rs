//! GameStream session resources, acquired by start and released in shutdown order.
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).
//! Separated from shared state on 2027-01-01 for [Rubylight](https://github.com/RamazanKara/Rubylight).

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{Microphone, ping, roam, video_recv as video};
use crate::connect::jumbo_memory::JumboPath;
use crate::control::{ControlHandle, model::Outcome};
use crate::hang::HangWatch;
use crate::session::shared::{Shared, TEARDOWN_JOIN_BUDGET, join_bounded, release_audio};
use crate::session::{AudioRenderer, Listener, VideoDecoder, audio, net};
use crate::stream_settings::NegotiatedStream;

/// What the video threads and the pings get to end even when sound that hung used up
/// [`TEARDOWN_JOIN_BUDGET`]: a video thread given no time counts as wedged, and that keeps the
/// app from starting another stream.
const TEARDOWN_VIDEO_GRACE: Duration = Duration::from_secs(2);

/// Everything a session owns; filled stage by stage so a failed start tears down exactly
/// what it built.
pub(crate) struct Parts {
    pub(crate) shared: Arc<Shared>,
    pub(crate) remote: Option<SocketAddr>,
    /// The local address toward the host when the session started.
    pub(crate) local: Option<SocketAddr>,
    pub(crate) outcome: Option<NegotiatedStream>,
    pub(crate) audio_socket: Option<UdpSocket>,
    pub(crate) audio_pinger: Option<ping::Pinger>,
    /// An input-only session's video pings, with no receive side behind them.
    pub(crate) video_pinger: Option<ping::Pinger>,
    pub(crate) video_shared: Option<Arc<video::VideoShared>>,
    /// The video socket's receive buffer, as asked and as granted.
    pub(crate) video_receive_buffer: Option<net::ReceiveBuffer>,
    pub(crate) audio_shared: Arc<audio::AudioShared>,
    pub(crate) control: Option<ControlHandle>,
    pub(crate) control_thread: Option<JoinHandle<Outcome>>,
    pub(crate) video: Option<video::VideoStream>,
    pub(crate) video_decoder: Option<Box<dyn VideoDecoder>>,
    pub(crate) audio: Option<audio::AudioStream>,
    pub(crate) audio_renderer: Option<Box<dyn AudioRenderer>>,
    pub(crate) microphone: Arc<Mutex<Option<Microphone>>>,
    /// Where a roam's rebind leaves the receive threads' next sockets.
    pub(crate) video_next_socket: Arc<net::NextSocket>,
    pub(crate) audio_next_socket: Arc<net::NextSocket>,
    /// Present when both sides have roaming on.
    pub(crate) roamer: Option<Arc<roam::Roamer>>,
    pub(crate) roam_poll: Option<JoinHandle<()>>,
    /// Taken by the first teardown ([`super::SessionConfig::jumbo_path`]).
    pub(crate) jumbo_path: Option<JumboPath>,
}

impl Parts {
    pub(crate) fn new(
        listener: Arc<dyn Listener>,
        network_priority: bool,
        receive_decode_priority: bool,
    ) -> Self {
        Self {
            shared: Arc::new(Shared::new(listener, network_priority, receive_decode_priority)),
            remote: None,
            local: None,
            outcome: None,
            audio_socket: None,
            audio_pinger: None,
            video_pinger: None,
            video_shared: None,
            video_receive_buffer: None,
            audio_shared: Arc::new(audio::AudioShared::default()),
            control: None,
            control_thread: None,
            video: None,
            video_decoder: None,
            audio: None,
            audio_renderer: None,
            microphone: Arc::new(Mutex::new(None)),
            video_next_socket: Arc::default(),
            audio_next_socket: Arc::default(),
            roamer: None,
            roam_poll: None,
            jumbo_path: None,
        }
    }

    /// Stops the session threads cleanly: signals control teardown before potentially blocking
    /// audio/video decoder cleanup so the host hears the disconnect even if media cleanup stalls,
    /// while still joining every thread within the teardown deadline.
    ///
    /// Returns `true` when the media threads stopped cleanly, or `false` if a video thread was
    /// abandoned past the teardown deadline and may still borrow a GPU device, or an audio thread
    /// still holds an output the next stream needs ([`Self::outlast_audio`] waits for it).
    pub(crate) fn teardown(&mut self) -> bool {
        // Marked dead first, so no thread reports a termination or takes new work while the
        // joins below run (and an abandoned thread stays abandoned).
        self.shared.stopping.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + TEARDOWN_JOIN_BUDGET;
        let shared = self.shared.clone();
        let log = |line: &str| shared.warn(line);
        if let Some(roamer) = &self.roamer {
            roamer.stop();
        }
        if let Some(thread) = self.roam_poll.take() {
            let _ = join_bounded(thread, "roam poll", deadline, &log);
        }
        *self.microphone.lock().unwrap_or_else(|p| p.into_inner()) = None;
        // Signal the control thread to flush final input releases and send the disconnect
        // before synchronous audio/video decoder cleanup runs, so a slow or hung decoder release
        // cannot leave the host streaming to a ghost session (nightjar#366).
        if let Some(control) = &self.control {
            control.stop();
        }
        if let Some(stream) = self.audio.take()
            && let Some(renderer) = stream.stop_until(deadline)
        {
            self.audio_renderer = Some(renderer);
        }
        if let Some(renderer) = self.audio_renderer.take() {
            release_audio(renderer, deadline, &shared);
        }
        let deadline = deadline.max(Instant::now() + TEARDOWN_VIDEO_GRACE);
        if let Some(stream) = self.video.take() {
            let shutdown = stream.stop_until(deadline);
            if shutdown.abandoned {
                self.shared.video_abandoned.store(true, Ordering::Release);
            }
            if let Some(decoder) = shutdown.decoder {
                self.video_decoder = Some(decoder);
            }
        }
        if let Some(thread) = self.video_pinger.take().and_then(ping::Pinger::signal_stop) {
            let _ = join_bounded(thread, "VideoPing", deadline, &log);
        }
        // Not waited for: only an abandoned video thread could still hold the figures.
        if let Some(path) = self.jumbo_path.take()
            && let (Some(video), Some(outcome)) = (&self.video_shared, &self.outcome)
            && let Some(stats) = video.try_stats()
        {
            path.stream_ended(outcome.config.packet_size, &stats);
        }
        if let Some(thread) = self.audio_pinger.take().and_then(ping::Pinger::signal_stop) {
            let _ = join_bounded(thread, "AudioPing", deadline, &log);
        }
        // Only the control thread is joined after this: it was told to stop above and ends by
        // itself, but may wait two seconds for the host's goodbye, which the decoder need not. A
        // driver that never gives the decoder back cannot be left behind, as it still uses the
        // GPU device, so the log names it while it hangs.
        if let Some(mut decoder) = self.video_decoder.take() {
            let warn = self.shared.clone();
            let watch = HangWatch::start("closing the video decoder", move |line| warn.warn(line));
            decoder.stop();
            decoder.cleanup();
            drop(decoder);
            drop(watch);
        }
        if let Some(thread) = self.control_thread.take() {
            let _ = join_bounded(thread, "ControlRecv", deadline, &log);
        }
        self.audio_socket = None;
        !self.shared.video_abandoned.load(Ordering::Acquire)
            && self.shared.stuck_audio.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
    }

    /// After [`Self::teardown`]: waits, however long it takes, for an audio thread that was still
    /// running at its deadline, and ends its renderer. One that was only slow lets the next
    /// stream start; the log names one that hangs. False when a video thread was abandoned:
    /// waiting changes nothing then.
    pub(crate) fn outlast_audio(&mut self) -> bool {
        let threads = std::mem::take(
            &mut *self.shared.stuck_audio.lock().unwrap_or_else(|p| p.into_inner()),
        );
        for thread in threads {
            let warn = self.shared.clone();
            let watch = HangWatch::start("the sound thread", move |line| warn.warn(line));
            let renderer = thread.join();
            drop(watch);
            if let Ok(Some(renderer)) = renderer {
                release_audio(renderer, Instant::now() + TEARDOWN_JOIN_BUDGET, &self.shared);
            }
        }
        !self.shared.video_abandoned.load(Ordering::Acquire)
    }
}
