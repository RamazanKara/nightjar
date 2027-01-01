//! The control stream as a socket-free state machine: messages and times in, sealed
//! datagrams and [`ControlEvent`]s out. [`super::driver`] runs it over ENet.
//! Modified 2026-12-29 for [Rubylight](https://github.com/RamazanKara/Rubylight) to pace IDR retries.

use std::collections::VecDeque;
use std::time::Instant;

use rubylight_protocol::capture_latency::CaptureClockRequest;
use rubylight_protocol::control::ClockSyncRequest;

use super::events::{self, ConnectionStatus, ControlEvent, HdrMetadata};
use super::messages::ClientMessage;
use super::negotiation::HostCapabilities;
use super::wire::{Delivery, OpenError, Opener, Sealer, channel, ptype};
use crate::crypto::Key;
#[cfg(test)]
use crate::video::FecBlock;

mod fec;
#[cfg(test)]
use fec::{FEC_STATUS_QUEUE_BOUND, REFERENCE_FRAME_QUEUE_BOUND};
use fec::{FecReports, FecSummaries};

/// How often the periodic ping goes out.
pub const PERIODIC_PING_INTERVAL: Duration = Duration::from_millis(100);
/// Queued datagrams past which arrival feedback is dropped rather than queued.
const TRANSPORT_FEEDBACK_BACKLOG: usize = 32;

use std::time::Duration;

/// A sealed datagram for ENet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub channel: u8,
    pub delivery: Delivery,
    pub datagram: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// The host did not announce the message, is not a Sunshine host, or the session does
    /// not use the feature (RFI for LTR acknowledgements).
    Unsupported,
    /// The payload breaks the message's rules.
    Invalid,
    /// The stream has ended or is ending.
    Stopped,
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "the host does not support this control message",
            Self::Invalid => "invalid control message",
            Self::Stopped => "the control stream has stopped",
        })
    }
}

impl std::error::Error for SendError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionOptions {
    /// Report lost frames with reference frame invalidation instead of IDR requests, and
    /// acknowledge long-term reference frames to Sunshine hosts.
    pub reference_frame_invalidation: bool,
    /// Send Foundation Sunshine's once-a-second 0x5510 FEC summary
    /// (`RtspOutcome::fec_summaries`).
    pub fec_summaries: bool,
    /// Negotiated capture-timing extension (`RtspOutcome::capture_timing`): accepts 0x5511
    /// capture-clock replies and permits 0x5510 capture-clock probes when `fec_summaries` is off.
    pub capture_timing: bool,
    /// Derived 32-byte ChaCha20-Poly1305 session key when `x-rl-cipher.choice:2` was negotiated.
    pub chacha20_key: Option<[u8; 32]>,
    /// Minimum interval between outbound `REQUEST_IDR_FRAME` (`0x0302`) control messages.
    /// `Duration::ZERO` (the default) sends every request immediately.
    pub idr_request_interval: Duration,
}

/// Wrap-safe 32-bit sequence ordering: whether `a` precedes `b` modulo 2^32.
#[inline]
pub(super) fn is_before32(a: u32, b: u32) -> bool {
    a.wrapping_sub(b) > 0x7FFF_FFFF
}

#[derive(Clone, Copy, Debug)]
enum ReferenceFrameControl {
    Invalidate { first: u32, last: u32 },
    Acknowledge(u32),
}

/// The encrypted control stream of one connection.
pub struct ControlSession {
    caps: HostCapabilities,
    options: SessionOptions,
    sealer: Sealer,
    opener: Opener,
    /// Scratch buffer for encoding control message payloads before sealing.
    payload_buf: Vec<u8>,
    started: bool,
    stopped: bool,
    terminated: Option<i32>,
    /// The host is just back from a long silence.
    after_silence: bool,
    /// The host gave this device up in one ([`ControlSession::gave_up`]).
    gave_up: bool,
    transmit: VecDeque<Outgoing>,
    events: Vec<ControlEvent>,

    idr_requested: bool,
    /// Newest frame at the failure. Keep it through sending and timer retries so
    /// a strictly newer decoded IDR can cancel the retry.
    idr_requested_at_frame: Option<u32>,
    /// When the last `REQUEST_IDR_FRAME` was queued for transmission, for enforcing
    /// `options.idr_request_interval`.
    last_idr_sent: Option<Instant>,
    reference_frames: VecDeque<ReferenceFrameControl>,
    fec_statuses: fec::FecStatuses,
    fec_reports: FecReports,
    fec_summaries: FecSummaries,
    next_ping: Option<Instant>,

    last_good_frame: Option<u32>,
    last_seen_frame: u32,
    /// Local decoder backlog makes the last frame unreliable for measuring the network.
    pub(crate) video_backlogged: bool,
    first_frame_at: Option<Instant>,
    interval_start: Option<Instant>,
    interval_good_frames: u32,
    interval_total_frames: u32,
    last_interval_loss: u32,
    connection_status: ConnectionStatus,

    hdr_enabled: bool,
    hdr_metadata: HdrMetadata,
    cursor_shapes: bool,
    cursor_positions: bool,
    /// With `cursor_positions`: `0x5542` carries a `CursorState` (version 2), not a position.
    cursor_states: bool,
    cursor_position_seq: Option<u32>,
    clock_sync_sequence: u32,
    /// Frame Warp's shared state, fed the host's model, tags and mask while requested.
    frame_warp: Option<std::sync::Arc<crate::frame_warp::FrameWarp>>,
    frame_warp_on: bool,
    /// Motion cover was asked for: its moves go to the same state.
    motion_cover_on: bool,
    /// Speaker PCM (0x5602) for the controllers the input queue bound, when the ANNOUNCE asked.
    ps_speaker: Option<super::ps_speaker::Receiver>,
    /// The newest direct-input datagram the host confirmed since the driver last asked.
    input_confirmed: Option<u32>,
}

impl ControlSession {
    /// A session for a host on the encrypted control stream (GFE 3.22 and every Sunshine
    /// host). Older GFE generations are not supported.
    pub fn new(caps: HostCapabilities, key: &Key, options: SessionOptions) -> Self {
        let v2 = caps.control_v2();
        let (sealer, opener) = match options.chacha20_key.filter(|_| v2) {
            Some(chacha) => (Sealer::new_chacha20(&chacha), Opener::new_chacha20(&chacha)),
            None => (Sealer::new(key, v2), Opener::new(key, v2)),
        };
        Self {
            caps,
            options,
            sealer,
            opener,
            payload_buf: Vec::new(),
            started: false,
            stopped: false,
            terminated: None,
            after_silence: false,
            gave_up: false,
            transmit: VecDeque::new(),
            events: Vec::new(),
            idr_requested: false,
            idr_requested_at_frame: None,
            last_idr_sent: None,
            reference_frames: VecDeque::new(),
            fec_statuses: fec::FecStatuses::default(),
            fec_reports: FecReports::default(),
            fec_summaries: FecSummaries::default(),
            next_ping: None,
            last_good_frame: None,
            last_seen_frame: 0,
            video_backlogged: false,
            first_frame_at: None,
            interval_start: None,
            interval_good_frames: 0,
            interval_total_frames: 0,
            last_interval_loss: 0,
            connection_status: ConnectionStatus::Okay,
            hdr_enabled: false,
            hdr_metadata: HdrMetadata::default(),
            cursor_shapes: false,
            cursor_positions: false,
            cursor_states: false,
            cursor_position_seq: None,
            clock_sync_sequence: 0,
            frame_warp: None,
            frame_warp_on: false,
            motion_cover_on: false,
            ps_speaker: None,
            input_confirmed: None,
        }
    }

    pub fn capabilities(&self) -> &HostCapabilities {
        &self.caps
    }

    /// Where the host's Frame Warp messages go once a [`ClientMessage::FrameWarpRequest`]
    /// enables them.
    pub fn set_frame_warp(
        &mut self,
        frame_warp: Option<std::sync::Arc<crate::frame_warp::FrameWarp>>,
    ) {
        self.frame_warp = frame_warp;
    }

    /// Takes speaker PCM for the controllers bound in `owners` (the ANNOUNCE asked for it).
    pub fn set_ps_speaker(&mut self, owners: std::sync::Arc<super::ps_speaker::Owners>) {
        self.ps_speaker = Some(super::ps_speaker::Receiver::new(owners));
    }

    /// Queues Start A and Start B; the periodic ping starts with the next [`Self::poll`].
    pub fn start(&mut self, now: Instant) {
        if self.started {
            return;
        }
        self.started = true;
        self.queue(&ClientMessage::StartA);
        self.queue(&ClientMessage::StartB);
        self.next_ping = Some(now);
    }

    /// Sends no more messages, as teardown closes sending.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped || self.terminated.is_some()
    }

    /// Whether the host is just back from a silence in which it may have given this device up.
    /// Its [`HOST_FAILED`](events::termination::HOST_FAILED) then counts as a lost connection,
    /// which reconnects by itself. Every other reason keeps its meaning.
    pub(super) fn set_after_silence(&mut self, after_silence: bool) {
        self.after_silence = after_silence;
    }

    /// Whether the stream ended with [`HOST_FAILED`](events::termination::HOST_FAILED) after such a
    /// silence. The host may know another reason than the silence.
    pub(super) fn gave_up(&self) -> bool {
        self.gave_up
    }

    /// The termination code, once the stream has ended.
    pub fn terminated(&self) -> Option<i32> {
        self.terminated
    }

    /// Checks and queues a message.
    pub fn send(&mut self, mut message: ClientMessage) -> Result<(), SendError> {
        if self.is_stopped() {
            return Err(SendError::Stopped);
        }
        if !message.is_valid() {
            return Err(SendError::Invalid);
        }
        if message.sunshine_only() && !self.caps.sunshine_extensions() {
            return Err(SendError::Unsupported);
        }
        if let Some(id) = message.announcement()
            && !self.caps.supports_control_message(id)
        {
            return Err(SendError::Unsupported);
        }
        if matches!(message, ClientMessage::LtrFrameAck { .. })
            && !self.options.reference_frame_invalidation
        {
            return Err(SendError::Unsupported);
        }
        if matches!(message, ClientMessage::CaptureClockRequest(_))
            && (!self.options.capture_timing || self.options.fec_summaries)
        {
            return Err(SendError::Unsupported);
        }
        if let ClientMessage::CursorShapeRequest {
            enabled,
            want_position,
            want_state,
        } = &mut message
        {
            let (enabled, want_position, requested_state) = (*enabled, *want_position, *want_state);
            if enabled
                && want_position
                && !self
                    .caps
                    .supports_control_message(ptype::CURSOR_SHAPE_REQUEST)
            {
                return Err(SendError::Unsupported);
            }
            // Automatic mouse mode needs CursorState (0x5542 v2, CursorShapeVersion 3) to
            // render its local cursor; fail closed instead of silently stripping `want_state`
            // while still sending 0x5540, which would make `idd-push` omit the host cursor
            // while the client stays stuck in Fallback (#222).
            if enabled && requested_state && (!want_position || !self.caps.cursor_state) {
                return Err(SendError::Unsupported);
            }
            let want_state_out = enabled && want_position && requested_state;
            *want_state = want_state_out;
            // Shapes and positions are accepted from just before an enable goes out, so the
            // host's first answer is not dropped, and refused from just before a disable.
            // Keep `cursor_position_seq` monotonic across toggles so stale in-flight 0x5542
            // packets from before a disable/re-enable cannot overwrite newer host positions.
            self.cursor_shapes = enabled;
            self.cursor_positions = enabled && want_position;
            self.cursor_states = want_state_out;
        }
        if let ClientMessage::FrameWarpRequest(request) = message {
            // As for cursor shapes: accepted from just before an enable goes out.
            self.frame_warp_on = request.base.enabled;
        }
        if let ClientMessage::MotionCoverRequest(request) = message {
            self.motion_cover_on = request.enabled;
        }
        if !self.queue(&message) {
            if matches!(message, ClientMessage::CursorShapeRequest { .. }) {
                self.cursor_shapes = false;
                self.cursor_positions = false;
                self.cursor_states = false;
            }
            if matches!(message, ClientMessage::FrameWarpRequest(_)) {
                self.frame_warp_on = false;
            }
            if matches!(message, ClientMessage::MotionCoverRequest(_)) {
                self.motion_cover_on = false;
            }
            return Err(SendError::Invalid);
        }
        Ok(())
    }

    /// Queues a clock sync probe stamped `client_us` and returns its sequence number.
    pub fn send_clock_sync_probe(&mut self, client_us: u64) -> Result<u32, SendError> {
        let sequence = self.clock_sync_sequence.wrapping_add(1);
        self.send(ClientMessage::ClockSync(ClockSyncRequest {
            sequence,
            client_us,
        }))?;
        self.clock_sync_sequence = sequence;
        Ok(sequence)
    }

    /// Queues a Vibepollo / Rubylight capture-clock probe (`0x5510`, 8 bytes LE) stamped
    /// `client_us`. Refused unless capture timing was negotiated without `fec_summaries`.
    pub fn send_capture_clock_probe(&mut self, client_us: u64) -> Result<(), SendError> {
        self.send(ClientMessage::CaptureClockRequest(CaptureClockRequest {
            client_us,
        }))
    }

    /// Queues an input packet as `message_type`: `INPUT_DATA`, or `INPUT_REPEAT` with its number.
    pub(crate) fn send_input_as(
        &mut self,
        message_type: u16,
        packet: &[u8],
        channel: u8,
        delivery: Delivery,
    ) -> Result<(), SendError> {
        if self.is_stopped() {
            return Err(SendError::Stopped);
        }
        if self.push(message_type, packet, channel, delivery) {
            Ok(())
        } else {
            Err(SendError::Invalid)
        }
    }

    fn queue(&mut self, message: &ClientMessage) -> bool {
        let mut payload = std::mem::take(&mut self.payload_buf);
        payload.clear();
        if let ClientMessage::CursorShapeRequest {
            enabled,
            want_position,
            want_state,
        } = message
        {
            // A version 1 host accepts at most 96 pixels a side; only a host that advertised
            // CursorShapeVersion 2 takes 127.
            let max_edge = if self.caps.cursor_shape_large {
                rubylight_protocol::cursor_shape::MAX_EDGE
            } else {
                rubylight_protocol::cursor_shape::LEGACY_MAX_EDGE
            };
            payload.extend_from_slice(
                &rubylight_protocol::cursor_shape::CursorShapeRequest {
                    enabled: *enabled,
                    max_edge,
                    want_position: *want_position,
                    want_state: *want_state,
                }
                .encode_bytes(),
            );
        } else if matches!(message, ClientMessage::PeriodicPing)
            && self.caps.progress_ping
            && !self.video_backlogged
            && self.caps.sunshine_extensions()
        {
            payload.extend_from_slice(&rubylight_protocol::control::progress_ping(
                self.last_seen_frame,
            ));
        } else {
            message.encode_payload_into(&mut payload);
        }
        let ok = self.push(
            message.message_type(),
            &payload,
            message.channel(),
            message.delivery(),
        );
        self.payload_buf = payload;
        ok
    }

    fn push(&mut self, message_type: u16, payload: &[u8], channel: u8, delivery: Delivery) -> bool {
        self.push_into(message_type, payload, Vec::new(), channel, delivery)
    }

    fn push_into(
        &mut self,
        message_type: u16,
        payload: &[u8],
        mut datagram: Vec<u8>,
        channel: u8,
        delivery: Delivery,
    ) -> bool {
        if !self.sealer.seal_into(message_type, payload, &mut datagram) {
            return false;
        }
        // GFE takes only reliable messages, and only on channel 0.
        let (channel, delivery) = if self.caps.is_sunshine() {
            (channel, delivery)
        } else {
            (channel::GENERIC, Delivery::Reliable)
        };
        self.transmit.push_back(Outgoing {
            channel,
            delivery,
            datagram,
        });
        true
    }

    pub fn connection_status(&self) -> ConnectionStatus {
        self.connection_status
    }

    pub fn last_good_frame(&self) -> u32 {
        self.last_good_frame.unwrap_or(0)
    }

    pub fn hdr_enabled(&self) -> bool {
        self.hdr_enabled
    }

    /// The host's HDR metadata while HDR is on (Sunshine hosts).
    pub fn hdr_metadata(&self) -> Option<HdrMetadata> {
        (self.caps.is_sunshine() && self.hdr_enabled).then_some(self.hdr_metadata)
    }

    pub fn cursor_shapes_requested(&self) -> bool {
        self.cursor_shapes
    }

    /// Queues what is due: an IDR request or the batched RFI range and LTR acknowledgements,
    /// then the FEC reports and the periodic ping. Returns when to call again.
    pub fn poll(&mut self, now: Instant) -> Option<Instant> {
        if !self.started || self.is_stopped() {
            return None;
        }
        if self.frame_warp_on
            && let Some(request) = self
                .frame_warp
                .as_ref()
                .and_then(|warp| warp.take_rebind_request())
        {
            let _ = self.send(ClientMessage::FrameWarpRequest(request));
        }
        let idr_wake = self.idr_due(now);
        // Only a request actually sent supersedes newer RFI and LTR feedback.
        if self.idr_requested && idr_wake.is_none() {
            if self.queue(&ClientMessage::RequestIdrFrame) {
                self.idr_requested = false;
                self.last_idr_sent = Some(now);
                self.reference_frames.clear();
            }
        } else if !self.reference_frames.is_empty() {
            let mut range: Option<(u32, u32)> = None;
            while let Some(control) = self.reference_frames.pop_front() {
                match control {
                    ReferenceFrameControl::Invalidate { first, last } => {
                        range = Some(match range {
                            Some((start, end)) => (
                                if is_before32(first, start) {
                                    first
                                } else {
                                    start
                                },
                                if is_before32(end, last) { last } else { end },
                            ),
                            None => (first, last),
                        });
                    }
                    ReferenceFrameControl::Acknowledge(frame) => {
                        if let Some((first, last)) = range.take() {
                            self.queue(&ClientMessage::InvalidateReferenceFrames { first, last });
                        }
                        self.queue(&ClientMessage::LtrFrameAck { frame });
                    }
                }
            }
            if let Some((first, last)) = range {
                self.queue(&ClientMessage::InvalidateReferenceFrames { first, last });
            }
        }
        let next_ping = self.next_ping.get_or_insert(now);
        if now >= *next_ping {
            *next_ping = now + PERIODIC_PING_INTERVAL;
            // V+ sends its summary ahead of the per-frame statuses.
            self.flush_fec_summary(now);
            self.flush_fec_statuses(true);
            self.flush_fec_report(now, true);
            self.queue(&ClientMessage::PeriodicPing);
        } else {
            self.flush_fec_statuses(false);
            self.flush_fec_report(now, false);
        }
        [self.next_ping, self.lost_report_due(now), idr_wake]
            .into_iter()
            .flatten()
            .min()
    }

    /// The newest direct-input datagram the host confirmed since the last call.
    pub(crate) fn take_input_confirmed(&mut self) -> Option<u32> {
        self.input_confirmed.take()
    }

    /// The next datagram to send.
    pub fn poll_transmit(&mut self) -> Option<Outgoing> {
        self.transmit.pop_front()
    }

    /// The events since the last call, with stale rumble, LED and HDR updates collapsed.
    pub fn take_events(&mut self) -> Vec<ControlEvent> {
        let mut events = std::mem::take(&mut self.events);
        events::coalesce(&mut events);
        events
    }

    /// The host disconnected (or ENet timed the peer out) without a termination message.
    pub fn disconnected(&mut self) {
        self.terminate(events::termination::DISCONNECTED);
    }

    fn terminate(&mut self, error: i32) {
        if self.terminated.is_none() {
            self.terminated = Some(error);
            self.events.push(ControlEvent::Terminated { error });
        }
    }

    /// Opens and dispatches one datagram from the host.
    pub fn handle_datagram(&mut self, now: Instant, datagram: &[u8]) -> Result<(), OpenError> {
        if self.terminated.is_some() {
            return Ok(());
        }
        let (message_type, end) = self.opener.open_into(datagram)?;
        let plain = std::mem::take(&mut self.opener.scratch);
        self.dispatch(
            now,
            message_type,
            &plain[super::wire::INNER_HEADER_BYTES..end],
        );
        self.opener.scratch = plain;
        Ok(())
    }

    fn dispatch(&mut self, now: Instant, message_type: u16, p: &[u8]) {
        let extensions = self.caps.sunshine_extensions();
        let event = match message_type {
            ptype::HDR_MODE => {
                let Some((enabled, metadata)) = events::hdr_mode(p, self.caps.is_sunshine()) else {
                    return;
                };
                self.hdr_enabled = enabled;
                if let Some(metadata) = metadata {
                    self.hdr_metadata = metadata;
                }
                Some(ControlEvent::HdrMode {
                    enabled,
                    metadata: metadata.filter(|_| enabled),
                })
            }
            ptype::TERMINATION => {
                if let Some(error) = events::termination_error(p, self.last_seen_frame != 0) {
                    self.gave_up = self.after_silence && error == events::termination::HOST_FAILED;
                    self.terminate(if self.gave_up {
                        events::termination::DISCONNECTED
                    } else {
                        error
                    });
                }
                None
            }
            ptype::RUMBLE => events::rumble(p),
            ptype::RUMBLE_TRIGGERS => events::rumble_triggers(p),
            ptype::SET_MOTION_EVENT => events::motion_event(p),
            ptype::SET_RGB_LED => events::controller_led(p),
            ptype::ADAPTIVE_TRIGGERS => events::adaptive_triggers(p),
            ptype::STEAM_HAPTIC if extensions && p.len() != ptype::PLAYER_LEDS_BYTES => {
                Some(events::steam_haptic(p))
            }
            ptype::STEAM_SETTINGS if extensions => Some(events::steam_settings(p)),
            ptype::CONTROLLER_HAPTICS if extensions => events::controller_haptics(p),
            ptype::CONTROLLER_SPEAKER if extensions => events::controller_speaker(p),
            ptype::PS_SPEAKER_PCM if extensions => self
                .ps_speaker
                .as_mut()
                .and_then(|speaker| speaker.admit(p))
                .map(ControlEvent::ControllerSpeaker),
            ptype::CONTROLLER_AUDIO_CONTROL if extensions => events::controller_audio_control(p),
            ptype::HOST_TIMING if extensions => events::host_timing(p),
            ptype::CLOCK_SYNC if extensions => events::clock_sync(p, now),
            ptype::CAPTURE_CLOCK_REPLY if extensions && self.options.capture_timing => {
                events::capture_clock(p, now)
            }
            ptype::LINK_NOTICE if extensions => events::link_notice(p),
            ptype::TEXT_INPUT if extensions => events::text_input(p),
            ptype::PIPELINE_RATES if extensions => events::pipeline_rates(p),
            ptype::RATE_CHANGE
                if extensions && self.caps.supports_control_message(ptype::RATE_CHANGE) =>
            {
                events::rate_change(p)
            }
            ptype::CURSOR_SHAPE if extensions && self.cursor_shapes => {
                Some(events::cursor_shape(p))
            }
            ptype::CURSOR_POSITION if extensions && self.cursor_positions => {
                let event = if self.cursor_states {
                    events::cursor_state(p)
                } else {
                    events::cursor_position(p)
                };
                // One seq for both forms: a state's reliable copy and its unreliable one carry
                // the same seq, so whichever arrives second is dropped here.
                event.filter(|ev| {
                    let seq = match ev {
                        ControlEvent::CursorPosition(pos) => pos.seq,
                        ControlEvent::CursorState(state) => state.seq,
                        _ => return false,
                    };
                    let newer = self
                        .cursor_position_seq
                        .is_none_or(|prev| seq.wrapping_sub(prev).wrapping_sub(1) < u32::MAX / 2);
                    if newer {
                        self.cursor_position_seq = Some(seq);
                    }
                    newer
                })
            }
            ptype::FRAME_WARP_MODEL
            | ptype::FRAME_WARP_TAGS
            | ptype::FRAME_WARP_MASK
            | ptype::FRAME_WARP_V2_META
                if extensions && self.frame_warp_on =>
            {
                self.frame_warp_message(message_type, p)
            }
            ptype::MOTION_COVER if extensions && self.motion_cover_on => {
                let moves = rubylight_protocol::motion_cover::Moves::decode(p);
                if let (Some(moves), Some(warp)) = (moves, &self.frame_warp) {
                    warp.on_moves(&moves);
                }
                None
            }
            ptype::USB if extensions && self.caps.supports_control_message(ptype::USB) => {
                events::usb(p)
            }
            ptype::QUICK_SUSPEND
                if extensions && self.caps.supports_control_message(ptype::QUICK_SUSPEND) =>
            {
                events::quick_suspend(p)
            }
            ptype::CLIPBOARD_SYNC
                if extensions && self.caps.supports_control_message(ptype::CLIPBOARD_SYNC) =>
            {
                Some(events::clipboard_sync(p))
            }
            ptype::STREAM_DVR
                if extensions && self.caps.supports_control_message(ptype::STREAM_DVR) =>
            {
                events::stream_dvr(p)
            }
            ptype::ACCESS_NOTICE
                if extensions && self.caps.supports_control_message(ptype::ACCESS_NOTICE) =>
            {
                if let Some(notice) = rubylight_protocol::access::Notice::decode(p) {
                    self.events.push(ControlEvent::AccessNotice(notice));
                    if notice == rubylight_protocol::access::Notice::Ended {
                        self.terminate(events::termination::GRACEFUL);
                    }
                }
                None
            }
            ptype::GUESTS_CHANGED
                if extensions && self.caps.supports_control_message(ptype::GUESTS_CHANGED) =>
            {
                rubylight_protocol::guests_changed::decode(p).then_some(ControlEvent::GuestsChanged)
            }
            ptype::RUNNING_GAME
                if extensions && self.caps.supports_control_message(ptype::RUNNING_GAME) =>
            {
                rubylight_protocol::running_game::decode(p).map(ControlEvent::RunningGame)
            }
            ptype::LAUNCH_CURTAIN
                if extensions && self.caps.supports_control_message(ptype::LAUNCH_CURTAIN) =>
            {
                events::launch_curtain(p)
            }
            ptype::PARTY_AUDIO
                if extensions && self.caps.supports_control_message(ptype::PARTY_AUDIO) =>
            {
                events::party_audio(p)
            }
            ptype::INPUT_REPEAT if self.caps.repeats_input() => {
                if let Ok(seq) = rubylight_protocol::input_repeat::decode_confirmed(p) {
                    self.input_confirmed = self.input_confirmed.max(Some(seq));
                }
                None
            }
            ptype::SCREEN_CHANGE
                if extensions && self.caps.supports_control_message(ptype::SCREEN_CHANGE) =>
            {
                events::screen_change(p)
            }
            _ => None,
        };
        if let Some(event) = event {
            self.events.push(event);
        }
    }
}

#[cfg(test)]
mod tests;
