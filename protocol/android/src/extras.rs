//! Platform-free pieces of the bridge: value conversions between the Java API (which mirrors
//! moonlight-common-c's) and nightjar-core, and Nightjar's per-stream extras that lived in
//! `android_control.c` and `android_microphone.c`. Unit-tested on the host.

use std::time::Duration;

use nightjar_core::control::{ClientMessage, CursorShape, HdrMetadata};
use nightjar_core::input::queue::InputError;
use nightjar_core::sdp::AudioConfiguration;
use nightjar_core::session::{Location, ReceiveBuffer, RoamingConfig};
use rubylight_protocol::control::DisplayCaps;
use rubylight_protocol::keyboard_layout::{KeyboardLayout, LayoutSource};
use rubylight_protocol::phase_lock::{self, SlackWindow};
use rubylight_protocol::present_clock::{Grid, GridSchedule};
use rubylight_protocol::quick_suspend;
use rubylight_protocol::rate_change::RateChangeRequest;
use rubylight_protocol::screen_change::{Outcome, Panel, Request as ScreenRequest};
use rubylight_protocol::stream_dvr::{ClipResult, HostState, Op, Request};
use rubylight_protocol::text_input::TextInputRequest;

/// `HostCapabilities.NATIVE_CURSOR_SHAPE_LARGE`: the host advertised `CursorShapeVersion` 2, so
/// a cursor shape request may ask for 127 px a side and images may carry the original extent.
pub(crate) const HOST_FEATURE_CURSOR_SHAPE_LARGE: i32 = 4;

/// Whether `hostFeatures` from `MoonBridge.startConnection` has
/// [`HOST_FEATURE_CURSOR_SHAPE_LARGE`].
pub(crate) fn cursor_shape_large(host_features: i32) -> bool {
    host_features & HOST_FEATURE_CURSOR_SHAPE_LARGE != 0
}

/// `HostCapabilities.NATIVE_CURSOR_STATE`: the host advertised `CursorShapeVersion` 3, so a
/// cursor shape request may ask for cursor state.
pub(crate) const HOST_FEATURE_CURSOR_STATE: i32 = 8;

/// Whether `hostFeatures` has [`HOST_FEATURE_CURSOR_STATE`].
pub(crate) fn cursor_state(host_features: i32) -> bool {
    host_features & HOST_FEATURE_CURSOR_STATE != 0
}

/// `HostCapabilities.NATIVE_MOTION_COVER`: "Smooth over lost frames" is on and the host offers it.
pub(crate) const HOST_FEATURE_MOTION_COVER: i32 = 32;

/// Whether `hostFeatures` has [`HOST_FEATURE_MOTION_COVER`].
pub(crate) fn motion_cover(host_features: i32) -> bool {
    host_features & HOST_FEATURE_MOTION_COVER != 0
}

/// `HostCapabilities.NATIVE_FAILURE_REASON`: the host keeps why a stream failed. Java leaves it out
/// for an automatic reconnect, which has a time limit of its own.
pub(crate) const HOST_FEATURE_FAILURE_REASON: i32 = 64;

/// How long the engine waits for the PC's first video.
pub(crate) fn first_video_wait(host_features: i32) -> std::time::Duration {
    let keeps_why = host_features & HOST_FEATURE_FAILURE_REASON != 0;
    let ms = nightjar_policy::launch::first_video_wait_ms(keeps_why, false);
    std::time::Duration::from_millis(ms.into())
}

/// `LI_ERR_UNSUPPORTED`: the Java side falls back (touch to mouse, for example).
pub const LI_ERR_UNSUPPORTED: i32 = -5501;

/// The C API's return codes for input calls.
pub fn input_result(result: Result<(), InputError>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(InputError::Stopped) => -2,
        Err(InputError::Invalid) => -3,
        Err(InputError::Unsupported) => LI_ERR_UNSUPPORTED,
        Err(InputError::QueueFull) => -1,
    }
}

/// `MAKE_AUDIO_CONFIGURATION`.
pub fn audio_configuration_to_int(config: AudioConfiguration) -> i32 {
    (i32::from(config.channel_mask) << 16) | (i32::from(config.channel_count) << 8) | 0xCA
}

/// The inverse, checking the magic byte.
pub fn audio_configuration_from_int(value: i32) -> Option<AudioConfiguration> {
    (value & 0xFF == 0xCA).then_some(AudioConfiguration {
        channel_count: ((value >> 8) & 0xFF) as u8,
        channel_mask: ((value >> 16) & 0xFFFF) as u16,
    })
}

/// The passthrough codecs Java found the audio route plays, as `audio_ext::CODEC_*` bits: PCM,
/// AC3 and E-AC3 only, so a stray bit never asks the host for Opus as passthrough.
pub fn audio_passthrough(codecs: i32) -> u8 {
    use rubylight_protocol::audio_ext::{CODEC_AC3, CODEC_EAC3, CODEC_PCM};
    (codecs & 0xFF) as u8 & (CODEC_PCM | CODEC_AC3 | CODEC_EAC3)
}

/// `FecChoice.summaryPercentage()` back as the choice: -2 (or less) the host's own, -1 automatic,
/// else a fixed share, at most 100 as Foundation Sunshine takes it.
pub fn video_fec(percentage: i32) -> rubylight_protocol::fec_report::FecChoice {
    use rubylight_protocol::fec_report::FecChoice;
    match percentage {
        ..=-2 => FecChoice::Host,
        -1 => FecChoice::Auto,
        _ => FecChoice::Fixed(percentage.min(100) as u8),
    }
}

/// `STREAM_CFG_LOCAL`, `STREAM_CFG_REMOTE`, `STREAM_CFG_AUTO`.
pub fn location(streaming_remotely: i32) -> Location {
    match streaming_remotely {
        0 => Location::Local,
        1 => Location::Remote,
        _ => Location::Auto,
    }
}

/// "Client roaming (Experimental)" and "Continue on mobile data". The app reports every
/// default-network change and whether it is metered, so media never moves onto a network
/// it has not reported.
pub fn roaming_config(enabled: bool, metered: bool) -> RoamingConfig {
    RoamingConfig {
        enabled,
        metered,
        platform_hints: true,
    }
}

/// `SS_HDR_METADATA` as the C struct lays it out (13 little-endian words).
pub fn hdr_metadata_bytes(m: &HdrMetadata) -> [u8; 26] {
    let words = [
        m.display_primaries[0].0,
        m.display_primaries[0].1,
        m.display_primaries[1].0,
        m.display_primaries[1].1,
        m.display_primaries[2].0,
        m.display_primaries[2].1,
        m.white_point.0,
        m.white_point.1,
        m.max_display_luminance,
        m.min_display_luminance,
        m.max_content_light_level,
        m.max_frame_average_light_level,
        m.max_full_frame_luminance,
    ];
    let mut out = [0; 26];
    for (i, word) in words.iter().enumerate() {
        out[i * 2..i * 2 + 2].copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// The 0x5541 message for a decoded shape, as the Java side parses it
/// (docs/protocol/cursor-shape.md).
pub fn cursor_shape_message(shape: &CursorShape) -> Vec<u8> {
    let write_header = |out: &mut Vec<u8>, version: u8, kind: u8, id: u32| {
        let id = id.to_le_bytes();
        out.extend_from_slice(&[version, kind, 0, 0, id[0], id[1], id[2], id[3]]);
    };
    match shape {
        CursorShape::Hide => {
            let mut out = Vec::with_capacity(8);
            write_header(&mut out, 1, 0, 0);
            out
        }
        CursorShape::Default => {
            let mut out = Vec::with_capacity(8);
            write_header(&mut out, 1, 1, 0);
            out
        }
        CursorShape::Show { id } => {
            let mut out = Vec::with_capacity(8);
            write_header(&mut out, 1, 2, *id);
            out
        }
        CursorShape::Image {
            id,
            width,
            height,
            hotspot_x,
            hotspot_y,
            scale_percent,
            original_width,
            original_height,
            rgba,
        } => {
            let original = *original_width != 0 || *original_height != 0;
            let header_len = if original { 24 } else { 20 };
            let mut out = Vec::with_capacity(header_len + rgba.len());
            write_header(&mut out, if original { 2 } else { 1 }, 3, *id);
            for word in [*width, *height, *hotspot_x, *hotspot_y] {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(&[1, 0]);
            out.extend_from_slice(&scale_percent.to_le_bytes());
            if original {
                out.extend_from_slice(&original_width.to_le_bytes());
                out.extend_from_slice(&original_height.to_le_bytes());
            }
            out.extend_from_slice(rgba);
            out
        }
    }
}

/// `getEstimatedRttInfo`: milliseconds in the top 32 bits, variance in the bottom, -1 without.
pub fn rtt_info(rtt: Option<(Duration, Duration)>) -> i64 {
    match rtt {
        Some((rtt, variance)) => {
            let ms = |d: Duration| (d.as_millis().min(u128::from(u32::MAX))) as u64;
            ((ms(rtt) << 32) | ms(variance)) as i64
        }
        None => -1,
    }
}

/// `getVideoReceiveBufferInfo`: bytes asked in the top 32 bits, bytes granted in the bottom, -1 without.
pub fn receive_buffer_info(buffer: Option<ReceiveBuffer>) -> i64 {
    match buffer {
        Some(buffer) => {
            let bytes = |size: usize| size.min(i32::MAX as usize) as i64;
            (bytes(buffer.asked) << 32) | bytes(buffer.granted)
        }
        None => -1,
    }
}

/// `rp_display_caps_encode`'s scaling: nits to the wire units, 0 for unknown.
pub fn display_caps(hdr: bool, max_nits: f32, max_average_nits: f32, min_nits: f32) -> DisplayCaps {
    let scale = |nits: f32, per_nit: f32| {
        if nits.is_finite() && nits > 0.0 {
            (nits * per_nit + 0.5).min(u32::MAX as f32) as u32
        } else {
            0
        }
    };
    DisplayCaps {
        hdr,
        max_centinits: scale(max_nits, 100.0),
        max_average_centinits: scale(max_average_nits, 100.0),
        min_decimillinits: scale(min_nits, 10_000.0),
    }
}

/// `sendControllerAudio`: a DualSense microphone block (0x5534) or an endpoint status
/// (0x5535), with the checks `android_control.c` makes.
pub fn controller_audio_message(kind: i32, payload: &[u8]) -> Option<ClientMessage> {
    if !(8..=nightjar_core::control::haptics::MAX_PAYLOAD).contains(&payload.len()) {
        return None;
    }
    let message = match kind {
        0x5534 => ClientMessage::ControllerMicrophone(payload.to_vec()),
        0x5535 => {
            if payload.len() != 8 || payload[..2] != [1, 1] || payload[5..] != [0, 0, 0] {
                return None;
            }
            ClientMessage::ControllerAudioStatus {
                controller: u16::from_le_bytes([payload[2], payload[3]]),
                flags: payload[4],
            }
        }
        _ => return None,
    };
    message.is_valid().then_some(message)
}

/// Owned variant of [`controller_audio_message`] that moves `payload` directly into
/// `ClientMessage::ControllerMicrophone` without cloning the 200 Hz microphone buffer.
pub fn controller_audio_message_owned(kind: i32, payload: Vec<u8>) -> Option<ClientMessage> {
    if !(8..=nightjar_core::control::haptics::MAX_PAYLOAD).contains(&payload.len()) {
        return None;
    }
    let message = match kind {
        0x5534 => ClientMessage::ControllerMicrophone(payload),
        0x5535 => {
            if payload.len() != 8 || payload[..2] != [1, 1] || payload[5..] != [0, 0, 0] {
                return None;
            }
            ClientMessage::ControllerAudioStatus {
                controller: u16::from_le_bytes([payload[2], payload[3]]),
                flags: payload[4],
            }
        }
        _ => return None,
    };
    message.is_valid().then_some(message)
}

/// `sendTextInputRequest`: raise and lower notices (0x553B) on or off, with the focused
/// element's id (`TextInputVersion` 2) and normalized field bounding rectangle
/// (`TextInputVersion` 3; older hosts ignore unknown flags), never the surrounding text, which
/// Nightjar does not show.
pub fn text_input_request(enabled: bool) -> ClientMessage {
    ClientMessage::TextInputRequest(TextInputRequest {
        notices: enabled,
        surrounding_text: false,
        element_ids: enabled,
        field_rect: enabled,
        max_text: 0,
    })
}

/// `sendRateChange`: a bitrate in kbps, a rate in mHz or both (0x553C), 0 keeping that value,
/// or both 0 for the query of the stream's bitrate and rate (`RateChangeRequest::query`);
/// `None` for a negative value or a rate outside the protocol's limits.
pub fn rate_change_message(
    serial: i32,
    bitrate_kbps: i32,
    fps_millihz: i32,
) -> Option<ClientMessage> {
    let message = ClientMessage::RateChange(RateChangeRequest {
        serial: serial as u32,
        bitrate_kbps: u32::try_from(bitrate_kbps).ok()?,
        fps_millihz: u32::try_from(fps_millihz).ok()?,
    });
    message.is_valid().then_some(message)
}

/// The wire's "no screen" in `sendScreenChange` and `bridgeClScreenChange`.
pub const NO_PANEL: i32 = 255;

/// `sendScreenChange`: a foldable's screen in use (0 the one the stream started on, 1 the other)
/// with the size of the picture it shows, or [`NO_PANEL`] to take the request before it back;
/// the sequence's bits as u32. `None` for what the wire cannot carry.
pub fn screen_change_message(
    sequence: i32,
    panel: i32,
    width: i32,
    height: i32,
) -> Option<ClientMessage> {
    let sequence = sequence as u32;
    let panel = match panel {
        0 => Panel::A,
        1 => Panel::B,
        NO_PANEL => {
            let message = ClientMessage::ScreenChange(ScreenRequest::Cancel { sequence });
            return message.is_valid().then_some(message);
        }
        _ => return None,
    };
    let message = ClientMessage::ScreenChange(ScreenRequest::Select {
        sequence,
        panel,
        width: u16::try_from(width).ok()?,
        height: u16::try_from(height).ok()?,
    });
    message.is_valid().then_some(message)
}

/// The arguments of `bridgeClScreenChange(sequence, reason, panel)`: the request's sequence, the
/// wire's reason (0 applied) and the screen whose size the PC's display has, [`NO_PANEL`] when
/// the PC does not know.
pub fn screen_change_args(outcome: &Outcome) -> [i32; 3] {
    [
        outcome.sequence as i32,
        outcome.reason as i32,
        outcome.display.map_or(NO_PANEL, |(panel, ..)| panel as i32),
    ]
}

/// `sendStreamDvr`: a Stream DVR request (0x554A) with the caller's id, an op (1 state, 2 save a
/// clip, 3 start and 4 stop a recording) and the clip's seconds (0 for the whole buffer);
/// `None` for an op or a length the wire cannot carry.
pub fn stream_dvr_message(request_id: i32, op: i32, duration_secs: i32) -> Option<ClientMessage> {
    Some(ClientMessage::StreamDvr(Request {
        request_id: request_id as u32,
        op: Op::from_u8(u8::try_from(op).ok()?)?,
        duration_secs: u16::try_from(duration_secs).ok()?,
    }))
}

/// The arguments of `bridgeClDvrState(requestId, state, reason, bufferedSecs, capacitySecs,
/// recordingSecs, quotaUsedBytes, quotaLimitBytes)`, as the wire has them.
pub fn dvr_state_args(state: &HostState) -> ([i32; 6], [i64; 2]) {
    let bytes = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
    (
        [
            state.request_id as i32,
            state.state as i32,
            state.reason as i32,
            i32::from(state.ring_buffered_secs),
            i32::from(state.ring_capacity_secs),
            i32::try_from(state.recording_elapsed_secs).unwrap_or(i32::MAX),
        ],
        [
            bytes(state.quota_used_bytes),
            bytes(state.quota_limit_bytes),
        ],
    )
}

/// The arguments of `bridgeClDvrClip(requestId, outcome, reason, durationSecs, fileBytes)`.
pub fn dvr_clip_args(clip: &ClipResult) -> ([i32; 4], i64) {
    (
        [
            clip.request_id as i32,
            clip.outcome as i32,
            clip.reason as i32,
            i32::from(clip.duration_secs),
        ],
        i64::try_from(clip.file_bytes).unwrap_or(i64::MAX),
    )
}

/// Initial Quick Suspend state query (`0x554B`), sent once a host announces it so the host
/// reports the current state and pushes changes made from the PC console or another device.
pub fn quick_suspend_query() -> ClientMessage {
    ClientMessage::QuickSuspend(quick_suspend::ClientRequest {
        flags: 0,
        request_id: 1,
        op: quick_suspend::Op::QueryState,
    })
}

/// The arguments of `bridgeClQuickSuspend(requestId, state, reason, suspendedCount,
/// suspendedSinceUnixMs)`, as the wire has them.
pub fn quick_suspend_args(state: &quick_suspend::HostState) -> ([i32; 4], i64) {
    (
        [
            state.request_id as i32,
            state.state as i32,
            state.reason as i32,
            i32::from(state.suspended_count),
        ],
        i64::try_from(state.suspended_since_unix_ms).unwrap_or(i64::MAX),
    )
}

/// `sendKeyboardLayout`: the device's BCP-47 layout tag (0x553E), or `None` for an empty tag
/// or one the wire cannot carry.
pub fn keyboard_layout_message(tag: &str) -> Option<ClientMessage> {
    if tag.is_empty() {
        return None;
    }
    let message = ClientMessage::KeyboardLayout(KeyboardLayout {
        source: LayoutSource::Bcp47,
        klid: 0,
        tag: tag.to_owned(),
    });
    message.is_valid().then_some(message)
}

/// The RTP timestamp back from moonlight-common-c's `presentationTimeUs`
/// (`floor(rtp * 1000 / 90)`), as `android_present_clock.c` recovers it.
pub fn rtp_from_presentation_us(us: u64) -> u32 {
    (us * 9).div_ceil(100) as u32
}

/// The vsync grid of `presentClockScheduleOnGrid` in microseconds, from `System.nanoTime()`
/// values (as `android_present_clock.c`).
pub fn grid_from_ns(anchor_ns: i64, interval_ns: i64, lead_ns: i64, slack_ns: i64) -> Grid {
    Grid {
        anchor_us: anchor_ns.div_euclid(1000),
        interval_us: (interval_ns + 500).div_euclid(1000),
        lead_us: lead_ns.div_euclid(1000),
        slack_us: slack_ns.div_euclid(1000),
    }
}

/// `presentClockScheduleOnGrid`'s out array: release time (ns), vsync (ns), vsync index, flags
/// (1 late, 2 shares the previous frame's vsync), hold (us), host-to-vsync latency (us, -1 without
/// clock sync) and how late the frame was (us). A frame that is not held keeps the ready time's
/// sub-microsecond part, so it is not released early.
pub fn grid_schedule_to_ns(
    s: &GridSchedule,
    ready_ns: i64,
    anchor_ns: i64,
    interval_ns: i64,
    lead_ns: i64,
) -> [i64; 7] {
    let vsync_ns = anchor_ns + s.vsync_index * interval_ns;
    let release_ns = if s.hold_us == 0 {
        ready_ns
    } else {
        (vsync_ns - lead_ns).max(ready_ns)
    };
    [
        release_ns,
        vsync_ns,
        s.vsync_index,
        i64::from(s.late) | (i64::from(s.shares_vsync) << 1),
        s.hold_us,
        s.latency_us.unwrap_or(-1),
        s.late_by_us,
    ]
}

/// Phase lock reports (`android_control.c`): frame slack is collected on the render path;
/// every half second a report is made from at least ten frames, and the background sender
/// sends the newest one if it is at most a second old.
pub struct PhaseLockReports {
    window: SlackWindow,
    stable_period_ns: i64,
    last_frame_ms: Option<u64>,
    last_report_ms: Option<u64>,
    pending: Option<(phase_lock::Report, u64)>,
    lead_us: i32,
}

pub const PHASE_LOCK_REPORT_INTERVAL_MS: u64 = 500;
const PHASE_LOCK_MIN_FRAMES: usize = 10;
const PHASE_LOCK_MAX_REPORT_AGE_MS: u64 = 1000;
const PHASE_LOCK_GAP_RESET_MS: u64 = 250;
const PHASE_LOCK_MAX_REPORT_WINDOW_MS: u64 = 1500;
const PHASE_LOCK_PERIOD_JITTER_NS: i64 = 500;
const PHASE_LOCK_MIN_PERIOD_NS: i64 = 2_000_000;
const PHASE_LOCK_MAX_PERIOD_NS: i64 = 41_700_000;

impl Default for PhaseLockReports {
    fn default() -> Self {
        Self {
            window: SlackWindow::default(),
            stable_period_ns: 0,
            last_frame_ms: None,
            last_report_ms: None,
            pending: None,
            lead_us: i32::MIN,
        }
    }
}

impl PhaseLockReports {
    /// Clears accumulated samples and any unsent report (for display/stream rate changes or stalls).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Adds a frame; true when a new report is ready for [`Self::take`].
    pub fn push(&mut self, slack_ns: i64, period_ns: i64, now_ms: u64) -> bool {
        if !(PHASE_LOCK_MIN_PERIOD_NS..=PHASE_LOCK_MAX_PERIOD_NS).contains(&period_ns) {
            self.reset();
            return false;
        }
        if self.last_frame_ms.is_none_or(|last| {
            now_ms < last || now_ms.saturating_sub(last) > PHASE_LOCK_GAP_RESET_MS
        }) {
            self.reset();
            self.last_report_ms = Some(now_ms);
        }
        let period_ns = if self.stable_period_ns > 0
            && (period_ns - self.stable_period_ns).abs() <= PHASE_LOCK_PERIOD_JITTER_NS
        {
            self.stable_period_ns
        } else {
            if self.stable_period_ns != 0 {
                self.pending = None;
                self.last_report_ms = Some(now_ms);
            }
            self.stable_period_ns = period_ns;
            period_ns
        };
        self.last_frame_ms = Some(now_ms);
        self.window.push(slack_ns, period_ns);
        let elapsed_ms = now_ms.saturating_sub(self.last_report_ms.unwrap_or(now_ms));
        if elapsed_ms < PHASE_LOCK_REPORT_INTERVAL_MS {
            return false;
        }
        if self.window.len() < PHASE_LOCK_MIN_FRAMES {
            if elapsed_ms >= PHASE_LOCK_MAX_REPORT_WINDOW_MS {
                self.window.report(PHASE_LOCK_MIN_FRAMES);
                self.last_report_ms = Some(now_ms);
            }
            return false;
        }
        let elapsed_ns = elapsed_ms.min(u32::MAX as u64) as i64 * 1_000_000;
        self.last_report_ms = Some(now_ms);
        match self.window.report_over(PHASE_LOCK_MIN_FRAMES, elapsed_ns) {
            Some(report) => {
                self.lead_us = report.lead_ns / 1000;
                self.pending = Some((report, now_ms));
                true
            }
            None => false,
        }
    }

    /// The pending report if it is fresh; the mailbox is emptied either way.
    pub fn take(&mut self, now_ms: u64) -> Option<phase_lock::Report> {
        let (report, at) = self.pending.take()?;
        (now_ms >= at && now_ms.saturating_sub(at) <= PHASE_LOCK_MAX_REPORT_AGE_MS)
            .then_some(report)
    }

    /// The early edge of the last report in microseconds, `i32::MIN` before the first.
    pub fn lead_us(&self) -> i32 {
        self.lead_us
    }
}

/// Opus frame sizes at 48 kHz from 2.5 to 60 ms, the ones `sendMicrophonePcm` takes.
pub fn valid_microphone_frame(samples: usize) -> bool {
    matches!(samples, 120 | 240 | 480 | 960 | 1920 | 2880)
}

/// A longer gap between microphone frames (mute, a stall) restarts the encoder.
pub const MIC_RESET_GAP_MS: u64 = 200;

/// Whether to encrypt every stream: only with hardware AES and more than two cores, as
/// `callbacks.c` decides from cpufeatures.
pub fn has_fast_aes() -> bool {
    if std::thread::available_parallelism().map_or(1, |n| n.get()) <= 2 {
        return false;
    }
    cpu_has_aes()
}

#[cfg(target_arch = "aarch64")]
fn cpu_has_aes() -> bool {
    std::arch::is_aarch64_feature_detected!("aes")
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn cpu_has_aes() -> bool {
    std::arch::is_x86_feature_detected!("aes")
}

#[cfg(all(target_arch = "arm", target_os = "android"))]
fn cpu_has_aes() -> bool {
    const AT_HWCAP2: libc::c_ulong = 26;
    const HWCAP2_AES: libc::c_ulong = 1;
    unsafe { libc::getauxval(AT_HWCAP2) & HWCAP2_AES != 0 }
}

#[cfg(not(any(
    target_arch = "aarch64",
    target_arch = "x86",
    target_arch = "x86_64",
    all(target_arch = "arm", target_os = "android")
)))]
fn cpu_has_aes() -> bool {
    // Assume new architectures have crypto acceleration, as callbacks.c does.
    true
}

#[cfg(test)]
mod tests;
