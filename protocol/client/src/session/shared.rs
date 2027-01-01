//! Shared session state, termination gating, thread priority reporting, microphone state and
//! teardown ownership (`Parts`).

use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{audio, error, net, roam, video_recv as video, AudioRenderer, Listener, VideoDecoder};
use crate::connect::jumbo_memory::JumboPath;
use crate::control::driver::{self, ControlHandle};
use crate::hang::HangWatch;
use crate::input::microphone;
use crate::priority;
use crate::rtsp::{RtspError, RtspOutcome};

/// An audio thread, which hands its renderer back.
type AudioThread = JoinHandle<Option<Box<dyn AudioRenderer>>>;

/// State every session thread shares.
pub(crate) struct Shared {
    pub(super) packet_trial: Mutex<Option<super::packet_trial::Trial>>,
    pub(super) listener: Arc<dyn Listener>,
    pub(super) stopping: Arc<AtomicBool>,
    terminated: AtomicBool,
    /// The termination is the PC's, from a long silence: the PC is asked for its reason
    /// ([`Shared::host_gave_up`]).
    gave_up: AtomicBool,
    /// A termination that came while [`super::Session::start`] still ran, held until it returns: a
    /// failed start reports only its stage failure, a started one reports the termination
    /// after [`Listener::connection_started`].
    start_gate: Mutex<StartGate>,
    /// "Prioritize stream traffic" ([`super::SessionConfig::network_priority`]).
    pub(super) network_priority: bool,
    /// The decode priority switch ([`priority::decode_priority_switch`]), read once per session.
    pub(super) decode_priority: bool,
    /// Bytes of every video and audio datagram received, FEC parity included: what the stream
    /// takes on the wire ([`super::Session::wire_bytes`]).
    pub(super) wire_bytes: AtomicU64,
    /// Set by [`super::Session::watch_host`]: what a connection that ended with the host's goodbye is
    /// checked with.
    pub(super) host_watch: Mutex<Option<HostWatch>>,
    /// What raising the stream's threads came to so far, each said once (`raise_thread`).
    pub(super) raise_outcomes: Mutex<Vec<String>>,
    /// Latched true if any video receive/decode thread had to be abandoned past the teardown
    /// deadline (including during partial `VideoStream::start` rollback in `Drop`), so callers
    /// know a live worker may still borrow the decoder / GPU device.
    pub(super) video_abandoned: AtomicBool,
    /// Audio threads still running at the teardown deadline with a renderer that must not be
    /// [left behind](AudioRenderer::can_be_left_behind), for [`Parts::outlast_audio`].
    pub(super) stuck_audio: Mutex<Vec<AudioThread>>,
}

/// Where [`super::Session::watch_host`] looks for the PC.
#[derive(Clone)]
pub(super) struct HostWatch {
    pub(super) control: ControlHandle,
    pub(super) host: SocketAddr,
    pub(super) gateway: Arc<dyn Fn(IpAddr) -> Option<IpAddr> + Send + Sync>,
}

/// How long a reconnect waits for the PC's reason ([`Listener::host_failure`]). The network is only
/// just back, and a PC that does not answer is reconnected to as after any lost connection.
pub(super) const HOST_FAILURE_WAIT: Duration = Duration::from_secs(3);

/// The code of a stream the PC ended in a long silence, after asking the PC for its reason.
fn code_after_silence(listener: &Arc<dyn Listener>) -> i32 {
    let (sender, answer) = std::sync::mpsc::channel();
    let asked = listener.clone();
    // Ends on its own when the PC takes longer.
    let _ = std::thread::Builder::new()
        .name("HostFailure".into())
        .spawn(move || {
            let _ = sender.send(asked.host_failure());
        });
    let reason = answer.recv_timeout(HOST_FAILURE_WAIT).ok().flatten();
    if let Some(reason) = &reason {
        listener.log(&format!("The PC reported: {reason}"));
    }
    nightjar_policy::launch::code_after_silence(reason.as_deref())
}

enum StartGate {
    Starting(Option<i32>),
    Started,
}

impl Shared {
    pub(super) fn new(
        listener: Arc<dyn Listener>,
        network_priority: bool,
        decode_priority: bool,
    ) -> Self {
        Self {
            packet_trial: Mutex::new(None),
            listener,
            stopping: Arc::new(AtomicBool::new(false)),
            terminated: AtomicBool::new(false),
            gave_up: AtomicBool::new(false),
            start_gate: Mutex::new(StartGate::Starting(None)),
            network_priority,
            decode_priority: priority::decode_priority_switch(decode_priority),
            wire_bytes: AtomicU64::new(0),
            host_watch: Mutex::new(None),
            raise_outcomes: Mutex::new(Vec::new()),
            video_abandoned: AtomicBool::new(false),
            stuck_audio: Mutex::new(Vec::new()),
        }
    }

    /// Counts a received video or audio datagram toward [`super::Session::wire_bytes`].
    pub(crate) fn received(&self, bytes: usize) {
        self.wire_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    /// [`Shared::terminate`] for a PC that ended the stream in a long silence
    /// ([`ControlHandle::gave_up`]): before the report the PC is asked whether it only lost this
    /// device.
    pub(super) fn host_gave_up(&self, code: i32) {
        self.gave_up.store(true, Ordering::SeqCst);
        self.terminate(code);
    }

    /// Reports a termination once, on its own thread, unless the session is stopping. While
    /// the session starts it is held instead (see [`Shared::start_gate`]).
    pub(crate) fn terminate(&self, code: i32) {
        if self.stopping.load(Ordering::SeqCst) || self.terminated.swap(true, Ordering::SeqCst) {
            return;
        }
        if let StartGate::Starting(held) =
            &mut *self.start_gate.lock().unwrap_or_else(|p| p.into_inner())
        {
            *held = Some(code);
            return;
        }
        self.report_terminated(code);
    }

    fn report_terminated(&self, code: i32) {
        let listener = self.listener.clone();
        let gave_up = code == error::DISCONNECTED && self.gave_up.load(Ordering::SeqCst);
        // A PC that said why it ended the stream did not close its server.
        let watch = (code == error::DISCONNECTED && !gave_up)
            .then(|| self.host_watch.lock().unwrap_or_else(|p| p.into_inner()).clone())
            .flatten()
            .filter(|w| w.control.said_goodbye());
        let stopping = self.stopping.clone();
        let _ = std::thread::Builder::new()
            .name("AsyncTerm".into())
            .spawn(move || {
                // After this session's host said goodbye: a server that closed (a PC shutting
                // down, a host that stopped or restarts) ends here. A host that went silent past
                // the timeout is left to the recovery, like one this can't tell.
                let verdict = watch.map(|w| {
                    crate::host_loss::watch_goodbye(
                        w.host,
                        &*w.gateway,
                        &|| stopping.load(Ordering::SeqCst),
                        &|line| listener.log(line),
                    )
                });
                if stopping.load(Ordering::SeqCst) {
                    return;
                }
                let code = if gave_up {
                    code_after_silence(&listener)
                } else {
                    code
                };
                if stopping.load(Ordering::SeqCst) {
                    return;
                }
                let gone = verdict == Some(crate::host_loss::Goodbye::Gone);
                listener.connection_terminated(if gone { error::HOST_GONE } else { code });
            });
    }

    /// The start succeeded: a termination held while it ran is reported now.
    pub(super) fn started(&self) {
        let gate = std::mem::replace(
            &mut *self.start_gate.lock().unwrap_or_else(|p| p.into_inner()),
            StartGate::Started,
        );
        if let StartGate::Starting(Some(code)) = gate
            && !self.stopping.load(Ordering::SeqCst)
        {
            self.report_terminated(code);
        }
    }

    /// The start failed: nothing more is reported, and the termination held while it ran (if
    /// any) is returned, so the caller can log it beside the stage failure.
    pub(super) fn start_failed(&self) -> Option<i32> {
        self.stopping.store(true, Ordering::SeqCst);
        match std::mem::replace(
            &mut *self.start_gate.lock().unwrap_or_else(|p| p.into_inner()),
            StartGate::Started,
        ) {
            StartGate::Starting(held) => held,
            StartGate::Started => None,
        }
    }

    pub(crate) fn log(&self, message: &str) {
        self.listener.log(message);
    }

    pub(crate) fn warn(&self, message: &str) {
        self.listener.warn(message);
    }

    /// Raises the calling session thread when "prioritize stream traffic" is on, and says so
    /// in the log if the OS refuses.
    pub(crate) fn prioritize_thread(&self) {
        self.raise_thread(priority::StreamThread::Other);
    }

    /// Raises the video receive thread: to the decoder's level when it runs the decoder.
    pub(crate) fn prioritize_receive_thread(&self, direct_submit: bool) {
        self.raise_thread(priority::StreamThread::VideoReceive { direct_submit });
    }

    /// Raises the queued video decode thread; a refusal is logged, not fatal.
    pub(crate) fn prioritize_decode_thread(&self) {
        self.raise_thread(priority::StreamThread::VideoDecode);
    }

    /// Raises the calling thread, saying in the log what raised it or why nothing did once per
    /// outcome and stream: the stream's threads raised alike make one line, not one each.
    fn raise_thread(&self, thread: priority::StreamThread) {
        let level = priority::thread_level(thread, self.network_priority, self.decode_priority);
        let name = std::thread::current().name().unwrap_or("a stream thread").to_owned();
        let (outcome, line, warning) = match priority::raise_current_thread(level) {
            Ok(Some(raised)) => (format!("{raised}"), format!("Raised stream threads to {raised}, from {name} on"), false),
            Ok(None) => return,
            Err(e) => (format!("refused: {e}"), format!("Could not raise the priority of stream threads, from {name} on: {e}"), true),
        };
        if !first_outcome(&self.raise_outcomes, outcome) {
            return;
        }
        if warning { self.warn(&line) } else { self.log(&line) }
    }
}

/// Whether `outcome` is new to `seen`, which keeps it from then on.
pub(super) fn first_outcome(seen: &Mutex<Vec<String>>, outcome: String) -> bool {
    let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
    if seen.contains(&outcome) {
        return false;
    }
    seen.push(outcome);
    true
}

/// How long one session teardown waits in total for its threads to end. The session threads
/// leave promptly once their stop flags land (the 100 ms socket timeouts, the queue
/// shutdowns), so this is slack for a decoder or renderer wedged in a platform callback:
/// past it the thread is abandoned instead of blocking `stop` forever. It stays under the
/// Android app's 10 s stuck-stop report, so a Rust-side abandon is logged here long before
/// Java reports the stop as stuck; a stop wedged inside a decoder's own `stop`/`cleanup`
/// call (not a join) is named in the log here and Java's to report.
pub(super) const TEARDOWN_JOIN_BUDGET: Duration = Duration::from_secs(5);

/// What the video threads and the pings get to end even when sound that hung used up
/// [`TEARDOWN_JOIN_BUDGET`]: a video thread given no time counts as wedged, and that keeps the
/// app from starting another stream.
const TEARDOWN_VIDEO_GRACE: Duration = Duration::from_secs(2);

/// Stops and cleans up the audio renderer, naming it in the log while it hangs. One that
/// [can be left behind](AudioRenderer::can_be_left_behind) does it on a thread of its own until
/// `deadline`: an audio service that never answers then keeps no next stream from starting.
fn release_audio(renderer: Box<dyn AudioRenderer>, deadline: Instant, shared: &Arc<Shared>) {
    let release_here = |mut renderer: Box<dyn AudioRenderer>| {
        let warn = shared.clone();
        let watch = HangWatch::start("closing the sound output", move |line| warn.warn(line));
        renderer.stop();
        renderer.cleanup();
        drop(renderer);
        drop(watch);
    };
    if !renderer.can_be_left_behind() {
        return release_here(renderer);
    }
    let slot = Arc::new(Mutex::new(Some(renderer)));
    let taken = slot.clone();
    let release = move || {
        let renderer = taken.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(mut renderer) = renderer {
            renderer.stop();
            renderer.cleanup();
        }
    };
    match std::thread::Builder::new().name("AudioRelease".into()).spawn(release) {
        Ok(thread) => {
            let _ = join_bounded(thread, "AudioRelease", deadline, &|line| shared.warn(line));
        }
        Err(e) => {
            shared.warn(&format!("No thread to end the sound on, so it ends here: {e}"));
            let renderer = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some(renderer) = renderer {
                release_here(renderer);
            }
        }
    }
}

/// Whether `handle` ends by `deadline`. Unlike [`join_bounded_outcome`] it leaves the handle to the
/// caller, who can go on waiting.
pub(super) fn ends_by<T>(handle: &JoinHandle<T>, deadline: Instant) -> bool {
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}

/// Outcome of [`join_bounded_outcome`], distinguishing a thread that actually ended (normally
/// or by panic) from one abandoned past the teardown deadline that is still running.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum JoinOutcome<T> {
    Finished(T),
    Panicked,
    Abandoned,
}

/// Joins `handle` by `deadline`; past it the thread is abandoned: its handle is forgotten
/// (detached, never joined again) and [`JoinOutcome::Abandoned`] comes back so callers know
/// the thread (and any decoder/renderer handle it owns) is still alive.
pub(super) fn join_bounded_outcome<T>(
    handle: JoinHandle<T>,
    thread_name: &str,
    deadline: Instant,
    log: &dyn Fn(&str),
) -> JoinOutcome<T> {
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            log(&format!(
                "SEVERE: the {thread_name} thread did not end by the teardown deadline; \
                 abandoning it — its decoder/renderer handles leak with it and are never reused"
            ));
            std::mem::forget(handle);
            return JoinOutcome::Abandoned;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    match handle.join() {
        Ok(value) => JoinOutcome::Finished(value),
        Err(_) => {
            log(&format!("SEVERE: the {thread_name} thread panicked during teardown"));
            JoinOutcome::Panicked
        }
    }
}

/// Joins `handle` by `deadline`; past it the thread is abandoned: its handle is forgotten
/// (detached, never joined again) and `None` comes back, so the caller never reuses the
/// decoder or renderer that thread still holds. The wedged thread leaks with its captures
/// for as long as it runs; the session is already marked stopping, so nothing new is
/// handed to it. `None` also comes back when the thread panicked.
pub(super) fn join_bounded<T>(
    handle: JoinHandle<T>,
    thread_name: &str,
    deadline: Instant,
    log: &dyn Fn(&str),
) -> Option<T> {
    match join_bounded_outcome(handle, thread_name, deadline, log) {
        JoinOutcome::Finished(value) => Some(value),
        JoinOutcome::Panicked | JoinOutcome::Abandoned => None,
    }
}

pub(super) struct Microphone {
    pub(super) socket: UdpSocket,
    pub(super) target: SocketAddr,
    pub(super) cipher: aes::Aes128,
    pub(super) key_id: u32,
    pub(super) sequence: u16,
    pub(super) single_pkcs7: bool,
    pub(super) aead: Option<Box<rubylight_wire::aead_media::MicAeadSealer>>,
    pub(super) aead_buf: Vec<u8>,
    pub(super) started: Instant,
    pub(super) packet: [u8; microphone::MAX_PACKET_BYTES],
}

/// Teardown trait shared by [`CleanupGuard`] across audio renderers and video decoders.
pub(super) trait StopCleanup {
    fn stop(&mut self);
    fn cleanup(&mut self);
}

impl StopCleanup for Box<dyn AudioRenderer> {
    fn stop(&mut self) {
        AudioRenderer::stop(self.as_mut());
    }
    fn cleanup(&mut self) {
        AudioRenderer::cleanup(self.as_mut());
    }
}

impl StopCleanup for Box<dyn VideoDecoder> {
    fn stop(&mut self) {
        VideoDecoder::stop(self.as_mut());
    }
    fn cleanup(&mut self) {
        VideoDecoder::cleanup(self.as_mut());
    }
}

/// RAII guard ensuring an unstarted [`AudioRenderer`] or [`VideoDecoder`] runs `stop()` +
/// `cleanup()` if thread setup fails before the worker thread takes ownership.
pub(super) struct CleanupGuard<T: StopCleanup>(Option<T>);

impl<T: StopCleanup> CleanupGuard<T> {
    pub(super) fn new(inner: T) -> Self {
        Self(Some(inner))
    }

    pub(super) const fn empty() -> Self {
        Self(None)
    }

    pub(super) fn is_armed(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn take(&mut self) -> Option<T> {
        self.0.take()
    }
}

impl<T: StopCleanup> Drop for CleanupGuard<T> {
    fn drop(&mut self) {
        if let Some(mut inner) = self.0.take() {
            inner.stop();
            inner.cleanup();
        }
    }
}

/// Everything a session owns; filled stage by stage so a failed start tears down exactly
/// what it built.
pub(super) struct Parts {
    pub(super) shared: Arc<Shared>,
    pub(super) remote: Option<SocketAddr>,
    /// The local address toward the host when the session started.
    pub(super) local: Option<SocketAddr>,
    pub(super) outcome: Option<RtspOutcome>,
    pub(super) audio_socket: Option<UdpSocket>,
    pub(super) audio_pinger: Option<net::Pinger>,
    /// An input-only session's video pings, with no receive side behind them.
    pub(super) video_pinger: Option<net::Pinger>,
    pub(super) video_shared: Option<Arc<video::VideoShared>>,
    /// The video socket's receive buffer, as asked and as granted.
    pub(super) video_receive_buffer: Option<net::ReceiveBuffer>,
    pub(super) audio_shared: Arc<audio::AudioShared>,
    pub(super) control: Option<ControlHandle>,
    pub(super) control_thread: Option<JoinHandle<driver::Outcome>>,
    pub(super) video: Option<video::VideoStream>,
    pub(super) video_decoder: Option<Box<dyn VideoDecoder>>,
    pub(super) audio: Option<audio::AudioStream>,
    pub(super) audio_renderer: Option<Box<dyn AudioRenderer>>,
    pub(super) microphone: Arc<Mutex<Option<Microphone>>>,
    /// Where a roam's rebind leaves the receive threads' next sockets.
    pub(super) video_next_socket: Arc<net::NextSocket>,
    pub(super) audio_next_socket: Arc<net::NextSocket>,
    /// Present when both sides have roaming on.
    pub(super) roamer: Option<Arc<roam::Roamer>>,
    pub(super) roam_poll: Option<JoinHandle<()>>,
    /// Taken by the first teardown ([`super::SessionConfig::jumbo_path`]).
    pub(super) jumbo_path: Option<JumboPath>,
}

impl Parts {
    pub(super) fn new(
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
    pub(super) fn teardown(&mut self) -> bool {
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
        // Signal the control thread to flush final input releases and send the ENet disconnect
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
        if let Some(thread) = self.video_pinger.take().and_then(net::Pinger::signal_stop) {
            let _ = join_bounded(thread, "VideoPing", deadline, &log);
        }
        // Not waited for: only an abandoned video thread could still hold the figures.
        if let Some(path) = self.jumbo_path.take()
            && let (Some(video), Some(outcome)) = (&self.video_shared, &self.outcome)
            && let Some(stats) = video.try_stats()
        {
            path.stream_ended(outcome.config.packet_size, &stats);
        }
        if let Some(thread) = self.audio_pinger.take().and_then(net::Pinger::signal_stop) {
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
    pub(super) fn outlast_audio(&mut self) -> bool {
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

pub(super) fn rtsp_error_code(error: &RtspError) -> i32 {
    match error {
        RtspError::Status { code, .. } => *code,
        RtspError::Io(e) => e.raw_os_error().unwrap_or(error::FAILED),
        RtspError::PackedRefused(_) => error::PACKED_444_REFUSED,
        RtspError::Interrupted => error::FAILED,
        RtspError::Malformed(_)
        | RtspError::Encryption(_)
        | RtspError::Unsupported(_)
        | RtspError::InvalidConfig(_) => error::UNUSABLE_ANSWER,
    }
}

pub(super) fn io_code(e: &io::Error) -> i32 {
    e.raw_os_error().unwrap_or(error::FAILED)
}

/// The code a running session ends with after this device's own socket failed. An error that names no
/// lost connection (an address gone while roaming, say) would read as the PC's: it is a lost connection
/// too, and the log has the error itself.
pub(super) fn lost_code(e: &io::Error) -> i32 {
    let code = io_code(e);
    if nightjar_policy::recovery::transport_termination(code) {
        code
    } else {
        error::DISCONNECTED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_of_this_device_never_ends_the_stream_as_the_pcs_error() {
        // An address that is gone: Linux and Android, Windows.
        for code in [99, 10049, 22] {
            let gone = io::Error::from_raw_os_error(code);
            assert_eq!(lost_code(&gone), error::DISCONNECTED, "{code}");
        }
        // Apple's number for it is a known lost network there and keeps its number.
        let apple = lost_code(&io::Error::from_raw_os_error(49));
        assert!(nightjar_policy::recovery::transport_termination(apple));
        assert_eq!(apple == 49, cfg!(target_vendor = "apple"));
        assert_eq!(lost_code(&io::Error::from_raw_os_error(104)), 104);
        assert_eq!(lost_code(&io::Error::other("closed")), error::DISCONNECTED);
    }

    #[test]
    fn a_thread_that_ends_returns_its_value() {
        let handle = std::thread::spawn(|| 7);
        let lines = std::cell::RefCell::new(Vec::new());
        let value = join_bounded(
            handle,
            "test",
            Instant::now() + Duration::from_secs(10),
            &|line| lines.borrow_mut().push(line.to_owned()),
        );
        assert_eq!(value, Some(7));
        assert!(lines.borrow().is_empty());
    }

    /// A thread wedged past the deadline is abandoned (its handle forgotten) instead of
    /// blocking teardown forever, and the abandon is logged with the thread's name.
    #[test]
    fn a_wedged_thread_is_abandoned_at_the_deadline() {
        let (release, released) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let _ = released.recv();
            9
        });
        let lines = std::cell::RefCell::new(Vec::new());
        let began = Instant::now();
        let value = join_bounded(
            handle,
            "wedged",
            Instant::now() + Duration::from_millis(50),
            &|line| lines.borrow_mut().push(line.to_owned()),
        );
        assert_eq!(value, None, "an abandoned thread hands back no value to reuse");
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "the deadline ends the wait"
        );
        assert!(
            lines.borrow().iter().any(|line| line.contains("wedged")),
            "the abandon names the thread: {:?}",
            lines.borrow()
        );
        release.send(()).expect("release the wedged thread");
    }

    #[test]
    fn join_bounded_outcome_distinguishes_finished_panicked_and_abandoned() {
        let lines = std::cell::RefCell::new(Vec::new());
        let log = |line: &str| lines.borrow_mut().push(line.to_owned());

        let finished = std::thread::spawn(|| 42);
        assert_eq!(
            join_bounded_outcome(finished, "done", Instant::now() + Duration::from_secs(5), &log),
            JoinOutcome::Finished(42)
        );

        let panicked = std::thread::spawn(|| -> i32 { panic!("boom") });
        assert_eq!(
            join_bounded_outcome(panicked, "panic", Instant::now() + Duration::from_secs(5), &log),
            JoinOutcome::Panicked
        );

        let (release, released) = std::sync::mpsc::channel::<()>();
        let stuck = std::thread::spawn(move || {
            let _ = released.recv();
            1
        });
        assert_eq!(
            join_bounded_outcome(stuck, "stuck", Instant::now() + Duration::from_millis(30), &log),
            JoinOutcome::Abandoned
        );
        let _ = release.send(());
    }
}
