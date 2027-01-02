//! Control driver configuration, errors, shared thread state and [`ControlHandle`].

use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rubylight_protocol::roaming::PROBE_FLAG_MEDIA_REBOUND;

use super::super::messages::ClientMessage;
use super::super::session::{ControlSession, SendError};
use super::CONTROL_PEER_TIMEOUT;
use super::waker::Waker;
use crate::input::InputQueue;
use crate::roaming::LaunchSeq;

/// Where the driver reports a problem that does not stop the stream (a socket option the OS
/// refused).
#[derive(Clone)]
pub struct Warn(Arc<dyn Fn(&str) + Send + Sync>);

impl Warn {
    pub fn new(warn: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self(Arc::new(warn))
    }

    pub(super) fn say(&self, message: &str) {
        (self.0)(message);
    }
}

impl Default for Warn {
    fn default() -> Self {
        Self::new(|_| {})
    }
}

impl std::fmt::Debug for Warn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Warn")
    }
}

#[derive(Clone, Debug)]
pub struct DriverConfig {
    /// The host's control port (RTSP SETUP of `streamid=control`).
    pub remote: SocketAddr,
    /// Local address to bind; the unspecified address of the remote's family by default.
    pub local: Option<SocketAddr>,
    /// `X-SS-Connect-Data` from RTSP, passed with the ENet connect.
    pub connect_data: u32,
    /// Nightjar's network grace period: a longer peer timeout, and input held back while the
    /// host is silent. Up to [`CONTROL_PEER_TIMEOUT`] changes nothing.
    pub network_grace: Duration,
    pub connect_timeout: Duration,
    /// The stream comes from outside the home network: keep to `OUTSIDE_DATAGRAM`.
    pub outside: bool,
    pub linger: Duration,
    /// Send mouse and pen motion at once ([`InputQueue::set_unbatched`](nightjar_engine::input::queue::Queue::set_unbatched)).
    pub unbatched_input: bool,
    /// Never send input ([`InputQueue::disable`](nightjar_engine::input::queue::Queue::disable)), for remote monitor sessions.
    pub input_disabled: bool,
    /// The ANNOUNCE asked for controller speaker PCM (0x5602): the input queue binds
    /// PlayStation controllers and the session takes their blocks.
    pub ps_speaker: bool,
    /// The client's roaming setting. Probes go out only when the host also advertised
    /// roaming ([`super::HostCapabilities::client_roaming`]).
    pub roaming: bool,
    /// The roaming seqs sent under this launch key; a reconnect under the same key passes the
    /// earlier connection's, since the host rejects seqs it has seen.
    pub roam_seq: LaunchSeq,
    pub warn: Warn,
    /// Frame Warp's shared state: counts input as it leaves and takes the host's messages.
    pub frame_warp: Option<Arc<crate::frame_warp::FrameWarp>>,
    /// Session-start cancellation signal checked during [`super::connect`].
    pub interrupt: Option<crate::session::Interrupt>,
}

impl DriverConfig {
    pub fn new(remote: SocketAddr) -> Self {
        Self {
            remote,
            local: None,
            connect_data: 0,
            network_grace: Duration::ZERO,
            connect_timeout: Duration::from_secs(10),
            outside: false,
            linger: Duration::from_secs(2),
            unbatched_input: false,
            input_disabled: false,
            ps_speaker: false,
            roaming: false,
            roam_seq: LaunchSeq::default(),
            warn: Warn::default(),
            frame_warp: None,
            interrupt: None,
        }
    }

    pub(super) fn peer_timeout(&self) -> Duration {
        self.network_grace.max(CONTROL_PEER_TIMEOUT)
    }

    pub(super) fn grace_enabled(&self) -> bool {
        self.network_grace > CONTROL_PEER_TIMEOUT
    }
}

#[derive(Debug)]
pub enum ConnectError {
    Io(io::Error),
    /// No answer within the connect timeout.
    TimedOut,
    /// [`ControlHandle::stop`] was called while connecting.
    Interrupted,
    /// The host refused or dropped the connection attempt.
    Refused,
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "control stream socket: {error}"),
            Self::TimedOut => f.write_str("control stream connection timed out"),
            Self::Interrupted => f.write_str("control stream connection interrupted"),
            Self::Refused => f.write_str("the host refused the control stream connection"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<io::Error> for ConnectError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub use crate::control::model::Outcome;

pub(super) struct Shared {
    pub(super) session: Mutex<ControlSession>,
    pub(super) input: Mutex<InputQueue>,
    /// True for queued entries and input held during network grace. A direct
    /// sender can be busy on the socket without leaving any work for ENet.
    pub(super) input_pending: AtomicBool,
    /// Lightweight queue for [`crate::video::VideoSignal`]s from `VideoRecv`/`VideoDec`,
    /// drained by `ControlClient` before `session.poll()` so video threads never contend on
    /// `session` during AES-GCM crypto.
    pub(super) video_signals: Mutex<Vec<(Instant, crate::video::VideoSignal)>>,
    pub(super) stop: AtomicBool,
    /// A producer asked for a service after the last transmit: the control thread continues
    /// instead of waiting, even when its wake datagram was drained with the session's.
    pub(super) wake_pending: AtomicBool,
    pub(super) contact_lost: Arc<AtomicBool>,
    pub(super) rtt: Mutex<Option<(Duration, Duration)>>,
    /// The connection ended with the host's disconnect ([`ControlHandle::said_goodbye`]).
    pub(super) goodbye: AtomicBool,
    /// The host gave this device up in a silence ([`ControlHandle::gave_up`]).
    pub(super) gave_up: AtomicBool,
    /// Both sides have roaming on.
    pub(super) roaming: bool,
    /// PROBE flags of a [`ControlHandle::network_changed`] the control thread has not taken.
    pub(super) roam_request: Mutex<Option<u32>>,
    /// [`ControlHandle::hold_roaming`]: no attempts.
    pub(super) roam_held: AtomicBool,
    /// [`ControlHandle::take_rebind_wanted`]: a host silence's attempt went unanswered.
    pub(super) rebind_wanted: AtomicBool,
    /// A socket from [`ControlHandle::move_to`] the control thread has not moved to.
    pub(super) next_socket: Mutex<Option<UdpSocket>>,
    /// Where the control socket is bound, or moving to.
    pub(super) local: Mutex<SocketAddr>,
    /// A host address that proved possession of this session's AEAD keys (through decrypted
    /// control messages or AEAD media), allowing sibling media streams to admit replies from it.
    pub(super) authenticated_host_ip: Mutex<Option<IpAddr>>,
    pub(super) waker: Waker,
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Publish the queue state before unlocking, including on unwind from a
/// producer callback. Only holders of the input mutex change this flag.
pub(super) struct InputAccess<'a> {
    pub(super) queue: MutexGuard<'a, InputQueue>,
    pending: &'a AtomicBool,
}

impl Drop for InputAccess<'_> {
    fn drop(&mut self) {
        let pending = self.queue.has_work();
        if self.pending.load(Ordering::Relaxed) != pending {
            self.pending.store(pending, Ordering::Release);
        }
    }
}

impl Shared {
    pub(super) fn edit_input(&self) -> InputAccess<'_> {
        InputAccess {
            queue: lock(&self.input),
            pending: &self.input_pending,
        }
    }

    pub(super) fn input_for_transmit(&self, draining: bool) -> Option<InputAccess<'_>> {
        (draining || self.input_pending.load(Ordering::Acquire)).then(|| self.edit_input())
    }
}

/// Thread-safe access to a running control stream.
#[derive(Clone)]
pub struct ControlHandle {
    pub(super) shared: Arc<Shared>,
}

impl ControlHandle {
    fn wake(&self) {
        if !self.shared.wake_pending.swap(true, Ordering::AcqRel) {
            self.shared.waker.wake();
        }
    }

    /// Sends a control message; the error says why it was refused.
    pub fn send(&self, message: ClientMessage) -> Result<(), SendError> {
        self.with_session(|session| session.send(message))
    }

    /// Runs `f` on the session (video feedback, clock sync probes, HDR state) and wakes the
    /// control thread to send what it queued.
    pub fn with_session<R>(&self, f: impl FnOnce(&mut ControlSession) -> R) -> R {
        let result = f(&mut lock(&self.shared.session));
        self.wake();
        result
    }

    /// Runs `f` on the session without waking the control thread, for state that waits for
    /// its next service (at most `MAX_IDLE_WAIT`), such as per-frame connection quality.
    pub fn with_session_quiet<R>(&self, f: impl FnOnce(&mut ControlSession) -> R) -> R {
        f(&mut lock(&self.shared.session))
    }

    /// Enqueues video signals on a dedicated lightweight queue so `VideoRecv`/`VideoDec`
    /// never contend on `ControlSession` during AES-GCM encryption or decryption.
    pub fn push_video_signals(
        &self,
        now: Instant,
        signals: &mut Vec<crate::video::VideoSignal>,
        urgent: bool,
    ) {
        if signals.is_empty() {
            return;
        }
        {
            let mut pending = lock(&self.shared.video_signals);
            pending.extend(signals.drain(..).map(|signal| (now, signal)));
        }
        if urgent {
            self.wake();
        }
    }

    /// Runs `f` on the input queue and wakes the control thread if new work needs immediate
    /// transmission.
    pub fn with_input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
        let (result, should_wake) = {
            let mut input = self.shared.edit_input();
            let result = f(&mut input.queue);
            let should_wake = input.queue.needs_wake();
            (result, should_wake)
        };
        if should_wake {
            self.wake();
        }
        result
    }

    /// ENet's round-trip time and its variance, while connected.
    pub fn round_trip_time(&self) -> Option<(Duration, Duration)> {
        *lock(&self.shared.rtt)
    }

    /// Whether the connection ended because this session's host disconnected (with or without a
    /// reason), rather than going silent past the timeout.
    pub fn said_goodbye(&self) -> bool {
        self.shared.goodbye.load(Ordering::SeqCst)
    }

    /// Whether the host said, just back from a long silence, that the stream failed. That is
    /// reported as a lost connection; the host knows whether it ended for another reason
    /// ([`nightjar_policy::launch::code_after_silence`]).
    pub fn gave_up(&self) -> bool {
        self.shared.gave_up.load(Ordering::SeqCst)
    }

    /// Whether input is held back because the host has been silent through a grace period.
    pub fn contact_lost(&self) -> bool {
        self.shared.contact_lost.load(Ordering::Relaxed)
    }

    /// Whether the control stream is still connected and receiving from the host.
    pub fn is_alive(&self) -> bool {
        !self.shared.stop.load(Ordering::Acquire)
            && !self.shared.contact_lost.load(Ordering::Relaxed)
            && !self.shared.goodbye.load(Ordering::SeqCst)
            && !self.shared.gave_up.load(Ordering::SeqCst)
    }

    /// The host IP most recently proved to hold this session's AEAD keys, if any.
    pub(crate) fn authenticated_host_ip(&self) -> Option<IpAddr> {
        *lock(&self.shared.authenticated_host_ip)
    }

    /// Records a host IP that just passed cryptographic AEAD verification for this session.
    pub(crate) fn note_authenticated_host_ip(&self, ip: IpAddr) {
        *lock(&self.shared.authenticated_host_ip) = Some(ip.to_canonical());
    }

    /// The network toward the host changed: starts a roaming attempt, or restarts the
    /// running one. `media_rebound` says the media sockets moved to new ports. Returns false,
    /// and sends nothing, unless both the host and the client have roaming on.
    pub fn network_changed(&self, media_rebound: bool) -> bool {
        if !self.shared.roaming || self.shared.roam_held.load(Ordering::Acquire) {
            return false;
        }
        let flags = if media_rebound {
            PROBE_FLAG_MEDIA_REBOUND
        } else {
            0
        };
        let mut request = lock(&self.shared.roam_request);
        *request = Some(request.unwrap_or(0) | flags);
        drop(request);
        self.wake();
        true
    }

    /// Whether a host silence's roaming attempt went unanswered from the stream's ports
    /// ([`super::SILENT_REBIND_AFTER`]): the session should move every socket to new ports on
    /// the same address and call [`ControlHandle::network_changed`]. Taking it clears it, and so
    /// does the host when it is heard again first.
    pub fn take_rebind_wanted(&self) -> bool {
        self.shared.rebind_wanted.swap(false, Ordering::AcqRel)
    }

    /// Whether both the host and the client have roaming on.
    pub fn roaming(&self) -> bool {
        self.shared.roaming
    }

    /// Holds roaming off while the client is on a network it may not roam onto (a metered
    /// one without the opt-in): the running attempt ends with [`crate::roaming::RoamEvent::Held`],
    /// not as a failure, none starts, and the network grace period decides. False lets roaming run
    /// again.
    pub fn hold_roaming(&self, held: bool) {
        self.shared.roam_held.store(held, Ordering::Release);
        self.wake();
    }

    /// Where the control socket is bound, or moving to after [`ControlHandle::move_to`].
    pub fn local_addr(&self) -> SocketAddr {
        *lock(&self.shared.local)
    }

    /// Moves the control socket to a new port on `local`, as a network change does; a
    /// [`ControlHandle::network_changed`] should follow. Fails unless both sides have
    /// roaming on.
    pub fn move_to(&self, local: IpAddr) -> io::Result<()> {
        self.move_to_addr(SocketAddr::new(local, 0))
    }

    /// Moves the control socket to `local`, preserving IPv6 `scope_id` on link-local addresses.
    pub fn move_to_addr(&self, local: SocketAddr) -> io::Result<()> {
        let socket = self.bind_move_addr(local)?;
        self.move_to_socket(socket)
    }

    /// Binds the socket [`ControlHandle::move_to_addr`] moves to, so a caller moving other sockets
    /// too can bind them all before anything moves. Preserves IPv6 `scope_id`.
    pub fn bind_move_addr(&self, local: SocketAddr) -> io::Result<UdpSocket> {
        if !self.shared.roaming {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "roaming is off for this session",
            ));
        }
        if self.local_addr().is_ipv4() != local.is_ipv4() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the control socket cannot change address family",
            ));
        }
        let mut bind_addr = local;
        bind_addr.set_port(0);
        let socket = UdpSocket::bind(bind_addr)?;
        // What rusty_enet's init sets on a UdpSocket.
        socket.set_nonblocking(true)?;
        socket.set_broadcast(true)?;
        Ok(socket)
    }

    /// Moves the control socket to `socket`, from [`ControlHandle::bind_move_addr`].
    pub fn move_to_socket(&self, socket: UdpSocket) -> io::Result<()> {
        let address = socket.local_addr()?;
        if self.local_addr().is_ipv4() != address.is_ipv4() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the control socket cannot change address family",
            ));
        }
        *lock(&self.shared.next_socket) = Some(socket);
        *lock(&self.shared.local) = address;
        // Woken on the old socket, the control thread moves; later wakes go to the new one.
        self.wake();
        self.shared.waker.retarget(address);
        Ok(())
    }

    /// Ends the stream: queued input is sent, then the peer disconnects.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Release);
        lock(&self.shared.input).stop();
        self.wake();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::control::negotiation::{HostCapabilities, encryption};
    use crate::control::session::SessionOptions;

    pub(crate) fn test_handle(bind: &str) -> io::Result<ControlHandle> {
        let socket = UdpSocket::bind(bind)?;
        let bound = socket.local_addr()?;
        let waker = Waker::new(bound)?;
        let caps = HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 3,
            encryption_enabled: encryption::CONTROL_V2,
            control_messages: Vec::new(),
            client_roaming: true,
            direct_input: false,
            progress_ping: false,
            cursor_shape_large: false,
            cursor_state: false,
        };
        let input = InputQueue::new(&caps);
        let session = ControlSession::new(caps, &[0; 16], SessionOptions::default());
        Ok(ControlHandle {
            shared: Arc::new(Shared {
                session: Mutex::new(session),
                input_pending: AtomicBool::new(!input.is_empty()),
                input: Mutex::new(input),
                video_signals: Mutex::new(Vec::new()),
                stop: AtomicBool::new(false),
                wake_pending: AtomicBool::new(false),
                contact_lost: Arc::new(AtomicBool::new(false)),
                rtt: Mutex::new(None),
                goodbye: AtomicBool::new(false),
                gave_up: AtomicBool::new(false),
                roaming: true,
                roam_request: Mutex::new(None),
                roam_held: AtomicBool::new(false),
                rebind_wanted: AtomicBool::new(false),
                next_socket: Mutex::new(None),
                local: Mutex::new(bound),
                authenticated_host_ip: Mutex::new(None),
                waker,
            }),
        })
    }

    #[test]
    fn idle_transmit_skips_a_busy_producer_and_observes_its_fallback() {
        let handle = test_handle("127.0.0.1:0").unwrap();
        let now = Instant::now();
        let mut packets = Vec::new();
        // Drain the initial haptics enable.
        handle
            .shared
            .input_for_transmit(false)
            .unwrap()
            .queue
            .drain(now, false, &mut packets);
        packets.clear();
        let producer = handle.clone();
        let (entered, busy) = std::sync::mpsc::channel();
        let (release, proceed) = std::sync::mpsc::channel();
        let timeout = Duration::from_secs(5);
        let worker = std::thread::spawn(move || {
            producer.with_input(|queue| {
                entered.send(()).unwrap();
                proceed.recv_timeout(timeout).unwrap();
                queue.send_mouse_move(7, -3).unwrap();
                queue.send_mouse_button(1, true).unwrap();
            });
        });
        busy.recv_timeout(timeout).unwrap();
        assert!(handle.shared.input_for_transmit(false).is_none());
        release.send(()).unwrap();
        worker.join().unwrap();
        assert!(handle.shared.wake_pending.load(Ordering::Acquire));
        // During network grace, the queue can have no entries but still owe
        // the recovered connection its held state.
        handle
            .shared
            .input_for_transmit(false)
            .unwrap()
            .queue
            .drain(now, true, &mut packets);
        assert!(packets.is_empty());
        handle
            .shared
            .input_for_transmit(false)
            .unwrap()
            .queue
            .drain(now, false, &mut packets);
        assert!(!packets.is_empty());
        assert!(handle.shared.input_for_transmit(false).is_none());
        assert!(handle.shared.input_for_transmit(true).is_some());
    }

    #[test]
    fn move_to_socket_rejects_address_family_mismatch() {
        let v4_handle = test_handle("127.0.0.1:0").expect("bind IPv4 loopback handle");
        let orig_v4 = v4_handle.local_addr();

        if let Ok(v6_sock) = UdpSocket::bind("[::1]:0") {
            let err = v4_handle
                .move_to_socket(v6_sock)
                .expect_err("IPv4 handle must reject IPv6 socket");
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(v4_handle.local_addr(), orig_v4);
            assert!(lock(&v4_handle.shared.next_socket).is_none());
            assert_eq!(v4_handle.shared.waker.target(), orig_v4);
        }

        if let Ok(v6_handle) = test_handle("[::1]:0") {
            let orig_v6 = v6_handle.local_addr();
            let v4_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
            let err = v6_handle
                .move_to_socket(v4_sock)
                .expect_err("IPv6 handle must reject IPv4 socket");
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(v6_handle.local_addr(), orig_v6);
            assert!(lock(&v6_handle.shared.next_socket).is_none());
            assert_eq!(v6_handle.shared.waker.target(), orig_v6);
        }

        // Same-family move still succeeds and updates local_addr / next_socket / waker.
        let v4_next = UdpSocket::bind("127.0.0.1:0").unwrap();
        let next_addr = v4_next.local_addr().unwrap();
        v4_handle
            .move_to_socket(v4_next)
            .expect("same-family IPv4 move should succeed");
        assert_eq!(v4_handle.local_addr(), next_addr);
        assert!(lock(&v4_handle.shared.next_socket).is_some());
        assert_eq!(v4_handle.shared.waker.target(), next_addr);
    }

    #[test]
    fn roaming_and_stop_methods_set_wake_pending() {
        let handle = test_handle("127.0.0.1:0").expect("bind handle");
        assert!(!handle.shared.wake_pending.load(Ordering::Acquire));

        assert!(handle.network_changed(true));
        assert!(
            handle.shared.wake_pending.swap(false, Ordering::AcqRel),
            "network_changed must arm wake_pending"
        );

        handle.hold_roaming(true);
        assert!(
            handle.shared.wake_pending.swap(false, Ordering::AcqRel),
            "hold_roaming must arm wake_pending"
        );
        handle.hold_roaming(false);
        assert!(handle.shared.wake_pending.swap(false, Ordering::AcqRel));

        let next = UdpSocket::bind("127.0.0.1:0").unwrap();
        handle.move_to_socket(next).unwrap();
        assert!(
            handle.shared.wake_pending.swap(false, Ordering::AcqRel),
            "move_to_socket must arm wake_pending"
        );

        handle.stop();
        assert!(
            handle.shared.wake_pending.load(Ordering::Acquire),
            "stop must arm wake_pending"
        );
        assert!(handle.shared.stop.load(Ordering::Acquire));
    }
}
