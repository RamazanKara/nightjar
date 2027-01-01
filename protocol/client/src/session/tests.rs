//! Unit tests for session configuration, startup helpers, termination gating and stages.

use std::{sync::{Mutex, atomic::AtomicBool}, time::Instant};
use crate::video::Frame;
use std::sync::atomic::AtomicUsize;

use super::shared::first_outcome;
use super::start::rtsp_error_code;
use super::start::{
    decide_location, microphone_wanted, open_microphone_socket, ping_audio_after_play,
};
use super::*;
use crate::priority;
use crate::rtsp::{OpusConfig, RtspError};
use crate::sdp::{self, AudioConfiguration, StreamConfig, StreamLocation};

#[test]
fn silent_audio_starts_on_every_codec() {
    use rubylight_protocol::audio_ext::{CODEC_AC3, CODEC_EAC3, CODEC_OPUS, CODEC_PCM};
    for codec in [CODEC_OPUS, CODEC_PCM, CODEC_AC3, CODEC_EAC3] {
        let setup = AudioSetup {
            configuration: AudioConfiguration::STEREO,
            opus: OpusConfig::default(),
            codec,
            packet_duration_ms: 5,
            samples_per_frame: 240,
            pcm_format: None,
        };
        let mut silent = SilentAudio;
        assert_eq!(silent.init(&setup), Ok(()), "codec {codec}");
        silent.play(Some(&[1, 2, 3]));
        silent.play(None);
    }
}

#[test]
fn a_packed_refusal_has_its_own_start_code_and_keeps_its_text() {
    let refused = RtspError::PackedRefused(
        "requested packed codec and bit depth are not supported by both endpoints".into(),
    );
    assert_eq!(rtsp_error_code(&refused), error::PACKED_444_REFUSED);
    assert_eq!(
        refused.to_string(),
        "RTSP: requested packed codec and bit depth are not supported by both endpoints"
    );
    // Every other failure keeps its code, so only a packed refusal reconnects without it. An
    // answer that cannot be used is no timeout: nothing blocked it.
    for answer in [
        RtspError::Unsupported("x".into()),
        RtspError::Malformed("x".into()),
        RtspError::Encryption("x".into()),
    ] {
        assert_eq!(rtsp_error_code(&answer), error::UNUSABLE_ANSWER);
    }
    assert_eq!(
        rtsp_error_code(&RtspError::Io(std::io::ErrorKind::TimedOut.into())),
        error::FAILED
    );
    assert_eq!(
        rtsp_error_code(&RtspError::Status {
            request: "ANNOUNCE",
            code: 400,
            reason: "Bad Request".into(),
        }),
        400
    );
}

#[test]
fn auto_location_caps_remote_packet_sizes() {
    let mut stream = StreamConfig {
        packet_size: 1392,
        ..Default::default()
    };
    decide_location(Location::Auto, "192.168.1.2".parse().unwrap(), &mut stream);
    assert_eq!(
        (stream.location, stream.packet_size),
        (StreamLocation::Local, 1392)
    );
    decide_location(Location::Auto, "8.8.8.8".parse().unwrap(), &mut stream);
    assert_eq!(
        (stream.location, stream.packet_size),
        (StreamLocation::Remote, 1024)
    );
    stream.packet_size = 1392;
    decide_location(Location::Local, "8.8.8.8".parse().unwrap(), &mut stream);
    assert_eq!(
        (stream.location, stream.packet_size),
        (StreamLocation::Local, 1392)
    );
}

/// Hears terminations and warnings.
struct Heard {
    terminated: Mutex<std::sync::mpsc::Sender<i32>>,
    warnings: Mutex<Vec<String>>,
}

impl Listener for Heard {
    fn connection_terminated(&self, error: i32) {
        let _ = self.terminated.lock().unwrap().send(error);
    }

    fn warn(&self, message: &str) {
        self.warnings.lock().unwrap().push(message.to_owned());
    }
}

fn heard() -> (Arc<Heard>, std::sync::mpsc::Receiver<i32>) {
    let (sender, receiver) = std::sync::mpsc::channel();
    let heard = Arc::new(Heard {
        terminated: Mutex::new(sender),
        warnings: Mutex::new(Vec::new()),
    });
    (heard, receiver)
}

#[test]
fn stream_threads_raised_alike_make_one_log_line_per_stream() {
    let (first, _) = heard();
    let shared = Shared::new(first, true, false);
    assert!(first_outcome(&shared.raise_outcomes, "nice -10".into()));
    assert!(!first_outcome(&shared.raise_outcomes, "nice -10".into()), "the next thread raised alike is not listed");
    assert!(first_outcome(&shared.raise_outcomes, "refused: EPERM".into()), "another outcome is");
    let (next, _) = heard();
    assert!(first_outcome(&Shared::new(next, true, false).raise_outcomes, "nice -10".into()), "each stream says it again");
}

#[test]
fn the_receive_decode_priority_follows_its_setting_and_is_off_by_default() {
    // The protocol default stays off; Android's "Decoder priority for receiving" (on by default)
    // and the desktop pass it in explicitly.
    assert!(!SessionConfig::default().receive_decode_priority);
    if std::env::var_os(priority::DECODE_PRIORITY_ENV).is_none() {
        let (off, _) = heard();
        assert!(!Shared::new(off, true, false).decode_priority);
        let (on, _) = heard();
        assert!(Shared::new(on, true, true).decode_priority);
    }
}

#[test]
fn a_termination_during_a_failed_start_is_not_reported_beside_the_failure() {
    let (heard, terminated) = heard();
    let shared = Shared::new(heard, false, true);
    shared.terminate(7);
    assert_eq!(shared.start_failed(), Some(7), "the held code is logged");
    shared.terminate(8);
    assert!(
        terminated.recv_timeout(Duration::from_millis(200)).is_err(),
        "only the stage failure reports a failed start, so no termination can reach a retry"
    );
}

#[test]
fn a_termination_during_a_successful_start_is_reported_once_it_returns() {
    let (heard, terminated) = heard();
    let shared = Shared::new(heard, false, true);
    shared.terminate(7);
    assert!(terminated.recv_timeout(Duration::from_millis(100)).is_err());
    shared.started();
    assert_eq!(terminated.recv_timeout(Duration::from_secs(5)), Ok(7));
    shared.terminate(8);
    assert!(
        terminated.recv_timeout(Duration::from_millis(100)).is_err(),
        "reported once"
    );
}

#[test]
fn a_termination_after_the_start_is_reported_at_once() {
    let (heard, terminated) = heard();
    let shared = Shared::new(heard, false, true);
    shared.started();
    shared.terminate(9);
    assert_eq!(terminated.recv_timeout(Duration::from_secs(5)), Ok(9));
    assert_eq!(shared.start_failed(), None);
}

#[test]
fn a_remote_monitor_opens_no_microphone() {
    let encrypted = sdp::SS_ENC_MICROPHONE;
    assert_eq!(microphone_wanted(48000, encrypted, false), Ok(true));
    assert!(microphone_wanted(48000, encrypted, true).is_err());
    assert_eq!(
        microphone_wanted(0, encrypted, true),
        Ok(false),
        "none offered: no word"
    );
    assert!(microphone_wanted(48000, 0, false).is_err());
}

#[test]
fn a_microphone_socket_that_does_not_open_is_warned_about() {
    let (heard, _terminated) = heard();
    // TEST-NET-1 is never this machine's address, so the bind fails.
    let local: SocketAddr = "192.0.2.1:0".parse().unwrap();
    assert!(open_microphone_socket(local, StreamLocation::Local, false, heard.as_ref()).is_none());
    let warnings = heard.warnings.lock().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.starts_with("Microphone: could not open the socket: ")),
        "{warnings:?}"
    );
    drop(warnings);
    let loopback: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let open = |location| {
        open_microphone_socket(loopback, location, false, heard.as_ref()).expect("a socket")
    };
    let _sockets = [open(StreamLocation::Local), open(StreamLocation::Remote)];
    #[cfg(any(target_os = "linux", target_os = "android"))]
    assert_eq!(
        _sockets.map(|s| priority::socket_tests::read_option(&s, libc::IPPROTO_IP, libc::IP_TOS)),
        [priority::AUDIO_TOS, 0],
        "marked at home only"
    );
}

#[test]
fn stage_names_match_the_c() {
    assert_eq!(Stage::RtspHandshake.name(), "RTSP handshake");
    assert_eq!(Stage::InputStreamStart as i32, 11);
}

#[test]
fn stopping_suppresses_held_and_late_termination_callbacks() {
    let (heard, terminated) = heard();
    let shared = Shared::new(heard, false, true);
    shared.terminate(42);
    shared.stopping.store(true, Ordering::SeqCst);
    shared.started();
    assert!(
        terminated.recv_timeout(Duration::from_millis(150)).is_err(),
        "teardown must suppress held termination callbacks"
    );
    shared.terminate(99);
    assert!(
        terminated.recv_timeout(Duration::from_millis(150)).is_err(),
        "teardown must suppress subsequent terminations"
    );
}

/// A PC that answers `reason` after `delay` when asked why it ended the stream.
struct Reasoned {
    reason: Option<&'static str>,
    delay: Duration,
    asked: AtomicUsize,
    terminated: Mutex<std::sync::mpsc::Sender<i32>>,
}

impl Listener for Reasoned {
    fn connection_terminated(&self, error: i32) {
        let _ = self.terminated.lock().unwrap().send(error);
    }

    fn host_failure(&self) -> Option<String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        self.reason.map(str::to_owned)
    }
}

/// The code an app hears, and how often the PC was asked, when a stream ends with a lost
/// connection; `gave_up`: because the PC ended it in a long silence.
fn told_after_a_silence(reason: Option<&'static str>, delay: Duration, gave_up: bool) -> (i32, usize) {
    let (sender, terminated) = std::sync::mpsc::channel();
    let app = Arc::new(Reasoned {
        reason,
        delay,
        asked: AtomicUsize::new(0),
        terminated: Mutex::new(sender),
    });
    let shared = Shared::new(app.clone(), true, false);
    shared.started();
    if gave_up {
        shared.host_gave_up(error::DISCONNECTED);
    } else {
        shared.terminate(error::DISCONNECTED);
    }
    let code = terminated.recv_timeout(Duration::from_secs(10)).expect("the end is told");
    (code, app.asked.load(Ordering::SeqCst))
}

#[test]
fn a_removed_guest_stays_out_after_a_dropout_and_a_lost_device_comes_back() {
    let now = Duration::ZERO;
    let lost = Some("the client's control stream timed out");
    let removed = Some("The player removed you from the game");
    assert_eq!(told_after_a_silence(removed, now, true), (error::HOST_FAILED, 1));
    let expired = Some("Your time as a guest in this game ended");
    assert_eq!(told_after_a_silence(expired, now, true), (error::HOST_FAILED, 1));
    let capture = Some("the capture failed: the display went away");
    assert_eq!(told_after_a_silence(capture, now, true), (error::HOST_FAILED, 1));
    assert_eq!(told_after_a_silence(lost, now, true), (error::DISCONNECTED, 1));
    // An app or a PC without an answer.
    assert_eq!(told_after_a_silence(None, now, true), (error::DISCONNECTED, 1));
    // Any other lost connection asks nothing.
    assert_eq!(told_after_a_silence(removed, now, false), (error::DISCONNECTED, 0));
}

#[test]
fn a_reconnect_does_not_wait_for_a_pc_that_answers_late() {
    let started = Instant::now();
    let late = shared::HOST_FAILURE_WAIT + Duration::from_secs(4);
    let removed = Some("The player removed you from the game");
    assert_eq!(told_after_a_silence(removed, late, true), (error::DISCONNECTED, 1));
    assert!(started.elapsed() < late, "{:?}", started.elapsed());
}

struct TrackedAudio {
    stopped: Arc<AtomicBool>,
    cleaned: Arc<AtomicBool>,
}

impl AudioRenderer for TrackedAudio {
    fn init(&mut self, _setup: &AudioSetup) -> Result<(), i32> {
        Ok(())
    }
    fn play(&mut self, _packet: Option<&[u8]>) {}
    fn stop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
    fn cleanup(&mut self) {
        self.cleaned.store(true, Ordering::SeqCst);
    }
}

#[test]
fn another_source_plays_audio_and_loss_in_order_directly_and_on_the_renderer_thread() {
    use super::audio::{AudioPipeline, AudioShared, AudioStream};
    use crate::audio::AudioOutput::{Lost, Packet};

    struct Output(std::sync::mpsc::Sender<Option<Vec<u8>>>);
    impl AudioRenderer for Output {
        fn init(&mut self, _: &AudioSetup) -> Result<(), i32> {
            Ok(())
        }
        fn play(&mut self, data: Option<&[u8]>) {
            self.0.send(data.map(<[u8]>::to_vec)).unwrap();
        }
    }

    for direct in [true, false] {
        let (tx, rx) = std::sync::mpsc::channel();
        let audio = Arc::new(AudioShared::default());
        audio.set_timing(5, 5000, None);
        let stream = AudioStream::start(
            || {
                Ok(
                    |pipeline: &mut AudioPipeline, session: &Arc<Shared>, _: &AtomicBool| {
                        pipeline.play(session, 5_000, Packet(b"one"));
                        pipeline.play(session, 10_000, Lost);
                        pipeline.play(session, 15_000, Packet(b"three"));
                    },
                )
            },
            Box::new(Output(tx)),
            direct,
            audio.clone(),
            Arc::new(Shared::new(heard().0, false, false)),
        )
        .unwrap();
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next().as_deref(), Some(b"one".as_slice()));
        assert_eq!(next(), None);
        assert_eq!(next().as_deref(), Some(b"three".as_slice()));
        drop(stream);
        assert_eq!(audio.packets.load(Ordering::Relaxed), 3);
    }
}

#[test]
fn dropping_audio_stream_stops_and_cleans_up_renderer() {
    use crate::audio::{AudioConfig, AudioReceiver};
    for direct_submit in [false, true] {
        let stopped = Arc::new(AtomicBool::new(false));
        let cleaned = Arc::new(AtomicBool::new(false));
        let renderer = Box::new(TrackedAudio {
            stopped: stopped.clone(),
            cleaned: cleaned.clone(),
        });
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let next_socket = Arc::new(super::net::NextSocket::default());
        let receiver = AudioReceiver::new(AudioConfig {
            packet_duration_ms: 5,
            encryption: None,
        });
        let audio_shared = Arc::new(super::audio::AudioShared::default());
        let (heard, _) = heard();
        let shared = Arc::new(Shared::new(heard, false, false));
        let stream = super::audio_recv::start(
            &socket,
            next_socket,
            receiver,
            renderer,
            direct_submit,
            audio_shared,
            shared,
        )
        .unwrap();
        drop(stream);
        assert!(stopped.load(Ordering::SeqCst), "direct_submit={direct_submit}");
        assert!(cleaned.load(Ordering::SeqCst), "direct_submit={direct_submit}");
    }
}

struct TrackedVideo {
    stops: Arc<std::sync::atomic::AtomicUsize>,
    cleanups: Arc<std::sync::atomic::AtomicUsize>,
}

impl VideoDecoder for TrackedVideo {
    fn setup(&mut self, _setup: &VideoSetup) -> Result<(), i32> {
        Ok(())
    }
    fn submit(&mut self, _frame: &Frame) -> DecodeStatus {
        DecodeStatus::Ok
    }
    fn stop(&mut self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }
    fn cleanup(&mut self) {
        self.cleanups.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn spawn_cleanup_guards_clean_up_only_when_not_taken() {

    // Unstarted video decoder guard dropped (e.g. thread spawn failure) runs stop + cleanup once.
    let v_stops = Arc::new(AtomicUsize::new(0));
    let v_cleanups = Arc::new(AtomicUsize::new(0));
    let guard = super::video::DecoderCleanupGuard::new(Box::new(TrackedVideo {
        stops: v_stops.clone(),
        cleanups: v_cleanups.clone(),
    }));
    drop(guard);
    assert_eq!(
        (v_stops.load(Ordering::SeqCst), v_cleanups.load(Ordering::SeqCst)),
        (1, 1)
    );

    // Once taken by the spawned thread, dropping the guard does NOT double-clean.
    let v_stops2 = Arc::new(AtomicUsize::new(0));
    let v_cleanups2 = Arc::new(AtomicUsize::new(0));
    let mut taken_guard = super::video::DecoderCleanupGuard::new(Box::new(TrackedVideo {
        stops: v_stops2.clone(),
        cleanups: v_cleanups2.clone(),
    }));
    let decoder = taken_guard.take();
    assert!(decoder.is_some());
    drop(taken_guard);
    assert_eq!(
        (v_stops2.load(Ordering::SeqCst), v_cleanups2.load(Ordering::SeqCst)),
        (0, 0)
    );

    // Same contract for AudioRenderer spawn guard.
    let a_stopped = Arc::new(AtomicBool::new(false));
    let a_cleaned = Arc::new(AtomicBool::new(false));
    let a_guard = super::audio::RendererCleanupGuard::new(Box::new(TrackedAudio {
        stopped: a_stopped.clone(),
        cleaned: a_cleaned.clone(),
    }));
    drop(a_guard);
    assert!(a_stopped.load(Ordering::SeqCst) && a_cleaned.load(Ordering::SeqCst));

    let a_stopped2 = Arc::new(AtomicBool::new(false));
    let a_cleaned2 = Arc::new(AtomicBool::new(false));
    let mut a_taken = super::audio::RendererCleanupGuard::new(Box::new(TrackedAudio {
        stopped: a_stopped2.clone(),
        cleaned: a_cleaned2.clone(),
    }));
    let _renderer = a_taken.take().unwrap();
    drop(a_taken);
    assert!(!a_stopped2.load(Ordering::SeqCst) && !a_cleaned2.load(Ordering::SeqCst));
}

#[test]
fn audio_ping_after_play_wakes_pinger_immediately() {
    ping_audio_after_play(None);
    let host = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let client = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let payload = Some(*b"0123456789abcdef");
    let mut pinger =
        super::ping::Pinger::start("AudioPing", &client, host.local_addr().unwrap(), payload)
            .unwrap();
    let mut buffer = [0u8; 64];
    // Pre-PLAY ping #1.
    let (n, from) = host.recv_from(&mut buffer).unwrap();
    assert_eq!(from, client.local_addr().unwrap());
    assert_eq!(&buffer[..n], super::ping::ping_datagram(payload, 1));

    // Post-PLAY immediate wake must send ping #2 well before the 500 ms ping interval.
    let woke = Instant::now();
    ping_audio_after_play(Some(&pinger));
    let (n, from) = host.recv_from(&mut buffer).unwrap();
    assert!(
        woke.elapsed() < Duration::from_millis(400),
        "post-PLAY audio ping waited out the interval: {:?}",
        woke.elapsed()
    );
    assert_eq!(from, client.local_addr().unwrap());
    assert_eq!(&buffer[..n], super::ping::ping_datagram(payload, 2));
    pinger.stop();
}

/// nightjar#414: an audio service that never answers is left behind, and neither the video threads
/// nor the next stream pay for the time it took.
#[test]
fn a_sound_output_that_hangs_does_not_hold_up_the_end_of_the_stream() {
    struct Hanging {
        released: std::sync::mpsc::Receiver<()>,
        cleaned: Arc<AtomicBool>,
    }
    impl AudioRenderer for Hanging {
        fn init(&mut self, _setup: &AudioSetup) -> Result<(), i32> {
            Ok(())
        }
        fn play(&mut self, _packet: Option<&[u8]>) {}
        fn cleanup(&mut self) {
            let _ = self.released.recv();
            self.cleaned.store(true, Ordering::SeqCst);
        }
        fn can_be_left_behind(&self) -> bool {
            true
        }
    }
    let (release, released) = std::sync::mpsc::channel();
    let cleaned = Arc::new(AtomicBool::new(false));
    let cleanups = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (heard, _) = heard();
    let mut parts = super::Parts::new(heard.clone(), false, false);
    parts.audio_renderer = Some(Box::new(Hanging {
        released,
        cleaned: cleaned.clone(),
    }));
    parts.video_decoder = Some(Box::new(TrackedVideo {
        stops: Arc::default(),
        cleanups: cleanups.clone(),
    }));
    assert!(parts.teardown(), "the next stream may start");
    assert!(!cleaned.load(Ordering::SeqCst), "the sound still hangs");
    assert_eq!(cleanups.load(Ordering::SeqCst), 1, "the decoder was released all the same");
    assert!(
        heard.warnings.lock().unwrap().iter().any(|line| line.contains("AudioRelease")),
        "the log names it"
    );
    drop(release);
}

/// A sound output stuck while it plays keeps its thread: unless it may be left behind, the stream
/// has not ended and the next one must not open the same output. One that was only slow ends the
/// stream once it is done.
#[test]
fn a_sound_output_stuck_in_play_is_waited_for_unless_it_can_be_left_behind() {
    use crate::audio::{AudioConfig, AudioReceiver};
    struct Stuck {
        entered: std::sync::mpsc::Sender<()>,
        released: std::sync::mpsc::Receiver<()>,
        cleaned: Arc<AtomicBool>,
        own: bool,
    }
    impl AudioRenderer for Stuck {
        fn init(&mut self, _setup: &AudioSetup) -> Result<(), i32> {
            Ok(())
        }
        fn play(&mut self, _packet: Option<&[u8]>) {
            let _ = self.entered.send(());
            let _ = self.released.recv();
        }
        fn cleanup(&mut self) {
            self.cleaned.store(true, Ordering::SeqCst);
        }
        fn can_be_left_behind(&self) -> bool {
            self.own
        }
    }
    for (own, abandoned) in [(false, false), (true, false), (false, true)] {
        let (entered, playing) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let cleaned = Arc::new(AtomicBool::new(false));
        let (heard, _) = heard();
        let mut parts = super::Parts::new(heard.clone(), false, false);
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let audio_shared = Arc::new(super::audio::AudioShared::default());
        parts.audio = Some(
            super::audio_recv::start(
                &socket,
                Arc::new(super::net::NextSocket::default()),
                AudioReceiver::new(AudioConfig {
                    packet_duration_ms: 5,
                    encryption: None,
                }),
                Box::new(Stuck {
                    entered,
                    released,
                    cleaned: cleaned.clone(),
                    own,
                }),
                false,
                audio_shared.clone(),
                parts.shared.clone(),
            )
            .unwrap(),
        );
        assert!(audio_shared.queue.offer(Some(vec![1])));
        playing.recv_timeout(std::time::Duration::from_secs(10)).expect("a packet plays");
        parts
            .shared
            .video_abandoned
            .store(abandoned, Ordering::Release);
        let stopping = std::thread::spawn(move || Session { parts }.stop_checked());
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        while !heard.warnings.lock().unwrap().iter().any(|line| line.contains("AudioDec")) {
            assert!(Instant::now() < deadline, "the log names the stuck thread");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if own {
            assert!(stopping.join().unwrap(), "left behind, the next stream may start");
            assert!(!cleaned.load(Ordering::SeqCst));
            drop(release);
        } else {
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert!(!stopping.is_finished(), "the stream has not ended yet");
            drop(release);
            assert_eq!(stopping.join().unwrap(), !abandoned);
            assert!(cleaned.load(Ordering::SeqCst), "the output was closed");
        }
    }
}
