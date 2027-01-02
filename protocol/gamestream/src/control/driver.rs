//! Runs a [`ControlSession`] and an [`InputQueue`] over ENet (rusty_enet, which the Rubylight
//! host also uses).
//!
//! [`connect`] opens the ENet peer with the control stream's 48 channels and the RTSP
//! connect data, and returns a [`ControlClient`] to run on a thread of the caller's choosing
//! and a [`ControlHandle`] for every other thread. The handle wakes the client through a
//! loopback datagram, so it sleeps on its socket between ENet timers.
//!
//! Teardown follows Nightjar's patched `stopControlStream`: queued input is drained, then the
//! peer disconnects gracefully and lingers up to two seconds for the host's acknowledgement,
//! unless the host already sent a disconnect or a termination message, or has been silent too
//! long to send one.
//!
//! When the host advertised roaming and [`DriverConfig::roaming`] is on, the driver also runs
//! [`Roaming`] beside ENet on the same socket: it sets roaming datagrams aside before ENet
//! sees them, and starts an attempt on [`ControlHandle::network_changed`] or after a second
//! without a word from the host.
//! Modified 2026-12-30 by [Rubylight](https://github.com/RamazanKara/Rubylight) for clipboard delivery.

pub(crate) mod direct_input;
mod handle;
#[cfg(test)]
pub(crate) use handle::tests::test_handle;
mod socket;
mod waker;

pub use handle::{ConnectError, ControlHandle, DriverConfig, Outcome, Warn};

use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use handle::{lock, Shared};
#[cfg(test)]
use socket::{enet_disconnect, poll_millis, Marking};
use socket::{datagram_lost, mark_for_connect, ControlSocket, ReadinessWaiter, SendFailures};
#[cfg(test)]
use waker::wake_bind;
use waker::Waker;

use rand_core::{OsRng, RngCore};
#[cfg(test)]
use rubylight_protocol::roaming::PROBE_FLAG_MEDIA_REBOUND;
#[cfg(test)]
use rusty_enet::{PacketReceived, MTU_MAX};
use rusty_enet::{Event, Host, HostSettings, Packet, PacketKind, Peer, PeerID, PeerState};

use super::events::ControlEvent;
use super::messages::FrameFecStatus;
use super::negotiation::HostCapabilities;
use super::session::{ControlSession, SessionOptions};
use super::wire::{channel, Delivery};
use crate::crypto::Key;
use crate::input::queue::InputBatch;
use crate::input::InputQueue;
use crate::priority;
use crate::roaming::{RoamEvent, RoamTrigger, Roaming};
use crate::video::VideoSignal;

/// The ENet peer timeout without a network grace period.
pub const CONTROL_PEER_TIMEOUT: Duration = Duration::from_secs(10);
/// With a grace period, input is held back once nothing has come from the host this long.
pub const INPUT_CONTACT_LOST_AFTER: Duration = Duration::from_millis(1000);
/// While ENet's reliable window is full, input stays in the [`InputQueue`] (where a controller
/// state updates in place and motion merges) until it holds this many entries.
const INPUT_HOLD_LIMIT: usize = crate::input::queue::MAX_QUEUED / 2;
/// Receives that may still follow a host's disconnect are awaited this long.
const DISCONNECT_RECEIVE_WAIT: Duration = Duration::from_millis(100);
/// A disconnect handed back to ENet that ENet ignored (another session's) is forgotten after.
const DISCONNECT_PROCESS_WAIT: Duration = Duration::from_secs(1);
/// A host silent this long at the stop gets no linger: it will not acknowledge the disconnect. A
/// short blip toward a live host stays below it, so a clean stop still reaches it.
const SILENT_STOP_AFTER: Duration = Duration::from_secs(2);
/// A PC gives a silent device up after ten seconds and says so with its general failure code. After
/// a silence this long that code is the silence's, not a failure of the PC's own
/// ([`speaks_of_silence`]).
const LOST_AFTER_SILENCE: Duration = Duration::from_secs(5);
/// How long after such a silence the message may still come: ENet waits longer between its resends
/// the longer they stay unanswered.
const SILENCE_NEWS_WAIT: Duration = Duration::from_secs(5);
/// The largest control datagram of a stream from outside, ENet's header included: with the IP and
/// UDP headers it stays under the 1280 bytes that IPv6 asks of every route, where mobile data and
/// tunnels may lose ENet's usual 1392. A full arrival report still goes in one piece.
const OUTSIDE_DATAGRAM: u16 = 1200;
/// Longest sleep between control-thread services. A datagram ends the wait at once and ENet's own
/// resend and ping deadlines end it when sooner; this cap only bounds what neither reports, such
/// as a timer that moved after the wait began.
const MAX_IDLE_WAIT: Duration = Duration::from_millis(50);
/// After a failed roaming attempt, the next silence starts another this long later at the
/// earliest.
const ROAM_RETRY_AFTER: Duration = Duration::from_secs(10);
/// A host silence's roaming attempt that the host has not answered for this long moves the
/// stream to new ports on the same address and starts over from there. Windows Firewall, when
/// the PC's network changes from Public to Private (a few seconds after it wakes from sleep),
/// rebuilds its filters and keeps blocking every connection it caught in between, while a new
/// one from another port is let through. The host's roaming then moves the session to the new
/// ports, before its own timeout ends it.
pub const SILENT_REBIND_AFTER: Duration = Duration::from_millis(1500);

/// How long the control thread may sleep before its next service: the earliest of ENet's next
/// resend or ping (`enet`) and the session, roaming, and held-disconnect timers, capped at
/// `MAX_IDLE_WAIT`. A timer already due gives zero, so a due timer is served at once.
fn service_wait(now: Instant, enet: Option<Duration>, timers: [Option<Instant>; 3]) -> Duration {
    let mut wait = MAX_IDLE_WAIT;
    if let Some(enet) = enet {
        wait = wait.min(enet);
    }
    for timer in timers.into_iter().flatten() {
        wait = wait.min(timer.saturating_duration_since(now));
    }
    wait
}

/// Whether the stop's linger would wait for nothing: a host silent past [`SILENT_STOP_AFTER`]
/// (ENet's pings go out several times a second) will not acknowledge the disconnect either.
fn lingers_for_nothing(last_receive: Option<Instant>, now: Instant) -> bool {
    last_receive.is_some_and(|at| now.saturating_duration_since(at) >= SILENT_STOP_AFTER)
}

/// Whether a failure the PC reports at `now` may only be that it lost this device: the network was
/// away for longer than [`LOST_AFTER_SILENCE`] and is just back.
fn speaks_of_silence(back_from_silence: Option<Instant>, now: Instant) -> bool {
    back_from_silence.is_some_and(|at| now.saturating_duration_since(at) < SILENCE_NEWS_WAIT)
}

/// Whether an [`Event::Disconnect`] at `now` is the host's goodbye: a host disconnect went to ENet
/// just before, and ENet took it. A disconnect ENet ignored (another session's) is forgotten after
/// [`DISCONNECT_PROCESS_WAIT`], so a timeout later is no goodbye.
fn is_goodbye(disconnect_handed: Option<Instant>, now: Instant) -> bool {
    disconnect_handed.is_some_and(|at| now.saturating_duration_since(at) < DISCONNECT_PROCESS_WAIT)
}

/// The control thread's side: owns the ENet host.
pub struct ControlClient {
    host: Host<ControlSocket>,
    peer: PeerID,
    shared: Arc<Shared>,
    config: DriverConfig,
    disconnect_held_since: Option<Instant>,
    disconnect_released_at: Option<Instant>,
    /// Present when both sides have roaming on.
    roaming: Option<Roaming>,
    /// Present when the host advertised `a=x-rl-direct-input:1` and input is enabled.
    direct_input: Option<Arc<direct_input::DirectInputSender>>,
    roam_triggers: RoamTriggers,
    roam_events: Vec<RoamEvent>,
    /// Taken input, kept in a reusable flat buffer so each pass allocates nothing per packet.
    input: InputBatch,
    /// Queued video signals swapped out of `shared.video_signals` before `session.poll()`.
    video_signals: Vec<(Instant, VideoSignal)>,
    /// Queued control datagrams, kept for the same reason.
    outgoing: Vec<super::session::Outgoing>,
    /// Input was left queued because ENet's reliable window was full.
    input_waits_for_window: bool,
}

/// When the driver starts, restarts and ends roaming attempts.
#[derive(Debug, Default)]
struct RoamTriggers {
    /// When the host had last been heard as the latest attempt started: a silence starts at
    /// most one attempt, and a host heard again ends one it started.
    contact: Option<Instant>,
    /// After a failed attempt, no silence starts another before this.
    retry_at: Option<Instant>,
    /// Roaming is held ([`ControlHandle::hold_roaming`]).
    held: bool,
    /// The running silence's attempt already asked for new ports ([`SILENT_REBIND_AFTER`]).
    rebind_asked: bool,
}

impl RoamTriggers {
    /// Acts on a network change (`request`, its PROBE flags), the host last heard at
    /// `contact`, and the hold on roaming.
    fn update(
        &mut self,
        roaming: &mut Roaming,
        now: Instant,
        contact: Option<Instant>,
        request: Option<u32>,
        held: bool,
    ) {
        let hold_starts = held && !self.held;
        self.held = held;
        if held {
            // No probes from a network roaming may not use: the grace period decides. Not a
            // failure, so no backoff after it.
            if hold_starts {
                roaming.hold();
                // Once lifted, a silence that lasts starts an attempt again.
                self.contact = None;
            }
        } else if let Some(flags) = request {
            self.contact = contact;
            roaming.start(now, RoamTrigger::NetworkChanged, flags, OsRng.next_u64());
        } else if roaming.trigger() == Some(RoamTrigger::HostSilent) {
            if contact != self.contact {
                roaming.cancel(now);
            }
        } else if roaming.trigger().is_none()
            && contact != self.contact
            && contact.is_some_and(|at| now.duration_since(at) >= INPUT_CONTACT_LOST_AFTER)
            && !self.retry_at.is_some_and(|at| now < at)
        {
            self.contact = contact;
            self.rebind_asked = false;
            roaming.start(now, RoamTrigger::HostSilent, 0, OsRng.next_u64());
        }
    }

    /// Whether the running silence's attempt should move the stream to new ports now: once
    /// per attempt, after [`SILENT_REBIND_AFTER`] without an answer.
    fn rebind_due(&mut self, roaming: &Roaming, now: Instant) -> bool {
        let due = !self.held
            && !self.rebind_asked
            && roaming
                .unanswered_silence(now)
                .is_some_and(|silent| silent >= SILENT_REBIND_AFTER);
        if due {
            self.rebind_asked = true;
        }
        due
    }

    /// After a failed attempt the peer may live on through a long grace period: the next
    /// silence may start another attempt, [`ROAM_RETRY_AFTER`] later at the earliest.
    fn ended(&mut self, now: Instant, events: &[RoamEvent]) {
        if events
            .iter()
            .any(|event| matches!(event, RoamEvent::Failed { .. }))
        {
            self.contact = None;
            self.retry_at = Some(now + ROAM_RETRY_AFTER);
        }
    }
}

/// Sets up a connected host peer: how long ENet waits before it gives up and how it resends.
/// Public for the outage test (tests/enet_outage.rs).
#[doc(hidden)]
pub fn configure_peer<S: rusty_enet::Socket>(peer: &mut Peer<S>, timeout: Duration) {
    let timeout = timeout.as_millis().min(u128::from(u32::MAX)) as u32;
    // Give up after the (grace) timeout. The limit only decides when ENet may give up, not how
    // long it waits between resends.
    peer.set_timeout(2, timeout, timeout);
    // ENet's packet throttle shrinks the reliable window toward one MTU (and drops unreliable
    // packets) for every acknowledgement slower than the last round trip plus twice its
    // variance: jitter on a mobile or VPN link, not congestion. Control traffic is a few kB/s,
    // so it keeps the full window and input leaves at once instead of after the next
    // acknowledgement (nightjar#97).
    peer.set_throttle(
        rusty_enet::consts::PEER_PACKET_THROTTLE_INTERVAL,
        rusty_enet::consts::PEER_PACKET_THROTTLE_ACCELERATION,
        0,
    );
    // ENet doubles the wait before each resend, up to two seconds, so a button pressed in a
    // short dropout could wait about as long again after it. Resend at least every two round
    // trips plus variance, and no more often than every 30 ms on a fast link.
    peer.set_resend_cap(2, 30);
    // After a second or more of silence, resend with the host's first datagram.
    peer.set_resend_after_silence(true);
    peer.set_bulk_channel(rubylight_protocol::control::BULK_CHANNEL);
}

/// Connects the control stream and queues Start A and B. Blocks up to the connect timeout.
pub fn connect(
    config: DriverConfig,
    caps: HostCapabilities,
    key: &Key,
    options: SessionOptions,
) -> Result<(ControlClient, ControlHandle), ConnectError> {
    if config
        .interrupt
        .as_ref()
        .is_some_and(crate::session::Interrupt::is_interrupted)
    {
        return Err(ConnectError::Interrupted);
    }
    let local = config.local.unwrap_or_else(|| match config.remote {
        SocketAddr::V4(_) => SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 0),
        SocketAddr::V6(_) => SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), 0),
    });
    let socket = UdpSocket::bind(local)?;
    // Marked before connecting, as the former C engine did: the connect retransmissions below take
    // the marking off again for routes that drop it.
    let marking = mark_for_connect(&socket, local.is_ipv6(), &config.warn);
    let bound = socket.local_addr()?;
    let waker = Waker::new(bound)?;
    let roaming = config.roaming && caps.client_roaming;
    let direct_input_enabled = caps.direct_input && !config.input_disabled;
    let waiter = ReadinessWaiter::new(&socket);
    let control_socket = ControlSocket {
        socket,
        waiter,
        host_ip: None,
        roam_inbox: VecDeque::new(),
        roaming,
        intercept: true,
        held_disconnect: None,
        held_unsequenced: false,
        reinject: None,
        last_receive: None,
        back_from_silence: None,
        disconnect_handed: None,
        marking: Some(marking),
        marked: true,
        flow: priority::open_control_flow(|m| config.warn.say(m)),
        send_failures: SendFailures::default(),
        warn: config.warn.clone(),
    };
    let settings = HostSettings {
        peer_limit: 1,
        channel_limit: channel::COUNT,
        round_up_srtt: true,
        lenient_peer_address: true,
        ..Default::default()
    };
    let mut host = Host::new(control_socket, settings).map_err(|error| match error {
        rusty_enet::error::HostNewError::FailedToInitializeSocket(error) => ConnectError::Io(error),
        rusty_enet::error::HostNewError::BadParameter(_) => {
            ConnectError::Io(io::ErrorKind::InvalidInput.into())
        }
    })?;
    if config.outside {
        // The PC takes the smaller of its size and this one, so it counts in both directions.
        host.set_mtu(OUTSIDE_DATAGRAM)
            .map_err(|_| ConnectError::Io(io::ErrorKind::InvalidInput.into()))?;
    }
    let peer = host
        .connect(config.remote, channel::COUNT, config.connect_data)
        .map_err(|_| ConnectError::Io(io::ErrorKind::AddrNotAvailable.into()))?
        .id();
    let mut input = InputQueue::new(&caps);
    input.set_unbatched(config.unbatched_input);
    input.set_frame_warp(config.frame_warp.clone());
    if config.input_disabled {
        input.disable();
    }
    let speaker_owners = config
        .ps_speaker
        .then(|| Arc::new(super::ps_speaker::Owners::default()));
    input.set_ps_speaker(speaker_owners.clone());
    let shared = Arc::new(Shared {
        input_pending: AtomicBool::new(!input.is_empty()),
        input: Mutex::new(input),
        video_signals: Mutex::new(Vec::new()),
        session: Mutex::new({
            let mut session = ControlSession::new(caps, key, options);
            session.set_frame_warp(config.frame_warp.clone());
            if let Some(owners) = speaker_owners {
                session.set_ps_speaker(owners);
            }
            session
        }),
        stop: AtomicBool::new(false),
        wake_pending: AtomicBool::new(false),
        contact_lost: Arc::new(AtomicBool::new(false)),
        rtt: Mutex::new(None),
        goodbye: AtomicBool::new(false),
        gave_up: AtomicBool::new(false),
        roaming,
        roam_request: Mutex::new(None),
        roam_held: AtomicBool::new(false),
        rebind_wanted: AtomicBool::new(false),
        next_socket: Mutex::new(None),
        local: Mutex::new(bound),
        authenticated_host_ip: Mutex::new(None),
        waker,
    });
    let handle = ControlHandle {
        shared: shared.clone(),
    };
    let _interrupt_guard = config.interrupt.as_ref().map(|interrupt| {
        let stop = shared.clone();
        interrupt.on_interrupt(move || {
            stop.stop.store(true, Ordering::Release);
            if !stop.wake_pending.swap(true, Ordering::AcqRel) {
                stop.waker.wake();
            }
        })
    });
    let deadline = Instant::now() + config.connect_timeout;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            host.peer_mut(peer).reset();
            return Err(ConnectError::Interrupted);
        }
        match host.service()? {
            Some(Event::Connect { .. }) => {
                let peer_ip = host
                    .peer(peer)
                    .address()
                    .map_or(config.remote.ip(), |addr| addr.ip())
                    .to_canonical();
                let sock = host.socket_mut();
                sock.host_ip = Some(peer_ip);
                sock.last_receive = Some(Instant::now());
                sock.marking = None;
                break;
            }
            Some(Event::Disconnect { .. }) => return Err(ConnectError::Refused),
            Some(Event::Receive { .. }) => {}
            None => {
                let now = Instant::now();
                if shared.stop.load(Ordering::Acquire) {
                    host.peer_mut(peer).reset();
                    return Err(ConnectError::Interrupted);
                }
                if now >= deadline {
                    host.peer_mut(peer).reset();
                    // No datagram ever left: say why rather than that the host was silent.
                    if let Some(error) = host.socket_mut().send_failures.take_if_none_sent() {
                        return Err(ConnectError::Io(error));
                    }
                    return Err(ConnectError::TimedOut);
                }
                let wait = service_wait(
                    now,
                    host.next_service_in(peer),
                    [Some(deadline), None, None],
                );
                host.socket().wait(wait);
            }
        }
    }
    // Send the verify acknowledgement now.
    host.flush();
    configure_peer(host.peer_mut(peer), config.peer_timeout());
    lock(&shared.session).start(Instant::now());
    let direct_input = if direct_input_enabled {
        host.socket().socket.try_clone().ok().map(|cloned| {
            let remote = host
                .peer(peer)
                .address()
                .unwrap_or(config.remote);
            let sender = Arc::new(direct_input::DirectInputSender::new(
                *key,
                cloned,
                remote,
                shared.contact_lost.clone(),
            ));
            lock(&shared.input).set_direct_input(Some(sender.clone()));
            sender
        })
    } else {
        None
    };
    let client = ControlClient {
        host,
        peer,
        shared,
        roaming: roaming
            .then(|| Roaming::with_seq(key, config.peer_timeout(), config.roam_seq.clone())),
        direct_input,
        config,
        disconnect_held_since: None,
        disconnect_released_at: None,
        roam_triggers: RoamTriggers::default(),
        roam_events: Vec::new(),
        input: InputBatch::default(),
        video_signals: Vec::new(),
        outgoing: Vec::new(),
        input_waits_for_window: false,
    };
    Ok((client, handle))
}

fn apply_video_signal(session: &mut ControlSession, signal: VideoSignal, now: Instant) {
    match signal {
        VideoSignal::RequestIdr => session.request_idr_frame(),
        VideoSignal::RetryIdr => session.retry_idr_frame(),
        VideoSignal::IdrDecoded { frame } => session.idr_decoded(frame),
        VideoSignal::InvalidateFrames { first, last } => session.frame_loss(first, last),
        VideoSignal::FecStatus(status) => session.frame_fec_status(FrameFecStatus {
            frame_index: status.frame_index,
            highest_received_sequence: status.highest_received_sequence,
            next_contiguous_sequence: status.next_contiguous_sequence,
            missing_before_highest_received: status.missing_before_highest,
            total_data_packets: status.total_data_packets,
            total_parity_packets: status.total_parity_packets,
            received_data_packets: status.received_data_packets,
            received_parity_packets: status.received_parity_packets,
            fec_percentage: status.fec_percentage,
            multi_fec_block_index: status.block_index,
            multi_fec_block_count: status.block_count,
        }),
        VideoSignal::FecBlock(block) => session.fec_block(block, now),
        VideoSignal::FrameReceived { frame, ltr } => session.frame_complete(frame, ltr),
        VideoSignal::FrameSeen { frame } => session.frame_seen(frame, now),
        VideoSignal::TransportFeedback(report) => session.transport_feedback(report),
    }
}

fn packet(data: Vec<u8>, delivery: Delivery) -> Packet {
    let kind = match delivery {
        Delivery::Reliable => PacketKind::Reliable,
        Delivery::Unreliable => PacketKind::Unreliable { sequenced: true },
        Delivery::Unsequenced => PacketKind::Unreliable { sequenced: false },
    };
    Packet::new(data, kind)
}

impl ControlClient {
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.host.socket().socket.local_addr()
    }

    fn contact_lost(&self, now: Instant) -> bool {
        if self.host.peer(self.peer).state() != PeerState::Connected {
            return true;
        }
        if !self.config.grace_enabled() {
            return false;
        }
        self.host
            .socket()
            .last_receive
            .is_some_and(|at| now.duration_since(at) >= INPUT_CONTACT_LOST_AFTER)
    }

    /// Moves queued input and control messages into ENet. Returns the next timer.
    fn transmit(&mut self, now: Instant, drain_input: bool) -> Option<Instant> {
        let contact_lost = self.contact_lost(now);
        self.shared
            .contact_lost
            .store(contact_lost, Ordering::Relaxed);
        self.input.clear();
        // ENet sends reliable data only while what is in transit fits the throttled window; past
        // it, every packet handed over waits there unchanged and leaves in a burst at the next
        // acknowledgement. On a jittery 60 ms link that held about 20 stale controller states
        // and sent them all late (nightjar#97). Leave input in the queue instead, where a newer
        // controller state replaces the queued one, as moonlight-common-c waits for its packet to
        // leave and merges the newer state meanwhile.
        self.input_waits_for_window = false;
        let mut watch_line = None;
        let input_wake = if let Some(mut input) = self.shared.input_for_transmit(drain_input) {
            let queue = &mut *input.queue;
            let wake = if drain_input {
                queue.drain_batch(now, contact_lost, &mut self.input);
                None
            } else {
                let hold_reliable = !contact_lost
                    && queue.len() < INPUT_HOLD_LIMIT
                    && self.host.peer(self.peer).has_unsent_reliable();
                let (wake, waited) =
                    queue.poll_batch_with_window(now, contact_lost, hold_reliable, &mut self.input);
                // The acknowledgement that opens the window wakes the loop (see `run`).
                self.input_waits_for_window = waited;
                wake
            };
            watch_line = queue.watch_line(now, drain_input);
            wake
        } else {
            None
        };
        if let Some(line) = watch_line {
            self.config.warn.say(&line);
        }
        self.video_signals.clear();
        {
            let mut pending = lock(&self.shared.video_signals);
            if !pending.is_empty() {
                std::mem::swap(&mut *pending, &mut self.video_signals);
            }
        }
        self.outgoing.clear();
        let session_wake = {
            let mut session = lock(&self.shared.session);
            for (at, signal) in self.video_signals.drain(..) {
                apply_video_signal(&mut session, signal, at);
            }
            self.input
                .for_each(|message_type, data, channel, delivery| {
                    let _ = session.send_input_as(message_type, data, channel, delivery);
                });
            let wake = session.poll(now);
            self.outgoing
                .extend(std::iter::from_fn(|| session.poll_transmit()));
            wake
        };
        let mut queued = false;
        let peer = self.host.peer_mut(self.peer);
        let channels = peer.channel_count();
        for out in self.outgoing.drain(..) {
            let channel = if usize::from(out.channel) < channels {
                out.channel
            } else {
                channel::GENERIC
            };
            // A peer that is no longer connected reports a disconnect from service().
            if peer.send(channel, &packet(out.datagram, out.delivery)).is_ok() {
                queued = true;
            }
        }
        if queued {
            // Flush queued input/control datagrams immediately before service() processes
            // incoming events so outgoing packets leave in the same turn.
            self.host.flush();
        }
        // After ENet's datagram, so events that travel over ENet alone keep their place.
        let messages_left = !self.host.peer(self.peer).has_unsent_reliable();
        let repeat_wake = self
            .shared
            .input_for_transmit(false)
            .and_then(|mut input| input.queue.poll_repeat(Instant::now(), messages_left));
        [input_wake, session_wake, repeat_wake]
            .into_iter()
            .flatten()
            .min()
    }

    /// Services ENet until it has no event. Returns whether any arrived, or an error.
    fn service(&mut self) -> io::Result<bool> {
        let mut any = false;
        let mut confirmed = None;
        while let Some(event) = self.host.service()? {
            any = true;
            let now = Instant::now();
            let mut session = lock(&self.shared.session);
            match event {
                Event::Receive { packet, .. } => {
                    let back = self.host.socket().back_from_silence;
                    session.set_after_silence(speaks_of_silence(back, now));
                    if session.handle_datagram(now, packet.data()).is_ok()
                        && let Some(host_ip) = self.host.socket().host_ip
                    {
                        *lock(&self.shared.authenticated_host_ip) = Some(host_ip.to_canonical());
                    }
                    if session.gave_up() {
                        // Before the termination it brings, as for a goodbye below.
                        self.shared.gave_up.store(true, Ordering::SeqCst);
                        self.config.warn.say(
                            "The PC ended the stream while the network was away: it counts as a lost connection unless the PC names another reason",
                        );
                    }
                    confirmed = confirmed.max(session.take_input_confirmed());
                }
                Event::Disconnect { .. } => {
                    // Before the termination it brings, so whoever reports it can tell.
                    let goodbye = is_goodbye(self.host.socket().disconnect_handed, now);
                    self.shared.goodbye.store(goodbye, Ordering::SeqCst);
                    session.disconnected();
                }
                Event::Connect { .. } => {}
            }
            if session.terminated().is_some() {
                break;
            }
        }
        if let Some(seq) = confirmed {
            self.shared.edit_input().queue.repeat_confirmed(seq);
        }
        Ok(any)
    }

    fn deliver(&mut self, on_event: &mut impl FnMut(ControlEvent)) -> Option<i32> {
        let (events, terminated) = {
            let mut session = lock(&self.shared.session);
            (session.take_events(), session.terminated())
        };
        for event in events {
            on_event(event);
        }
        for event in self.roam_events.drain(..) {
            on_event(ControlEvent::Roam(event));
        }
        terminated
    }

    /// Runs roaming: the datagrams set aside, a network change or a host silence, the
    /// timers, and the datagrams to send. Returns the next timer.
    fn roam(&mut self, now: Instant) -> Option<Instant> {
        self.install_next_socket();
        // With roaming off no socket moves, no roaming datagram is kept and none goes out.
        let roaming = self.roaming.as_mut()?;
        let inbox = std::mem::take(&mut self.host.socket_mut().roam_inbox);
        for datagram in inbox {
            // A dropped datagram is never answered; an attempt left without answers fails.
            let _ = roaming.handle_datagram(now, &datagram);
        }
        let contact = self.host.socket().last_receive;
        let request = lock(&self.shared.roam_request).take();
        let held = self.shared.roam_held.load(Ordering::Acquire);
        self.roam_triggers
            .update(roaming, now, contact, request, held);
        if self.roam_triggers.rebind_due(roaming, now) {
            // The session's roamer binds the new sockets and restarts the attempt from them.
            self.shared.rebind_wanted.store(true, Ordering::Release);
        } else if roaming.unanswered_silence(now).is_none() {
            // The host was heard again (or roaming is held) before the roamer looked: the
            // ports work, and a move now would only disturb a stream that is back.
            self.shared.rebind_wanted.store(false, Ordering::Release);
        }
        let timer = roaming.poll(now);
        // The host's control port, from whichever address it answers.
        let to = self
            .host
            .peer(self.peer)
            .address()
            .unwrap_or(self.config.remote);
        while let Some(datagram) = roaming.poll_transmit() {
            match self.host.socket().socket.send_to(&datagram, to) {
                Err(error)
                    if !datagram_lost(&error) && error.kind() != io::ErrorKind::WouldBlock =>
                {
                    self.config.warn.say(&format!(
                        "Could not send a roaming datagram to {to}: {error}"
                    ));
                }
                // A lost datagram is retried with the next PROBE.
                _ => {}
            }
        }
        let events = roaming.take_events();
        self.roam_triggers.ended(now, &events);
        if events
            .iter()
            .any(|event| matches!(event, RoamEvent::Roamed { .. }))
        {
            if let Some(addr) = self.host.peer(self.peer).address() {
                self.host.socket_mut().host_ip = Some(addr.ip().to_canonical());
            }
            // ENet's resend timers backed off during the outage; a ping gets traffic going.
            self.host.peer_mut(self.peer).ping();
            self.host.flush();
        }
        self.roam_events.extend(events);
        timer
    }

    fn update_rtt(&self) {
        let peer = self.host.peer(self.peer);
        let rtt = (peer.state() == PeerState::Connected)
            .then(|| (peer.round_trip_time(), peer.round_trip_time_variance()));
        *lock(&self.shared.rtt) = rtt;
    }

    /// Hands a held host disconnect to ENet once receives have stopped for a moment.
    fn handle_held_disconnect(&mut self, now: Instant, received: bool) {
        let socket = self.host.socket_mut();
        if socket.held_disconnect.is_some() {
            let since = self.disconnect_held_since.get_or_insert(now);
            if received {
                *since = now;
            } else if now.duration_since(*since) >= DISCONNECT_RECEIVE_WAIT {
                socket.release_disconnect();
                self.disconnect_held_since = None;
                self.disconnect_released_at = Some(now);
            }
        } else if let Some(at) = self.disconnect_released_at
            && now.duration_since(at) >= DISCONNECT_PROCESS_WAIT
        {
            // ENet ignored it (another session's disconnect); the peer lives on.
            self.disconnect_released_at = None;
            socket.intercept = true;
            socket.disconnect_handed = None;
        }
    }

    fn held_disconnect_deadline(&self) -> Option<Instant> {
        self.disconnect_held_since
            .map(|since| since + DISCONNECT_RECEIVE_WAIT)
            .or_else(|| {
                self.disconnect_released_at
                    .map(|at| at + DISCONNECT_PROCESS_WAIT)
            })
    }

    fn install_next_socket(&mut self) {
        if self.roaming.is_some()
            && let Some(socket) = lock(&self.shared.next_socket).take()
        {
            self.host.socket_mut().replace(socket);
            if let Some(direct) = &self.direct_input {
                match self.host.socket().socket.try_clone() {
                    Ok(cloned) => {
                        let remote = self
                            .host
                            .peer(self.peer)
                            .address()
                            .unwrap_or(self.config.remote);
                        direct.update_socket(cloned, remote);
                    }
                    Err(_) => direct.clear(),
                }
            }
        }
    }

    /// Runs the stream until [`ControlHandle::stop`] or the host ends it. `on_event` is called
    /// on this thread, outside every lock.
    pub fn run(self, on_event: impl FnMut(ControlEvent)) -> Outcome {
        self.run_with_display_wake(false, on_event)
    }

    /// Keep the wake movements in separate packets while the media devices
    /// start. Even a quick stop drains the return movement with the inputs.
    pub(crate) fn run_with_display_wake(
        mut self,
        wake: bool,
        mut on_event: impl FnMut(ControlEvent),
    ) -> Outcome {
        let mut return_at = (wake && self.shared.edit_input().queue.send_mouse_move(1, 1).is_ok())
            .then(|| Instant::now() + Duration::from_millis(10));
        loop {
            let now = Instant::now();
            let stopping = self.shared.stop.load(Ordering::Acquire);
            if return_at.is_some_and(|at| stopping || now >= at) {
                let _ = self.shared.edit_input().queue.send_mouse_move(-1, -1);
                return_at = None;
            }
            if stopping {
                self.teardown(&mut on_event);
                return Outcome::Stopped;
            }
            // Acquire the producer's publication before checking input_pending.
            self.shared.wake_pending.swap(false, Ordering::AcqRel);
            // Swap to any newly bound roam socket before transmit/service so sends and receives
            // do not run on a dead interface's socket.
            self.install_next_socket();
            let timer = self.transmit(now, false);
            let timer = match (timer, return_at) {
                (Some(a), Some(b)) => Some(a.min(b)),
                _ => timer.or(return_at),
            };
            let received = match self.service() {
                Ok(received) => received,
                Err(_) => {
                    lock(&self.shared.session).disconnected();
                    true
                }
            };
            let roam_timer = self.roam(Instant::now());
            if let Some(error) = self.deliver(&mut on_event) {
                if let Some(direct) = &self.direct_input {
                    direct.clear();
                }
                // The host will not acknowledge a graceful disconnect after terminating.
                self.host.peer_mut(self.peer).disconnect_now(0);
                self.host.flush();
                *lock(&self.shared.rtt) = None;
                let line = lock(&self.shared.input).lost_line(Instant::now());
                if let Some(line) = line {
                    self.config.warn.say(&line);
                }
                return Outcome::Terminated(error);
            }
            self.update_rtt();
            let now = Instant::now();
            self.handle_held_disconnect(now, received);
            if received {
                continue;
            }
            if self.input_waits_for_window && !self.host.peer(self.peer).has_unsent_reliable() {
                // An acknowledgement opened the window: send the input that waited for it.
                continue;
            }
            if self.shared.wake_pending.swap(false, Ordering::AcqRel) {
                continue;
            }
            let wait = service_wait(
                now,
                self.host.next_service_in(self.peer),
                [timer, roam_timer, self.held_disconnect_deadline()],
            );
            self.host.socket().wait(wait);
        }
    }

    fn teardown(&mut self, on_event: &mut impl FnMut(ControlEvent)) {
        if let Some(direct) = &self.direct_input {
            direct.clear();
        }
        let now = Instant::now();
        lock(&self.shared.input).stop();
        self.transmit(now, true);
        lock(&self.shared.session).stop();
        let held =
            self.host.socket().held_disconnect.is_some() || self.disconnect_released_at.is_some();
        let silent = lingers_for_nothing(self.host.socket().last_receive, now);
        let peer = self.host.peer_mut(self.peer);
        if held || silent {
            // The host already disconnected, or has been silent too long to acknowledge ours (a PC
            // that is gone): waiting out the linger would only hold the stop up.
            peer.disconnect_now(0);
            self.host.flush();
        } else if peer.state() == PeerState::Connected {
            // Linger so the host gets the final input (key releases) and our disconnect; a
            // host disconnect during the linger ends it.
            self.host.socket_mut().intercept = false;
            self.host.peer_mut(self.peer).disconnect_later(0);
            let deadline = now + self.config.linger;
            loop {
                match self.host.service() {
                    Ok(Some(Event::Disconnect { .. })) | Err(_) => break,
                    Ok(Some(_)) => continue,
                    Ok(None) => {}
                }
                let now = Instant::now();
                if now >= deadline {
                    self.host.peer_mut(self.peer).reset();
                    break;
                }
                let wait = service_wait(
                    now,
                    self.host.next_service_in(self.peer),
                    [Some(deadline), None, None],
                );
                self.host.socket().wait(wait);
            }
        }
        *lock(&self.shared.rtt) = None;
        let _ = self.deliver(on_event);
    }
}

#[cfg(test)]
mod tests;
