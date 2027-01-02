//! Internal to the sibling Nightjar crates.
//! GameStream session resources, acquired by start and released in shutdown order.
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).
//! Separated from shared state on 2027-01-01 for [Rubylight](https://github.com/RamazanKara/Rubylight).
//! Modified 2027-01-01 by [Rubylight](https://github.com/RamazanKara/Rubylight) for prompt receiver shutdown.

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
pub struct Parts {
    pub shared: Arc<Shared>,
    pub remote: Option<SocketAddr>,
    /// The local address toward the host when the session started.
    pub local: Option<SocketAddr>,
    pub outcome: Option<NegotiatedStream>,
    pub audio_socket: Option<UdpSocket>,
    pub audio_pinger: Option<ping::Pinger>,
    /// An input-only session's video pings, with no receive side behind them.
    pub video_pinger: Option<ping::Pinger>,
    pub video_shared: Option<Arc<video::VideoShared>>,
    /// The video socket's receive buffer, as asked and as granted.
    pub video_receive_buffer: Option<net::ReceiveBuffer>,
    pub audio_shared: Arc<audio::AudioShared>,
    pub control: Option<ControlHandle>,
    pub control_thread: Option<JoinHandle<Outcome>>,
    pub video: Option<video::VideoStream>,
    pub video_decoder: Option<Box<dyn VideoDecoder>>,
    pub audio: Option<audio::AudioStream>,
    pub audio_renderer: Option<Box<dyn AudioRenderer>>,
    pub microphone: Arc<Mutex<Option<Microphone>>>,
    /// Where a roam's rebind leaves the receive threads' next sockets.
    pub video_next_socket: Arc<net::NextSocket>,
    pub audio_next_socket: Arc<net::NextSocket>,
    /// Present when both sides have roaming on.
    pub roamer: Option<Arc<roam::Roamer>>,
    pub roam_poll: Option<JoinHandle<()>>,
    /// Taken by the first teardown ([`super::SessionConfig::jumbo_path`]).
    pub jumbo_path: Option<JumboPath>,
}

impl Parts {
    pub fn new(
        listener: Arc<dyn Listener>,
        network_priority: bool,
        receive_decode_priority: bool,
    ) -> Self {
        Self {
            shared: Arc::new(Shared::new(
                listener,
                network_priority,
                receive_decode_priority,
            )),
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
    pub fn teardown(&mut self) -> bool {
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
        // Wake both readers before either join or the release of the sound output.
        // On a lost connection neither socket has another packet to end its poll.
        if let Some(stream) = &self.audio {
            stream.stop_receiving();
            self.audio_next_socket.wake_for_stop();
        }
        if let Some(stream) = &self.video {
            stream.stop_receiving();
            self.video_next_socket.wake_for_stop();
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
            && self
                .shared
                .stuck_audio
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_empty()
    }

    /// After [`Self::teardown`]: waits, however long it takes, for an audio thread that was still
    /// running at its deadline, and ends its renderer. One that was only slow lets the next
    /// stream start; the log names one that hangs. False when a video thread was abandoned:
    /// waiting changes nothing then.
    pub fn outlast_audio(&mut self) -> bool {
        let threads = std::mem::take(
            &mut *self
                .shared
                .stuck_audio
                .lock()
                .unwrap_or_else(|p| p.into_inner()),
        );
        for thread in threads {
            let warn = self.shared.clone();
            let watch = HangWatch::start("the sound thread", move |line| warn.warn(line));
            let renderer = thread.join();
            drop(watch);
            if let Ok(Some(renderer)) = renderer {
                release_audio(
                    renderer,
                    Instant::now() + TEARDOWN_JOIN_BUDGET,
                    &self.shared,
                );
            }
        }
        !self.shared.video_abandoned.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioConfig, AudioReceiver};
    use crate::control::driver::test_handle;
    use crate::session::{AudioSetup, DecodeStatus, SilentAudio, VideoSetup, audio_recv};
    use crate::video::Frame;
    use crate::video::tests::early_chunks::records;
    use net::PollEvent;
    use std::thread;

    struct Quiet;
    impl Listener for Quiet {}

    fn media(target: SocketAddr) -> UdpSocket {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.connect(target).unwrap();
        socket
    }

    fn listen(parts: &mut Parts, picture: UdpSocket, direct_submit: bool) -> video::PendingDecoder {
        let control = test_handle("127.0.0.1:0").unwrap();
        let (stream, pending) = video::VideoStream::listen(
            video::VideoStart {
                target: picture.peer_addr().unwrap(),
                socket: picture,
                ping_payload: None,
                direct_submit,
                receive_coalescing: false,
                next_socket: parts.video_next_socket.clone(),
                fps: 60,
                idr_request_interval: Duration::ZERO,
                uplink_keepawake: None,
                first_video_wait: Duration::ZERO,
                recovery: None,
            },
            Arc::new(video::VideoShared::new(records(false))),
            parts.shared.clone(),
            control.clone(),
        )
        .unwrap();
        parts.control = Some(control.into());
        parts.video = Some(stream);
        pending
    }

    #[test]
    fn teardown_returns_an_opening_direct_decoder_after_audio_on_the_caller() {
        #[derive(Clone)]
        struct Calls(std::sync::mpsc::Sender<(&'static str, thread::ThreadId)>);
        impl Calls {
            fn record(&self, what: &'static str) {
                self.0.send((what, thread::current().id())).unwrap();
            }
        }
        impl AudioRenderer for Calls {
            fn init(&mut self, _: &AudioSetup) -> Result<(), i32> {
                Ok(())
            }
            fn play(&mut self, _: Option<&[u8]>) {
                unreachable!()
            }
            fn cleanup(&mut self) {
                self.record("audio cleanup");
            }
        }
        impl VideoDecoder for Calls {
            fn setup(&mut self, _: &VideoSetup) -> Result<(), i32> {
                Ok(())
            }
            fn submit(&mut self, _: &Frame) -> DecodeStatus {
                unreachable!()
            }
            fn stop(&mut self) {
                self.record("video stop");
            }
            fn cleanup(&mut self) {
                self.record("video cleanup");
            }
        }

        let host = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut parts = Parts::new(Arc::new(Quiet), false, false);
        let events = parts.video_next_socket.observe_poll();
        let pending = listen(&mut parts, media(host.local_addr().unwrap()), true);
        let (tx, calls) = std::sync::mpsc::channel();
        parts.audio_renderer = Some(Box::new(Calls(tx.clone())));
        // Attach while the receiver is asleep, before any video has arrived.
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)).unwrap(),
            PollEvent::Waiting
        );
        parts
            .video
            .as_mut()
            .unwrap()
            .attach(pending, Box::new(Calls(tx)))
            .unwrap();
        assert!(parts.teardown());
        let caller = thread::current().id();
        assert_eq!(
            calls.try_iter().collect::<Vec<_>>(),
            [
                ("audio cleanup", caller),
                ("video stop", caller),
                ("video cleanup", caller)
            ]
        );
    }

    #[test]
    fn teardown_wakes_silent_media_receivers() {
        for phase in [0, 25, 50, 75] {
            let mut parts = Parts::new(Arc::new(Quiet), false, false);
            let host = UdpSocket::bind("127.0.0.1:0").unwrap();
            let target = host.local_addr().unwrap();
            let picture = media(target);
            let sound = media(target);
            let video_events = parts.video_next_socket.observe_poll();
            let audio_events = parts.audio_next_socket.observe_poll();
            // Queue a short packet for each reader before starting it. The first
            // blocking polls are then on silent sockets, with both packets counted.
            host.send_to(&[1], picture.local_addr().unwrap()).unwrap();
            host.send_to(&[1], sound.local_addr().unwrap()).unwrap();
            listen(&mut parts, picture, false);
            parts.audio = Some(
                audio_recv::start(
                    &sound,
                    parts.audio_next_socket.clone(),
                    AudioReceiver::new(AudioConfig {
                        packet_duration_ms: 5,
                        encryption: None,
                    }),
                    Box::new(SilentAudio),
                    true,
                    parts.audio_shared.clone(),
                    parts.shared.clone(),
                )
                .unwrap(),
            );

            for events in [&audio_events, &video_events] {
                assert_eq!(
                    events.recv_timeout(Duration::from_secs(5)).unwrap(),
                    PollEvent::Waiting
                );
            }
            assert_eq!(parts.shared.wire_bytes.load(Ordering::Relaxed), 2);
            thread::sleep(Duration::from_millis(phase));
            let start = Instant::now();
            assert!(parts.teardown());
            eprintln!(
                "after {phase} ms of silence, teardown took {:?}",
                start.elapsed()
            );
            for (name, events) in [("audio", audio_events), ("video", video_events)] {
                assert!(
                    events.try_iter().any(|e| e == PollEvent::Woken),
                    "{name} poll was not woken at {phase} ms"
                );
            }
        }
    }
}
