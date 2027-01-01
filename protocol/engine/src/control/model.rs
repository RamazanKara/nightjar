//! Internal to the sibling Nightjar crates.
//! Commands, events and errors shared by the client and the control transport.
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).
//! Separated from the wire codecs on 2027-01-01 for [Rubylight](https://github.com/RamazanKara/Rubylight).

use rubylight_protocol::capture_latency::CaptureClockRequest;
use rubylight_protocol::control::{
    ClockSyncRequest, DisplayCaps, HostTimingRequest, LinkNoticeRequest, Reconfigure,
};
use rubylight_protocol::fec_report::{FecReport, FecSummary};
use rubylight_protocol::phase_lock;
use rubylight_protocol::pipeline_rates::PipelineRatesRequest;
use rubylight_protocol::rate_change::RateChangeRequest;
use rubylight_protocol::usb::UsbMessage;

use super::haptics::{self, Pcm};
use crate::session::roam_types::RoamEvent;
use rubylight_protocol::capture_latency::CaptureClockReply;
use rubylight_protocol::control::{ClockSyncReply, HostTiming, HostTimingExtra, LinkNotice};
use rubylight_protocol::pipeline_rates::PipelineRatesReport;
use rubylight_protocol::rate_change::RateChangeResult;
use rubylight_protocol::steam_controller::{SteamError, SteamHaptic, SteamSettings};
use std::time::Instant;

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

/// Largest edge of a cursor image the client accepts (docs/protocol/cursor-shape.md).
pub const CURSOR_SHAPE_MAX_EDGE: u16 = rubylight_protocol::cursor_shape::MAX_EDGE;
/// Largest edge a cursor shape request sends unless the host advertised
/// `CursorShapeVersion` 2; a version 1 host rejects anything above this.
pub const CURSOR_SHAPE_REQUEST_MAX_EDGE: u16 = rubylight_protocol::cursor_shape::LEGACY_MAX_EDGE;

/// Sunshine's per-frame FEC report (`SS_FRAME_FEC_STATUS`). All fields are big-endian on
/// the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameFecStatus {
    pub frame_index: u32,
    pub highest_received_sequence: u16,
    pub next_contiguous_sequence: u16,
    pub missing_before_highest_received: u16,
    pub total_data_packets: u16,
    pub total_parity_packets: u16,
    pub received_data_packets: u16,
    pub received_parity_packets: u16,
    pub fec_percentage: u8,
    pub multi_fec_block_index: u8,
    pub multi_fec_block_count: u8,
}

/// A message the client sends on the control stream. Input packets go through
/// [`crate::input`] instead.
#[derive(Clone, Debug, PartialEq)]
pub enum ClientMessage {
    /// Start A; on the encrypted stream this is an IDR request with a two-byte payload.
    StartA,
    StartB,
    /// A periodic round-trip measurement.
    PeriodicPing,
    RequestIdrFrame,
    /// Reference frame invalidation (`SS_RFI_REQUEST`) for lost frames `first..=last`.
    InvalidateReferenceFrames {
        first: u32,
        last: u32,
    },
    /// Acknowledges a long-term reference frame (`SS_LTR_FRAME_ACK`).
    LtrFrameAck {
        frame: u32,
    },
    FrameFecStatus(FrameFecStatus),
    /// Apollo's server command: one or four bytes.
    ServerCommand(Vec<u8>),
    PhaseLockReport(phase_lock::Report),
    DisplayCaps(DisplayCaps),
    Reconfigure(Reconfigure),
    HostTimingRequest(HostTimingRequest),
    ClockSync(ClockSyncRequest),
    /// Vibepollo / Rubylight capture-clock probe (0x5510, 8 bytes LE, unsequenced).
    CaptureClockRequest(CaptureClockRequest),
    /// Asks the host to say when it lowers the video bitrate for the network (0x5538).
    LinkNoticeRequest(LinkNoticeRequest),
    /// The once-a-second video FEC loss report (0x5539).
    FecReport(FecReport),
    /// Foundation Sunshine's once-a-second video FEC summary (0x5510, V+'s `SS_FEC_SUMMARY`).
    FecSummary(FecSummary),
    /// Asks the host for its pipeline frame rates (0x553D) every interval, or to stop.
    PipelineRatesRequest(PipelineRatesRequest),
    /// Asks the host for a new video bitrate, frame rate or both (0x553C), on a stream
    /// launched with `rlRateChange=1`. The host answers each with a
    /// [`ControlEvent::RateChange`](super::events::ControlEvent).
    RateChange(RateChangeRequest),
    /// Asks the host to send its cursor image (0x5541) and leave it out of the video, or to
    /// stop. When `want_position` is set (on a host announcing `0x5542`), sends a v2 request so
    /// the host also streams normalized cursor positions (`0x5542`); with `want_state` as well,
    /// on a host with `CursorShapeVersion` 3, `0x5542` carries the cursor's whole state
    /// ([`ControlEvent::CursorState`](super::events::ControlEvent)) for automatic mouse mode.
    CursorShapeRequest {
        enabled: bool,
        want_position: bool,
        want_state: bool,
    },
    /// Asks the host to say when one of its text fields takes or loses focus (0x553B), or
    /// to stop.
    TextInputRequest(rubylight_protocol::text_input::TextInputRequest),
    /// The client's keyboard layout (0x553E), at stream start and when it changes.
    KeyboardLayout(rubylight_protocol::keyboard_layout::KeyboardLayout),
    /// DualSense microphone PCM (0x5534), in the controller haptics layout.
    ControllerMicrophone(Vec<u8>),
    /// USB controller audio status (0x5535): which endpoints the client has open.
    ControllerAudioStatus {
        controller: u16,
        flags: u8,
    },
    /// USB forwarding (0x553A): an attach request or a detach. [`crate::usb::Forwarder`]
    /// makes them.
    Usb(UsbMessage),
    /// A clipboard item or the hello that starts the host's copies (0x5508), as
    /// [`super::clipboard_sync::ClipboardSync`] makes them.
    ClipboardSync(rubylight_protocol::clipboard_sync::Frame),
    /// Starts or stops Frame Warp (0x5543): the host's model, tags, HUD mask and meta.
    FrameWarpRequest(rubylight_protocol::frame_warp_v2::RequestV2),
    /// Starts or stops motion cover (0x5559): the host's messages about how each picture moved.
    MotionCoverRequest(rubylight_protocol::motion_cover::Request),
    /// When each video packet arrived, for the host's congestion control (0x5547).
    TransportFeedback(rubylight_protocol::transport_feedback::TransportFeedback),
    /// Asks the host to pause or resume the running game, or for its state (0x554B). The host
    /// answers each with a [`ControlEvent::QuickSuspend`](super::events::ControlEvent) of the
    /// same request id, and from then on also says when the state changes.
    QuickSuspend(rubylight_protocol::quick_suspend::ClientRequest),
    /// A Stream DVR request (0x554A): the host's state, a clip, or a recording started or
    /// stopped. The host answers with a state or a clip result
    /// ([`ControlEvent`](super::events::ControlEvent)) carrying the same request id.
    StreamDvr(rubylight_protocol::stream_dvr::Request),
    /// A Couch Party Audio control command (0x554C): own mix, per-guest slot override, or
    /// owner-only PC speaker mirror toggle.
    PartyAudio(rubylight_protocol::party_audio::PartyAudioCommand),
    /// Says which of a foldable's two screens is in use, or takes that back (0x555E), on a stream
    /// launched with `rlScreenChange=1`. The host answers a selection with a
    /// [`ControlEvent::ScreenChange`](super::events::ControlEvent) of the same sequence. Only
    /// Android sends it.
    ScreenChange(rubylight_protocol::screen_change::Request),
}

/// Termination codes (`ML_ERROR_*`) besides the host's own reasons.
pub mod termination {
    /// The host ended the stream on purpose.
    pub const GRACEFUL: i32 = 0;
    /// The host ended the stream before the first frame arrived.
    pub const UNEXPECTED_EARLY: i32 = -102;
    pub const PROTECTED_CONTENT: i32 = -103;
    pub const FRAME_CONVERSION: i32 = -104;
    /// `E_FAIL`: the stream failed for any other reason, among them a device the host no longer
    /// heard.
    pub const HOST_FAILED: i32 = 0x8000_4005_u32 as i32;
    /// The host disconnected or went silent past the peer timeout, without a reason.
    pub const DISCONNECTED: i32 = -1;
    /// The host restarts because Windows switched or ended its console session
    /// ([`rubylight_protocol::session_switch`]): the stream comes back, its game started again.
    pub const SESSION_SWITCH: i32 = nightjar_policy::recovery::SESSION_SWITCH;
}

/// Size of the `DS_EFFECT` payload of each trigger.
pub const ADAPTIVE_TRIGGER_EFFECT_BYTES: usize = 10;
/// `DS_EFFECT_RIGHT_TRIGGER` and `DS_EFFECT_LEFT_TRIGGER` in [`ControlEvent::AdaptiveTriggers`].
pub const ADAPTIVE_TRIGGER_RIGHT: u8 = 0x04;
pub const ADAPTIVE_TRIGGER_LEFT: u8 = 0x08;

/// The host display's HDR metadata (`SS_HDR_METADATA`), sent by Sunshine with HDR mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdrMetadata {
    /// Red, green, blue, as (x, y) normalized to 50 000.
    pub display_primaries: [(u16, u16); 3],
    pub white_point: (u16, u16),
    /// Nits.
    pub max_display_luminance: u16,
    /// Ten-thousandths of a nit.
    pub min_display_luminance: u16,
    pub max_content_light_level: u16,
    pub max_frame_average_light_level: u16,
    pub max_full_frame_luminance: u16,
}

/// A host cursor shape message (0x5541, docs/protocol/cursor-shape.md).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CursorShape {
    /// The host cursor is hidden.
    Hide,
    /// Draw the client's own default pointer.
    Default,
    /// Show the image cached under `id`.
    Show { id: u32 },
    /// Define `id` with this image and show it.
    Image {
        id: u32,
        width: u16,
        height: u16,
        hotspot_x: u16,
        hotspot_y: u16,
        /// The host display's scale in percent (100 = 96 DPI).
        scale_percent: u16,
        /// The host's full width before it shrank the image to `width`, or 0 when it did not
        /// shrink (version 2 messages only).
        original_width: u16,
        /// The host's full height before it shrank the image to `height`, or 0.
        original_height: u16,
        /// Straight-alpha sRGB RGBA, rows top to bottom.
        rgba: Vec<u8>,
    },
}

/// Connection quality from the video frame loss rate (`CONN_STATUS_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionStatus {
    Okay,
    Poor,
}

/// Something the host told the client, or a change of the control stream's state.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlEvent {
    Rumble {
        controller: u16,
        low_frequency: u16,
        high_frequency: u16,
    },
    RumbleTriggers {
        controller: u16,
        left: u16,
        right: u16,
    },
    /// Report `motion_type` (`LI_MOTION_TYPE_*`) at `report_rate_hz`, or stop at 0.
    SetMotionEventState {
        controller: u16,
        motion_type: u8,
        report_rate_hz: u16,
    },
    SetControllerLed {
        controller: u16,
        r: u8,
        g: u8,
        b: u8,
    },
    /// DualSense adaptive trigger effects, passed to the controller as they are.
    AdaptiveTriggers {
        controller: u16,
        /// [`ADAPTIVE_TRIGGER_RIGHT`] and/or [`ADAPTIVE_TRIGGER_LEFT`].
        event_flags: u8,
        type_left: u8,
        type_right: u8,
        left: [u8; ADAPTIVE_TRIGGER_EFFECT_BYTES],
        right: [u8; ADAPTIVE_TRIGGER_EFFECT_BYTES],
    },
    /// HDR mode changed; `metadata` comes from Sunshine hosts while HDR is on.
    HdrMode {
        enabled: bool,
        metadata: Option<HdrMetadata>,
    },
    /// Actuator PCM for a controller (0x5601).
    ControllerHaptics(Pcm),
    /// USB controller speaker PCM (0x5533), or a bound PlayStation controller's speaker PCM
    /// (0x5602) in the same blocks.
    ControllerSpeaker(Pcm),
    /// USB controller audio status from the host (0x5535), 8 to 972 bytes as sent.
    ControllerAudioControl(Vec<u8>),
    /// Per-frame host timing (0x5536), each record with the extension an extended report
    /// carries for it (`None` for a v1 report or an extension that did not validate).
    HostTiming(Vec<(HostTiming, Option<HostTimingExtra>)>),
    /// A clock sync answer (0x5537) and when its datagram was handed to the state machine.
    ClockSync {
        reply: ClockSyncReply,
        received: Instant,
    },
    /// A Vibepollo / Rubylight capture-clock answer (0x5511) and when its datagram arrived.
    CaptureClock {
        reply: CaptureClockReply,
        received: Instant,
    },
    /// The host lowered, raised or restored the video bitrate for the network (0x5538), sent
    /// only after a [`ClientMessage::LinkNoticeRequest`](super::messages::ClientMessage).
    LinkNotice(LinkNotice),
    /// A host text field took or lost focus (0x553B), sent only after a
    /// [`ClientMessage::TextInputRequest`](super::messages::ClientMessage).
    TextInput(rubylight_protocol::text_input::TextInputNotice),
    /// The host's pipeline frame rates (0x553D), sent only after a
    /// [`ClientMessage::PipelineRatesRequest`](super::messages::ClientMessage).
    PipelineRates(PipelineRatesReport),
    /// What became of a [`ClientMessage::RateChange`](super::messages::ClientMessage) (0x553C),
    /// one answer per request, matched by its serial.
    RateChange(RateChangeResult),
    /// A cursor shape (0x5541), while shapes are requested.
    CursorShape(CursorShape),
    /// A cursor shape message that broke a rule of the format.
    CursorShapeRejected(&'static str),
    /// The host OS cursor's normalized position and visibility (0x5542), while requested.
    CursorPosition(rubylight_protocol::cursor_shape::CursorPosition),
    /// The host cursor's whole state (0x5542 version 2: visibility, position, clip, whether it
    /// is in the video), while requested with cursor state. Each is complete: the newest wins.
    CursorState(rubylight_protocol::cursor_shape::CursorState),
    /// The host's Frame Warp model changed (0x5544), while Frame Warp is requested. Tags and
    /// HUD masks go straight to [`crate::frame_warp::FrameWarp`] and are not events.
    FrameWarpModel(rubylight_protocol::frame_warp::Model),
    /// A Steam Controller haptic report (0x5504), for the real controller's pads. Never
    /// coalesced: the host re-sends the same report to keep a buzz going.
    SteamHaptic(SteamHaptic),
    /// A Steam Controller settings write (0x5505), for the real controller. Never coalesced.
    SteamSettings(SteamSettings),
    /// A 0x5504 or 0x5505 message that broke its format.
    SteamRejected {
        message_type: u16,
        error: SteamError,
    },
    /// USB forwarding from the host (0x553A): a tunnel token, a status or a detach, for
    /// [`crate::usb::Forwarder::on_message`]. Never coalesced.
    Usb(UsbMessage),
    /// A clipboard frame from the host (0x5508), for
    /// [`ClipboardSync::received`](super::clipboard_sync::ClipboardSync::received). Never
    /// coalesced.
    ClipboardSync(rubylight_protocol::clipboard_sync::Frame),
    /// A 0x5508 payload of this many bytes that is not a v1 frame.
    ClipboardSyncRejected(usize),
    /// The host's Quick Suspend state (0x554B): the answer to a
    /// [`ClientMessage::QuickSuspend`](super::messages::ClientMessage) with its request id, or a
    /// change with id 0 (another device or the PC paused or resumed the game). Never coalesced.
    QuickSuspend(rubylight_protocol::quick_suspend::HostState),
    /// The host's Stream DVR state (0x554A): its answer to a
    /// [`ClientMessage::StreamDvr`](super::messages::ClientMessage) (the request's id), or a
    /// change or refresh it sends on its own (id 0).
    StreamDvrState(rubylight_protocol::stream_dvr::HostState),
    /// How a clip or a recording ended (0x554A), with the request's id.
    StreamDvrClip(rubylight_protocol::stream_dvr::ClipResult),
    /// The host's launch curtain state (0x5548) for a launch that asked, for
    /// `nightjar_policy::launch_curtain`. Never coalesced.
    LaunchCurtain(rubylight_protocol::launch_curtain::CurtainState),
    /// Read the current guest list through the authenticated native API.
    GuestsChanged,
    /// The Steam game this stream shows (0x555D), by its number in Steam's store. None: no game,
    /// or one that Steam doesn't know.
    RunningGame(Option<u32>),
    /// The host's Couch Party Audio authoritative state sync (0x554C).
    PartyAudio(rubylight_protocol::party_audio::PartyAudioState),
    /// What became of a [`ClientMessage::ScreenChange`](super::messages::ClientMessage)
    /// (0x555E), matched by its sequence. It never says anything about the video.
    ScreenChange(rubylight_protocol::screen_change::Outcome),
    ConnectionStatus(ConnectionStatus),
    /// Client roaming started, moved the stream, gave up, or was not needed.
    Roam(RoamEvent),
    /// The stream ended: the host's reason, or [`termination::DISCONNECTED`].
    Terminated {
        error: i32,
    },
}

impl ControlEvent {
    /// Whether moonlight-common-c delivers it on its async callback thread, where runs of
    /// the same kind (and controller) collapse to the newest.
    fn coalesce_key(&self) -> Option<(u8, u16)> {
        match self {
            Self::Rumble { controller, .. } => Some((0, *controller)),
            Self::RumbleTriggers { controller, .. } => Some((1, *controller)),
            Self::SetControllerLed { controller, .. } => Some((2, *controller)),
            Self::HdrMode { .. } => Some((3, 0)),
            Self::CursorPosition(_) => Some((4, 0)),
            Self::CursorState(_) => Some((5, 0)),
            _ => None,
        }
    }
}

/// Drops each rumble, trigger rumble, LED or HDR event directly followed by a newer one of
/// the same kind for the same controller, as the C's async callback thread does with a
/// backlog. Everything else passes in order.
pub fn coalesce(events: &mut Vec<ControlEvent>) {
    let len = events.len();
    if len < 2 {
        return;
    }
    let mut write = 0;
    for read in 0..len {
        let superseded = read + 1 < len
            && events[read]
                .coalesce_key()
                .is_some_and(|key| events[read + 1].coalesce_key() == Some(key));
        if !superseded {
            if write != read {
                events.swap(write, read);
            }
            write += 1;
        }
    }
    events.truncate(write);
}

/// How the control loop ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// [`super::ControlHandle::stop`] ended it.
    Stopped,
    /// The host ended it, or the connection failed; the code is also delivered as
    /// [`ControlEvent::Terminated`].
    Terminated(i32),
}

impl ClientMessage {
    /// Checks the payload rules `android_control.c` enforces before sending.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::ServerCommand(bytes) => matches!(bytes.len(), 1 | 4),
            Self::InvalidateReferenceFrames { first, last } => {
                !crate::video::is_before32(*last, *first)
            }
            Self::Reconfigure(request) => {
                request.width > 0 && request.height > 0 && request.fps_millihz > 0
            }
            Self::ControllerMicrophone(bytes) => haptics::validate(bytes),
            Self::ControllerAudioStatus { controller, flags } => {
                *controller < 16 && flags & !15 == 0
            }
            Self::KeyboardLayout(layout) => {
                let tag = layout.tag.as_bytes();
                tag.len() <= rubylight_protocol::keyboard_layout::MAX_TAG_BYTES
                    && tag.iter().all(u8::is_ascii_graphic)
            }
            // A change, or the query that asks for nothing.
            Self::RateChange(request) => request.valid() || request.is_query(),
            Self::ClipboardSync(frame) => {
                frame.payload.len() <= rubylight_protocol::clipboard_sync::MAX_PAYLOAD_BYTES
            }
            Self::TransportFeedback(report) => report.is_valid(),
            // The host echoes the id; 0 marks its own reports.
            Self::QuickSuspend(request) => request.request_id != 0 && request.flags == 0,
            Self::PartyAudio(command) => command.is_valid(),
            // What the host would drop: sequence 0, or a picture without a size.
            Self::ScreenChange(request) => {
                rubylight_protocol::screen_change::Request::decode(&request.encode()).is_some()
            }
            // Only the client's kinds, and only what encodes.
            Self::Usb(message) => match message {
                UsbMessage::AttachRequest {
                    request_id,
                    busid,
                    name,
                    ..
                } => {
                    let busid = busid.as_bytes();
                    *request_id != 0
                        && (1..=rubylight_protocol::usb::MAX_BUSID_BYTES).contains(&busid.len())
                        && busid.iter().all(u8::is_ascii_graphic)
                        && name.len() <= rubylight_protocol::usb::MAX_NAME_BYTES
                }
                UsbMessage::Detach { request_id } => *request_id != 0,
                _ => false,
            },
            _ => true,
        }
    }
}

impl FrameFecStatus {
    pub const BYTES: usize = rubylight_wire::fec_status::Status::BYTES;

    pub fn encode(&self) -> [u8; Self::BYTES] {
        rubylight_wire::fec_status::Status {
            frame: self.frame_index,
            highest_received: self.highest_received_sequence,
            next_contiguous: self.next_contiguous_sequence,
            missing_before_highest: self.missing_before_highest_received,
            data: self.total_data_packets,
            parity: self.total_parity_packets,
            received_data: self.received_data_packets,
            received_parity: self.received_parity_packets,
            percentage: self.fec_percentage,
            block: self.multi_fec_block_index,
            blocks: self.multi_fec_block_count,
        }
        .encode()
    }
}
