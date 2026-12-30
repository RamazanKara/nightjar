//! Client-to-host control messages: payloads, channels and delivery, as
//! moonlight-common-c's `ControlStream.c` and Nightjar's `android_control.c` send them.
//! Modified 2026-12-30 by [Rubylight](https://github.com/RamazanKara/Rubylight) for clipboard delivery.

use rubylight_protocol::capture_latency::CaptureClockRequest;
use rubylight_protocol::control::{
    ClockSyncRequest, DisplayCaps, HostTimingRequest, LinkNoticeRequest, Reconfigure,
};
use rubylight_protocol::fec_report::{FecReport, FecSummary};
use rubylight_protocol::phase_lock;
use rubylight_protocol::pipeline_rates::PipelineRatesRequest;
use rubylight_protocol::rate_change::RateChangeRequest;
use rubylight_protocol::usb::UsbMessage;

use super::wire::{Delivery, channel, ptype};
use crate::control::haptics;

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

/// A message the client sends on the control stream. Input packets go through
/// [`crate::input`] instead.
#[derive(Clone, Debug, PartialEq)]
pub enum ClientMessage {
    /// Start A; on the encrypted stream this is an IDR request with a two-byte payload.
    StartA,
    StartB,
    /// Every 100 ms, reliable so ENet keeps measuring the round trip.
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

impl ClientMessage {
    pub fn message_type(&self) -> u16 {
        match self {
            Self::StartA | Self::RequestIdrFrame => ptype::REQUEST_IDR_FRAME,
            Self::StartB => ptype::START_B,
            Self::PeriodicPing => ptype::PERIODIC_PING,
            Self::InvalidateReferenceFrames { .. } => ptype::INVALIDATE_REF_FRAMES,
            Self::LtrFrameAck { .. } => ptype::LTR_FRAME_ACK,
            Self::FrameFecStatus(_) => ptype::FRAME_FEC_STATUS,
            Self::ServerCommand(_) => ptype::SERVER_COMMAND,
            Self::PhaseLockReport(_) => ptype::PHASE_LOCK_REPORT,
            Self::DisplayCaps(_) => ptype::DISPLAY_CAPS,
            Self::Reconfigure(_) => ptype::RECONFIGURE,
            Self::HostTimingRequest(_) => ptype::HOST_TIMING,
            Self::ClockSync(_) => ptype::CLOCK_SYNC,
            Self::CaptureClockRequest(_) => ptype::CAPTURE_CLOCK_REQUEST,
            Self::LinkNoticeRequest(_) => ptype::LINK_NOTICE,
            Self::FecReport(_) => ptype::FEC_REPORT,
            Self::FecSummary(_) => ptype::FEC_SUMMARY,
            Self::PipelineRatesRequest(_) => ptype::PIPELINE_RATES,
            Self::RateChange(_) => ptype::RATE_CHANGE,
            Self::CursorShapeRequest { .. } => ptype::CURSOR_SHAPE_REQUEST,
            Self::TextInputRequest(_) => ptype::TEXT_INPUT,
            Self::KeyboardLayout(_) => ptype::KEYBOARD_LAYOUT,
            Self::ControllerMicrophone(_) => ptype::CONTROLLER_MICROPHONE,
            Self::ControllerAudioStatus { .. } => ptype::CONTROLLER_AUDIO_CONTROL,
            Self::Usb(_) => ptype::USB,
            Self::ClipboardSync(_) => ptype::CLIPBOARD_SYNC,
            Self::FrameWarpRequest(_) => ptype::FRAME_WARP_REQUEST,
            Self::MotionCoverRequest(_) => ptype::MOTION_COVER,
            Self::TransportFeedback(_) => ptype::TRANSPORT_FEEDBACK,
            Self::QuickSuspend(_) => ptype::QUICK_SUSPEND,
            Self::StreamDvr(_) => ptype::STREAM_DVR,
            Self::PartyAudio(_) => ptype::PARTY_AUDIO,
            Self::ScreenChange(_) => ptype::SCREEN_CHANGE,
        }
    }

    /// Encodes the message payload into `out` (replacing its contents), avoiding a per-message
    /// allocation when the caller reuses a scratch buffer.
    pub fn encode_payload_into(&self, out: &mut Vec<u8>) {
        out.clear();
        match self {
            Self::StartA | Self::RequestIdrFrame => out.extend_from_slice(&[0, 0]),
            Self::StartB => out.push(0),
            // Length 4, then a zero timestamp.
            Self::PeriodicPing => out.extend_from_slice(&[4, 0, 0, 0, 0, 0, 0, 0]),
            Self::InvalidateReferenceFrames { first, last } => {
                let mut buf = [0u8; 24];
                buf[..4].copy_from_slice(&first.to_le_bytes());
                buf[8..12].copy_from_slice(&last.to_le_bytes());
                out.extend_from_slice(&buf);
            }
            Self::LtrFrameAck { frame } => {
                let mut buf = [0u8; 8];
                buf[..4].copy_from_slice(&frame.to_le_bytes());
                out.extend_from_slice(&buf);
            }
            Self::FrameFecStatus(status) => out.extend_from_slice(&status.encode()),
            Self::ServerCommand(bytes) | Self::ControllerMicrophone(bytes) => {
                out.extend_from_slice(bytes);
            }
            Self::PhaseLockReport(report) => out.extend_from_slice(&report.encode()),
            Self::DisplayCaps(caps) => out.extend_from_slice(&caps.encode()),
            Self::Reconfigure(request) => out.extend_from_slice(&request.encode()),
            Self::HostTimingRequest(request) => out.extend_from_slice(&request.encode()),
            Self::ClockSync(request) => out.extend_from_slice(&request.encode()),
            Self::CaptureClockRequest(request) => out.extend_from_slice(&request.encode()),
            Self::LinkNoticeRequest(request) => out.extend_from_slice(&request.encode()),
            Self::FecReport(report) => out.extend_from_slice(&report.encode()),
            Self::FecSummary(summary) => out.extend_from_slice(&summary.encode()),
            Self::PipelineRatesRequest(request) => out.extend_from_slice(&request.encode()),
            Self::RateChange(request) => out.extend_from_slice(&request.encode()),
            Self::CursorShapeRequest {
                enabled,
                want_position,
                want_state,
            } => {
                let bytes = rubylight_protocol::cursor_shape::CursorShapeRequest {
                    enabled: *enabled,
                    max_edge: CURSOR_SHAPE_REQUEST_MAX_EDGE,
                    want_position: *want_position,
                    want_state: *want_state,
                }
                .encode_bytes();
                out.extend_from_slice(&bytes);
            }
            Self::TextInputRequest(request) => out.extend_from_slice(&request.encode()),
            // is_valid refuses a layout that does not encode.
            Self::KeyboardLayout(layout) => {
                if let Some(bytes) = layout.encode() {
                    out.extend_from_slice(&bytes);
                }
            }
            Self::ControllerAudioStatus { controller, flags } => {
                out.extend_from_slice(&rubylight_wire::controller_audio::encode_status(
                    *controller,
                    *flags,
                ));
            }
            // `is_valid` refused what does not encode.
            Self::Usb(message) => {
                if let Some(bytes) = message.encode() {
                    out.extend_from_slice(&bytes);
                }
            }
            Self::ClipboardSync(frame) => {
                if let Some(bytes) = frame.encode() {
                    out.extend_from_slice(&bytes);
                }
            }
            Self::FrameWarpRequest(request) => out.extend_from_slice(&request.encode()),
            Self::MotionCoverRequest(request) => out.extend_from_slice(&request.encode()),
            // `is_valid` refused what does not encode.
            Self::TransportFeedback(report) => {
                let _ = report.encode_into(out);
            }
            Self::QuickSuspend(request) => out.extend_from_slice(&request.encode()),
            // A request has no clip id, so it always encodes.
            Self::StreamDvr(request) => {
                let message = rubylight_protocol::stream_dvr::Message::Request(*request);
                out.extend_from_slice(&message.encode().unwrap_or_default());
            }
            Self::PartyAudio(command) => {
                if let Some(bytes) = command.encode() {
                    out.extend_from_slice(&bytes);
                }
            }
            Self::ScreenChange(request) => out.extend_from_slice(&request.encode()),
        }
    }

    pub fn payload(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_payload_into(&mut out);
        out
    }

    pub fn channel(&self) -> u8 {
        match self {
            Self::RequestIdrFrame
            | Self::InvalidateReferenceFrames { .. }
            | Self::LtrFrameAck { .. } => channel::URGENT,
            Self::ServerCommand(_)
            | Self::ControllerMicrophone(_)
            | Self::ControllerAudioStatus { .. }
            | Self::Usb(_) => channel::EXTENSION,
            Self::ClipboardSync(_) => rubylight_protocol::control::BULK_CHANNEL,
            _ => channel::GENERIC,
        }
    }

    pub fn delivery(&self) -> Delivery {
        match self {
            // Arrival feedback is stale once the next report is due; a late one still counts.
            Self::FrameFecStatus(_)
            | Self::ClockSync(_)
            | Self::CaptureClockRequest(_)
            | Self::ControllerMicrophone(_)
            | Self::TransportFeedback(_) => Delivery::Unsequenced,
            // Explicit VRR/mode release is one-shot and must not be silently dropped; periodic
            // phase-lock, FEC report, and summary packets are replaced shortly after.
            Self::PhaseLockReport(report) if report.is_release_report() => Delivery::Reliable,
            Self::PhaseLockReport(_) | Self::FecReport(_) | Self::FecSummary(_) => {
                Delivery::Unreliable
            }
            _ => Delivery::Reliable,
        }
    }

    /// The `a=x-rl-control` id the host must have announced before this may be sent.
    pub fn announcement(&self) -> Option<u16> {
        match self {
            Self::PhaseLockReport(_)
            | Self::DisplayCaps(_)
            | Self::Reconfigure(_)
            | Self::HostTimingRequest(_)
            | Self::ClockSync(_)
            | Self::LinkNoticeRequest(_)
            | Self::FecReport(_)
            | Self::PipelineRatesRequest(_)
            | Self::RateChange(_)
            | Self::TextInputRequest(_)
            | Self::KeyboardLayout(_)
            | Self::ControllerMicrophone(_)
            | Self::ControllerAudioStatus { .. }
            | Self::Usb(_)
            | Self::ClipboardSync(_)
            | Self::TransportFeedback(_)
            | Self::QuickSuspend(_)
            | Self::StreamDvr(_)
            | Self::PartyAudio(_)
            | Self::MotionCoverRequest(_)
            | Self::ScreenChange(_) => Some(self.message_type()),
            Self::CursorShapeRequest {
                enabled: true,
                want_position: true,
                ..
            } => Some(ptype::CURSOR_POSITION),
            Self::CursorShapeRequest { .. } => Some(ptype::CURSOR_SHAPE_REQUEST),
            // A host before 7.0 announced 0x5543 to 0x5546 but not the meta, and took a request
            // this client no longer sends: it gets none.
            Self::FrameWarpRequest(_) => Some(ptype::FRAME_WARP_V2_META),
            _ => None,
        }
    }

    /// Whether the message needs a Sunshine host on the encrypted stream.
    pub fn sunshine_only(&self) -> bool {
        !matches!(
            self,
            Self::StartA
                | Self::StartB
                | Self::PeriodicPing
                | Self::RequestIdrFrame
                | Self::InvalidateReferenceFrames { .. }
        )
    }

    /// Checks the payload rules `android_control.c` enforces before sending.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::ServerCommand(bytes) => matches!(bytes.len(), 1 | 4),
            Self::InvalidateReferenceFrames { first, last } => {
                !super::session::is_before32(*last, *first)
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

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_wire::{controller_audio, fec_status};

    #[test]
    fn fixed_payloads_match_the_c() {
        assert_eq!(ClientMessage::StartA.payload(), [0, 0]);
        assert_eq!(ClientMessage::StartA.message_type(), 0x0302);
        assert_eq!(ClientMessage::StartB.payload(), [0]);
        assert_eq!(ClientMessage::StartB.message_type(), 0x0307);
        assert_eq!(
            ClientMessage::PeriodicPing.payload(),
            [4, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(ClientMessage::PeriodicPing.delivery(), Delivery::Reliable);
        let rfi = ClientMessage::InvalidateReferenceFrames {
            first: 0x0102,
            last: 0x0304,
        };
        assert_eq!(
            rfi.payload(),
            [
                2, 1, 0, 0, 0, 0, 0, 0, 4, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
            ]
        );
        assert_eq!(rfi.channel(), channel::URGENT);
        assert_eq!(
            ClientMessage::LtrFrameAck { frame: 9 }.payload(),
            [9, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            ClientMessage::CursorShapeRequest {
                enabled: true,
                want_position: false,
                want_state: false,
            }
            .payload(),
            [1, 1, 96, 0]
        );
        assert_eq!(
            ClientMessage::CursorShapeRequest {
                enabled: true,
                want_position: true,
                want_state: false,
            }
            .payload(),
            [2, 1, 96, 0, 1]
        );
        assert_eq!(
            ClientMessage::CursorShapeRequest {
                enabled: true,
                want_position: true,
                want_state: true,
            }
            .payload(),
            [2, 1, 96, 0, 3]
        );
        assert_eq!(
            ClientMessage::CursorShapeRequest {
                enabled: false,
                want_position: false,
                want_state: false,
            }
            .payload(),
            [1, 0, 96, 0]
        );
        assert_eq!(
            ClientMessage::ClockSync(ClockSyncRequest::default()).delivery(),
            Delivery::Unsequenced
        );
        assert_eq!(
            ClientMessage::PhaseLockReport(phase_lock::Report {
                frames: 30,
                period_ns: 16_666_667,
                lead_ns: 1_500_000,
                spread_ns: 200_000,
            })
            .delivery(),
            Delivery::Unreliable
        );
        assert_eq!(
            ClientMessage::PhaseLockReport(phase_lock::Report::RELEASE).delivery(),
            Delivery::Reliable
        );
        assert!(!ClientMessage::ServerCommand(vec![1, 2]).is_valid());
        assert!(ClientMessage::ServerCommand(vec![1, 2, 3, 4]).is_valid());
        assert_eq!(
            ClientMessage::ServerCommand(vec![1]).channel(),
            channel::EXTENSION
        );
    }

    #[test]
    fn fec_status_parses_on_the_host() {
        let status = FrameFecStatus {
            frame_index: 0x0102_0304,
            highest_received_sequence: 40,
            next_contiguous_sequence: 38,
            missing_before_highest_received: 2,
            total_data_packets: 30,
            total_parity_packets: 10,
            received_data_packets: 28,
            received_parity_packets: 10,
            fec_percentage: 33,
            multi_fec_block_index: 0,
            multi_fec_block_count: 1,
        };
        let parsed =
            fec_status::Status::parse(&ClientMessage::FrameFecStatus(status).payload()).unwrap();
        assert_eq!(parsed.frame, 0x0102_0304);
        assert_eq!(
            (parsed.data, parsed.parity, parsed.received_data),
            (30, 10, 28)
        );
        assert_eq!((parsed.percentage, parsed.block, parsed.blocks), (33, 0, 1));
    }

    #[test]
    fn controller_audio_parses_on_the_host() {
        let status = ClientMessage::ControllerAudioStatus {
            controller: 3,
            flags: 5,
        };
        assert!(status.is_valid());
        assert_eq!(controller_audio::status(&status.payload()), Some((3, 5)));
        assert_eq!(status.delivery(), Delivery::Reliable);
        assert!(
            !ClientMessage::ControllerAudioStatus {
                controller: 16,
                flags: 0
            }
            .is_valid()
        );
        assert!(
            !ClientMessage::ControllerAudioStatus {
                controller: 1,
                flags: 16
            }
            .is_valid()
        );

        let pcm = haptics::encode(2, 77, &[1, 0, 2, 0, 3, 0, 4, 0]).unwrap();
        let mic = ClientMessage::ControllerMicrophone(pcm.clone());
        assert!(mic.is_valid());
        assert_eq!(mic.delivery(), Delivery::Unsequenced);
        let (id, sequence, samples) = controller_audio::pcm(&pcm).unwrap();
        assert_eq!(
            (id, sequence, samples),
            (2, 77, &[1, 0, 2, 0, 3, 0, 4, 0][..])
        );
        assert!(!ClientMessage::ControllerMicrophone(pcm[..pcm.len() - 1].to_vec()).is_valid());
    }

    #[test]
    fn usb_messages_go_reliably_and_only_the_clients_kinds() {
        use rubylight_protocol::usb::{UsbReason, UsbState};
        let attach = UsbMessage::AttachRequest {
            request_id: 7,
            vid: 0x0781,
            pid: 0x5581,
            class: 8,
            speed: 3,
            busid: "1-2".into(),
            name: "Flash drive".into(),
        };
        let message = ClientMessage::Usb(attach.clone());
        assert!(message.is_valid());
        assert_eq!(message.announcement(), Some(0x553A));
        assert_eq!(message.delivery(), Delivery::Reliable);
        assert_eq!(UsbMessage::decode(&message.payload()), Some(attach));
        assert!(ClientMessage::Usb(UsbMessage::Detach { request_id: 7 }).is_valid());
        // The host's kinds, and what does not encode, never go out.
        assert!(
            !ClientMessage::Usb(UsbMessage::TunnelReady {
                request_id: 7,
                token: [1; 16]
            })
            .is_valid()
        );
        assert!(
            !ClientMessage::Usb(UsbMessage::Status {
                request_id: 7,
                state: UsbState::Attached,
                reason: UsbReason::None
            })
            .is_valid()
        );
        assert!(!ClientMessage::Usb(UsbMessage::Detach { request_id: 0 }).is_valid());
    }

    #[test]
    fn quick_suspend_requests_go_reliably_only_to_a_host_that_offered_them() {
        use rubylight_protocol::quick_suspend::{ClientRequest, Message, Op};
        let request = ClientRequest {
            flags: 0,
            request_id: 7,
            op: Op::Suspend,
        };
        let message = ClientMessage::QuickSuspend(request);
        assert!(message.is_valid());
        assert_eq!(message.message_type(), 0x554B);
        assert_eq!(message.announcement(), Some(0x554B));
        assert_eq!(message.delivery(), Delivery::Reliable);
        assert_eq!(message.channel(), channel::GENERIC);
        assert_eq!(
            Message::decode(&message.payload()),
            Some(Message::Request(request))
        );
        // Id 0 is the host's own report, and flags are reserved.
        for (flags, request_id) in [(0, 0), (1, 7)] {
            let bad = ClientRequest {
                flags,
                request_id,
                op: Op::Resume,
            };
            assert!(!ClientMessage::QuickSuspend(bad).is_valid());
        }
    }

    #[test]
    fn invalidate_reference_frames_accepts_u32_wraparound_ranges() {
        assert!(
            ClientMessage::InvalidateReferenceFrames {
                first: u32::MAX,
                last: 0,
            }
            .is_valid()
        );
        assert!(ClientMessage::InvalidateReferenceFrames { first: 7, last: 7 }.is_valid());
        assert!(!ClientMessage::InvalidateReferenceFrames { first: 10, last: 9 }.is_valid());
        assert!(
            !ClientMessage::InvalidateReferenceFrames {
                first: 0,
                last: u32::MAX,
            }
            .is_valid()
        );
    }
}
