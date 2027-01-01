//! Host-to-client control messages decoded into [`ControlEvent`]s, as moonlight-common-c's
//! control receive thread and Nightjar's patches handle them.

use std::time::Instant;

use rubylight_protocol::capture_latency::{CAPTURE_CLOCK_REPLY_BYTES, CaptureClockReply};
use rubylight_protocol::control::{
    ClockSyncReply, HOST_TIMING_EXTRA_BYTES, HOST_TIMING_HEADER_BYTES, HOST_TIMING_MAX_RECORDS,
    HOST_TIMING_RECORD_BYTES, HostTiming, LINK_NOTICE_BYTES, LinkNotice,
};
use rubylight_protocol::pipeline_rates::{PIPELINE_RATES_REPORT_MIN_BYTES, PipelineRatesReport};
use rubylight_protocol::rate_change::{RATE_CHANGE_RESULT_MIN_BYTES, RateChangeResult};
use rubylight_protocol::steam_controller::{SteamHaptic, SteamSettings};
use rubylight_protocol::usb::UsbMessage;

use super::haptics;
use super::messages::CURSOR_SHAPE_MAX_EDGE;
#[cfg(test)]
use rubylight_protocol::steam_controller::SteamError;
pub use crate::control::model::{
    ADAPTIVE_TRIGGER_EFFECT_BYTES, ADAPTIVE_TRIGGER_LEFT, ADAPTIVE_TRIGGER_RIGHT,
    ConnectionStatus, ControlEvent, CursorShape, HdrMetadata, coalesce, termination,
};

/// Reads as many fields as present, leaving the rest 0, as the C does for older hosts.
fn decode_hdr(data: &[u8]) -> HdrMetadata {
    let mut words = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|w| u16::from_le_bytes(*w));
    let mut next = || words.next().unwrap_or(0);
    let mut metadata = HdrMetadata::default();
    for primary in &mut metadata.display_primaries {
        *primary = (next(), next());
    }
    metadata.white_point = (next(), next());
    metadata.max_display_luminance = next();
    metadata.min_display_luminance = next();
    metadata.max_content_light_level = next();
    metadata.max_frame_average_light_level = next();
    metadata.max_full_frame_luminance = next();
    metadata
}

pub const CURSOR_SHAPE_HEADER_BYTES: usize = 8;
pub const CURSOR_SHAPE_IMAGE_HEADER_BYTES: usize = 12;
pub const CURSOR_SHAPE_IMAGE_HEADER_BYTES_V2: usize = 16;
pub const CURSOR_SHAPE_MAX_PAYLOAD: usize = CURSOR_SHAPE_HEADER_BYTES
    + CURSOR_SHAPE_IMAGE_HEADER_BYTES_V2
    + CURSOR_SHAPE_MAX_EDGE as usize * CURSOR_SHAPE_MAX_EDGE as usize * 4;

/// Decode GameStream cursor updates into the shared cursor model.
pub trait CursorWire: Sized {
    fn decode(data: &[u8]) -> Result<Self, &'static str>;
}

impl CursorWire for CursorShape {
    /// Validates every rule of the format; the error names the broken one.
    fn decode(data: &[u8]) -> Result<Self, &'static str> {
        let u16_at = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
        if data.len() < CURSOR_SHAPE_HEADER_BYTES {
            return Err("short header");
        }
        if !matches!(data[0], 1 | 2) {
            return Err("unknown version");
        }
        if u16_at(2) != 0 {
            return Err("reserved header bytes set");
        }
        let version = data[0];
        let id = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
        let simple = |shape: Self| {
            if version != 1 {
                Err("unknown version")
            } else if data.len() != CURSOR_SHAPE_HEADER_BYTES {
                Err("wrong length")
            } else {
                Ok(shape)
            }
        };
        match data[1] {
            0 | 1 if id != 0 => Err("id set on HIDE or DEFAULT"),
            0 => simple(Self::Hide),
            1 => simple(Self::Default),
            2 | 3 if id == 0 => Err("zero id"),
            2 => simple(Self::Show { id }),
            3 => {
                let image_header = if version == 2 {
                    CURSOR_SHAPE_IMAGE_HEADER_BYTES_V2
                } else {
                    CURSOR_SHAPE_IMAGE_HEADER_BYTES
                };
                let start = CURSOR_SHAPE_HEADER_BYTES + image_header;
                if data.len() < start {
                    return Err("short image header");
                }
                let (width, height) = (u16_at(8), u16_at(10));
                let (hotspot_x, hotspot_y) = (u16_at(12), u16_at(14));
                let scale_percent = u16_at(18);
                let (original_width, original_height) = if version == 2 {
                    (u16_at(20), u16_at(22))
                } else {
                    (0, 0)
                };
                let edges = 1..=CURSOR_SHAPE_MAX_EDGE;
                if !edges.contains(&width) || !edges.contains(&height) {
                    return Err("image size out of range");
                }
                if hotspot_x >= width || hotspot_y >= height {
                    return Err("hotspot outside the image");
                }
                if data[16] != 1 {
                    return Err("unknown pixel format");
                }
                if data[17] != 0 {
                    return Err("reserved image byte set");
                }
                if !(100..=400).contains(&scale_percent) {
                    return Err("scale out of range");
                }
                if (original_width != 0 || original_height != 0)
                    && (original_width < width
                        || original_height < height
                        || original_width > rubylight_protocol::cursor_shape::MAX_ORIGINAL_EDGE
                        || original_height > rubylight_protocol::cursor_shape::MAX_ORIGINAL_EDGE)
                {
                    return Err("original extent out of range");
                }
                if data.len() != start + usize::from(width) * usize::from(height) * 4 {
                    return Err("wrong length");
                }
                Ok(Self::Image {
                    id,
                    width,
                    height,
                    hotspot_x,
                    hotspot_y,
                    scale_percent,
                    original_width,
                    original_height,
                    rgba: data[start..].to_vec(),
                })
            }
            _ => Err("unknown kind"),
        }
    }
}

/// The termination code for a 0x0109 payload: a big-endian HRESULT when it has four bytes,
/// GFE's little-endian 16-bit reason when two; `None` for a runt.
pub fn termination_error(payload: &[u8], saw_frame: bool) -> Option<i32> {
    let intended = if saw_frame {
        termination::GRACEFUL
    } else {
        termination::UNEXPECTED_EARLY
    };
    if payload.len() >= 4 {
        let code = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
        Some(match code {
            0x800e_9403 => termination::FRAME_CONVERSION,
            0x800e_9302 => termination::PROTECTED_CONTENT,
            0x8003_0023 => intended,
            rubylight_protocol::session_switch::TERMINATION => termination::SESSION_SWITCH,
            other => other as i32,
        })
    } else if payload.len() >= 2 {
        let reason = u16::from_le_bytes([payload[0], payload[1]]);
        Some(if reason == 0x0100 {
            intended
        } else {
            i32::from(reason)
        })
    } else {
        None
    }
}

fn u16_at(p: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([p[at], p[at + 1]])
}

pub(crate) fn rumble(p: &[u8]) -> Option<ControlEvent> {
    (p.len() >= 10).then(|| ControlEvent::Rumble {
        controller: u16_at(p, 4),
        low_frequency: u16_at(p, 6),
        high_frequency: u16_at(p, 8),
    })
}

pub(crate) fn rumble_triggers(p: &[u8]) -> Option<ControlEvent> {
    (p.len() >= 6).then(|| ControlEvent::RumbleTriggers {
        controller: u16_at(p, 0),
        left: u16_at(p, 2),
        right: u16_at(p, 4),
    })
}

pub(crate) fn motion_event(p: &[u8]) -> Option<ControlEvent> {
    (p.len() >= 5).then(|| ControlEvent::SetMotionEventState {
        controller: u16_at(p, 0),
        report_rate_hz: u16_at(p, 2),
        motion_type: p[4],
    })
}

pub(crate) fn controller_led(p: &[u8]) -> Option<ControlEvent> {
    (p.len() >= 5).then(|| ControlEvent::SetControllerLed {
        controller: u16_at(p, 0),
        r: p[2],
        g: p[3],
        b: p[4],
    })
}

pub(crate) fn adaptive_triggers(p: &[u8]) -> Option<ControlEvent> {
    const E: usize = ADAPTIVE_TRIGGER_EFFECT_BYTES;
    if p.len() < 5 + 2 * E {
        return None;
    }
    let mut left = [0; E];
    let mut right = [0; E];
    left.copy_from_slice(&p[5..5 + E]);
    right.copy_from_slice(&p[5 + E..5 + 2 * E]);
    Some(ControlEvent::AdaptiveTriggers {
        controller: u16_at(p, 0),
        event_flags: p[2],
        type_left: p[3],
        type_right: p[4],
        left,
        right,
    })
}

/// HDR mode: an enable byte, then Sunshine's metadata.
pub(crate) fn hdr_mode(p: &[u8], sunshine: bool) -> Option<(bool, Option<HdrMetadata>)> {
    let (&enable, rest) = p.split_first()?;
    let metadata = sunshine.then(|| decode_hdr(rest));
    Some((enable != 0, metadata))
}

/// Only the host's kinds: a client never hears its own attach request.
pub(crate) fn usb(p: &[u8]) -> Option<ControlEvent> {
    UsbMessage::decode(p)
        .filter(|message| !matches!(message, UsbMessage::AttachRequest { .. }))
        .map(ControlEvent::Usb)
}

pub(crate) fn controller_haptics(p: &[u8]) -> Option<ControlEvent> {
    haptics::decode(p).map(ControlEvent::ControllerHaptics)
}

pub(crate) fn controller_speaker(p: &[u8]) -> Option<ControlEvent> {
    if !(8..=haptics::MAX_PAYLOAD).contains(&p.len()) {
        return None;
    }
    haptics::decode(p).map(ControlEvent::ControllerSpeaker)
}

pub(crate) fn controller_audio_control(p: &[u8]) -> Option<ControlEvent> {
    (8..=haptics::MAX_PAYLOAD)
        .contains(&p.len())
        .then(|| ControlEvent::ControllerAudioControl(p.to_vec()))
}

/// A host timing report: a 4-byte header and 1 to 32 records of 20 bytes, and for an extended
/// report 16 more bytes per record. The upper bound is the largest extended report the decoder
/// accepts (32 records), not the 17 a host sends, so the host's cap can rise later.
pub(crate) fn host_timing(p: &[u8]) -> Option<ControlEvent> {
    const MAX: usize = HOST_TIMING_HEADER_BYTES
        + HOST_TIMING_MAX_RECORDS * (HOST_TIMING_RECORD_BYTES + HOST_TIMING_EXTRA_BYTES);
    if !(HOST_TIMING_HEADER_BYTES + HOST_TIMING_RECORD_BYTES..=MAX).contains(&p.len()) {
        return None;
    }
    HostTiming::decode_report_with(p).map(ControlEvent::HostTiming)
}

/// Newer hosts may append fields; anything over 256 bytes is not a reply.
pub(crate) fn clock_sync(p: &[u8], received: Instant) -> Option<ControlEvent> {
    if !(rubylight_protocol::control::CLOCK_SYNC_REPLY_BYTES..=256).contains(&p.len()) {
        return None;
    }
    ClockSyncReply::decode(p).map(|reply| ControlEvent::ClockSync { reply, received })
}

/// A capture-clock reply (`0x5511`, exact 24 bytes LE).
pub(crate) fn capture_clock(p: &[u8], received: Instant) -> Option<ControlEvent> {
    if p.len() != CAPTURE_CLOCK_REPLY_BYTES {
        return None;
    }
    CaptureClockReply::decode(p).map(|reply| ControlEvent::CaptureClock { reply, received })
}

/// A link notice: 12 bytes, and a newer host may append fields. Anything over 256 bytes is not
/// one, and a notice that breaks the format's rules is dropped.
pub(crate) fn link_notice(p: &[u8]) -> Option<ControlEvent> {
    if !(LINK_NOTICE_BYTES..=256).contains(&p.len()) {
        return None;
    }
    LinkNotice::decode(p).map(ControlEvent::LinkNotice)
}

/// A text input notice: its header and up to 4096 bytes of text; one that breaks the
/// format's rules is dropped.
pub(crate) fn text_input(p: &[u8]) -> Option<ControlEvent> {
    rubylight_protocol::text_input::TextInputNotice::decode(p).map(ControlEvent::TextInput)
}

/// A clipboard frame, or its rejection when it is not a v1 frame.
pub(crate) fn clipboard_sync(p: &[u8]) -> ControlEvent {
    match rubylight_protocol::clipboard_sync::Frame::decode(p) {
        Some(frame) => ControlEvent::ClipboardSync(frame),
        None => ControlEvent::ClipboardSyncRejected(p.len()),
    }
}

/// Pipeline frame rates: 28 bytes, 36 with the times, and a newer host may append fields.
/// Anything over 256 bytes is not a report.
pub(crate) fn pipeline_rates(p: &[u8]) -> Option<ControlEvent> {
    if !(PIPELINE_RATES_REPORT_MIN_BYTES..=256).contains(&p.len()) {
        return None;
    }
    PipelineRatesReport::decode(p).map(ControlEvent::PipelineRates)
}

/// A Quick Suspend state: 20 bytes, and a newer host may append fields. Anything over 256 bytes,
/// a client's request or a frame of another version is not one.
pub(crate) fn quick_suspend(p: &[u8]) -> Option<ControlEvent> {
    use rubylight_protocol::quick_suspend::Message;
    if p.len() > 256 {
        return None;
    }
    match Message::decode(p)? {
        Message::State(state) => Some(ControlEvent::QuickSuspend(state)),
        Message::Request(_) => None,
    }
}

/// A launch curtain state: its header and texts, and a newer host may append fields; one that
/// breaks the format's rules is dropped.
pub(crate) fn launch_curtain(p: &[u8]) -> Option<ControlEvent> {
    if p.len() > 1024 {
        return None;
    }
    rubylight_protocol::launch_curtain::CurtainState::decode(p).map(ControlEvent::LaunchCurtain)
}

/// A Couch Party Audio state sync (0x554C); client commands or malformed frames are dropped.
pub(crate) fn party_audio(p: &[u8]) -> Option<ControlEvent> {
    if p.len() > 256 {
        return None;
    }
    rubylight_protocol::party_audio::PartyAudioState::decode(p).map(ControlEvent::PartyAudio)
}

/// How a screen change ended (0x555E): exactly 12 bytes; a request, the client's own kind, is
/// dropped.
pub(crate) fn screen_change(p: &[u8]) -> Option<ControlEvent> {
    rubylight_protocol::screen_change::Outcome::decode(p).map(ControlEvent::ScreenChange)
}

/// A rate change result: at least 20 bytes, and a newer host may append fields. Anything over 256
/// bytes, or with a status this version does not know, is not a result.
pub(crate) fn rate_change(p: &[u8]) -> Option<ControlEvent> {
    if !(RATE_CHANGE_RESULT_MIN_BYTES..=256).contains(&p.len()) {
        return None;
    }
    RateChangeResult::decode(p).map(ControlEvent::RateChange)
}

/// A Stream DVR state or clip result; a request (the client's own kind) or a frame that breaks
/// the format is dropped.
pub(crate) fn stream_dvr(p: &[u8]) -> Option<ControlEvent> {
    use rubylight_protocol::stream_dvr::{HEADER_BYTES, KIND_STATE, Message, State, VERSION};
    // A state a newer host added reads as unsupported, so the menu greys out rather than lies.
    let message = Message::decode(p).or_else(|| {
        let state = *p.get(HEADER_BYTES)?;
        if p[0] != VERSION || p[1] != KIND_STATE || State::from_u8(state).is_some() {
            return None;
        }
        let mut patched = p.to_vec();
        patched[HEADER_BYTES] = State::Unsupported as u8;
        Message::decode(&patched)
    })?;
    match message {
        Message::State(state) => Some(ControlEvent::StreamDvrState(state)),
        Message::Clip(clip) => Some(ControlEvent::StreamDvrClip(clip)),
        Message::Request(_) => None,
    }
}

pub(crate) fn cursor_shape(p: &[u8]) -> ControlEvent {
    if !(CURSOR_SHAPE_HEADER_BYTES..=CURSOR_SHAPE_MAX_PAYLOAD).contains(&p.len()) {
        return ControlEvent::CursorShapeRejected("message size out of range");
    }
    match CursorShape::decode(p) {
        Ok(shape) => ControlEvent::CursorShape(shape),
        Err(reason) => ControlEvent::CursorShapeRejected(reason),
    }
}

pub(crate) fn cursor_position(p: &[u8]) -> Option<ControlEvent> {
    if p.len() > 64 {
        return None;
    }
    rubylight_protocol::cursor_shape::CursorPosition::decode(p).map(ControlEvent::CursorPosition)
}

pub(crate) fn cursor_state(p: &[u8]) -> Option<ControlEvent> {
    if p.len() > 64 {
        return None;
    }
    rubylight_protocol::cursor_shape::CursorState::decode(p).map(ControlEvent::CursorState)
}

pub(crate) fn steam_haptic(p: &[u8]) -> ControlEvent {
    match SteamHaptic::decode(p) {
        Ok(haptic) => ControlEvent::SteamHaptic(haptic),
        Err(error) => ControlEvent::SteamRejected {
            message_type: super::wire::ptype::STEAM_HAPTIC,
            error,
        },
    }
}

pub(crate) fn steam_settings(p: &[u8]) -> ControlEvent {
    match SteamSettings::decode(p) {
        Ok(settings) => ControlEvent::SteamSettings(settings),
        Err(error) => ControlEvent::SteamRejected {
            message_type: super::wire::ptype::STEAM_SETTINGS,
            error,
        },
    }
}

#[cfg(test)]
mod tests;
