//! Shared bitstream-parser, stall-clock, colour-metadata, and rebuild helpers for the
//! native/direct video decoder pipeline drivers (`vk_direct`, `d3d12_direct`, `vaapi_direct`,
//! `v4l2_direct`, and `macos_vt_direct`).

use std::sync::atomic::Ordering;

#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
use nightjar_core::sdp::{COLOR_RANGE_FULL, COLORSPACE_REC_601, COLORSPACE_REC_2020};
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
use nightjar_core::session::DecodeStatus;
use nightjar_core::session::VideoSetup;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
use nightjar_core::video::FrameType;

use super::{Shared, lock};
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
use crate::native_decode::{
    Av1Parser, Av1PictureInfo, HevcPictureInfo, ParseError, PictureInfo, SeiMetadata,
};
use crate::native_decode::{Codec, HevcParser, Parser};

/// Maximum time without any decoded output while frames are being submitted before declaring
/// a native or direct decoder session stalled and falling back to FFmpeg.
pub(super) const SILENT_STALL_US: u64 = 1_500_000;

/// Arms the silent-stall clock unless it is already armed: the first submit that cannot
/// produce output starts the 1.5 s bound, later ones do not restart it.
pub(super) fn arm_stall(since: Option<u64>, started_us: u64) -> Option<u64> {
    since.or(Some(started_us))
}

/// In-place variant of [`arm_stall`]: sets `stall_since_us` to `Some(started_us)` only when
/// it is not already running.
pub(super) fn arm_stall_since(stall_since_us: &mut Option<u64>, started_us: u64) {
    *stall_since_us = arm_stall(*stall_since_us, started_us);
}

/// Returns `Err` when the stall clock has been armed for at least [`SILENT_STALL_US`].
pub(super) fn check_stall(
    stall_since_us: Option<u64>,
    now_us: u64,
    label: &str,
) -> Result<(), String> {
    if let Some(since) = stall_since_us
        && now_us.saturating_sub(since) >= SILENT_STALL_US
    {
        return Err(format!("{label} produced no decoded frames within 1.5 s"));
    }
    Ok(())
}

/// [`check_stall`] for a decoder that may be `waiting` for a key frame. The pictures it drops
/// until then are no stall of its own, and `Decoder::frame_failed` bounds the wait.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn check_stall_unless_waiting(
    waiting: bool,
    stall_since_us: Option<u64>,
    now_us: u64,
    label: &str,
) -> Result<(), String> {
    if waiting {
        return Ok(());
    }
    check_stall(stall_since_us, now_us, label)
}

/// Pictures a native decoder gave up because a reference was missing or damaged.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
#[derive(Default)]
pub(super) struct Losses {
    at_us: smallvec::SmallVec<[u64; 3]>,
}

#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
impl Losses {
    /// Notes one more. True for the third within ten seconds: the receiver holds back what a
    /// lost packet breaks, so the decoder most likely follows the references wrongly, and one
    /// key frame after another would not help.
    pub(super) fn keep_happening(&mut self, now_us: u64) -> bool {
        self.at_us
            .retain(|at| now_us.saturating_sub(*at) < 10_000_000);
        self.at_us.push(now_us);
        self.at_us.len() >= 3
    }
}

/// Clears `stall_since_us` only when a frame actually reached the decoded counter; dropped
/// or failed frames leave `last_decoded_count` unchanged so the stall deadline stays armed.
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos"
))]
pub(super) fn note_decoded_progress(
    last_decoded_count: &mut u64,
    stall_since_us: &mut Option<u64>,
    decoded_now: u64,
) {
    if decoded_now != *last_decoded_count {
        *last_decoded_count = decoded_now;
        *stall_since_us = None;
    }
}

/// Newly GPU-confirmed decodes since `applied` was last synced into the shared counter:
/// saturating, so a restarted session's smaller count applies nothing rather than underflowing.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn confirmed_delta(applied: u64, confirmed: u64) -> u64 {
    confirmed.saturating_sub(applied)
}

/// Syncs a session's GPU-confirmed decode count into `shared.counters.decoded` and clears
/// the stall clock only when at least one new confirmation arrived.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn sync_confirmed_decoded(
    applied_confirmed: &mut u64,
    confirmed: u64,
    shared: &Shared,
    stall_since_us: &mut Option<u64>,
) {
    let delta = confirmed_delta(*applied_confirmed, confirmed);
    if delta > 0 {
        *applied_confirmed += delta;
        shared.counters.decoded.fetch_add(delta, Ordering::Relaxed);
        *stall_since_us = None;
    }
}

/// Resolves display and coded dimensions (falling back to `setup` / display sizes on
/// overflow) and returns `(width, height, coded_width, coded_height, visible_crop)`.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn resolve_picture_geometry(
    setup: VideoSetup,
    display_w: u32,
    display_h: u32,
    coded_w: u32,
    coded_h: u32,
) -> (i32, i32, i32, i32, Option<(i32, i32)>) {
    let width = i32::try_from(display_w).unwrap_or(setup.width);
    let height = i32::try_from(display_h).unwrap_or(setup.height);
    let coded_width = i32::try_from(coded_w).unwrap_or(width);
    let coded_height = i32::try_from(coded_h).unwrap_or(height);
    let visible = visible_crop(width, height, coded_width, coded_height);
    (width, height, coded_width, coded_height, visible)
}

/// Inputs for [`build_dmabuf_meta`].
#[cfg(target_os = "linux")]
pub(super) struct DmabufMetaInput<'a> {
    pub(super) setup: &'a VideoSetup,
    pub(super) parsed: &'a Parsed,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) coded_width: i32,
    pub(super) coded_height: i32,
    pub(super) ten_bit: bool,
    pub(super) pts: i64,
    pub(super) session_generation: u64,
}

/// Shared `V4l2Meta` construction for the Linux DMA-BUF native rungs (`vaapi_direct`,
/// `v4l2_direct`).
#[cfg(target_os = "linux")]
pub(super) fn build_dmabuf_meta(input: DmabufMetaInput<'_>) -> crate::media::V4l2Meta {
    let sei = parsed_sei(input.parsed);
    let transfer = parsed_transfer_characteristics(input.parsed);
    crate::media::V4l2Meta {
        width: input.width,
        height: input.height,
        coded_width: input.coded_width,
        coded_height: input.coded_height,
        ten_bit: input.ten_bit,
        pts: input.pts,
        color_space: meta_color_space_for(input.setup, input.parsed),
        color_range: meta_color_range_for(input.setup, input.parsed),
        // The AU's parsed VUI transfer (18 for HLG), so the presenter's
        // HLG route can fire; undescribed reads as 0.
        color_trc: meta_color_trc(transfer),
        centred_chroma: parsed_centred_chroma(input.parsed),
        hdr10_plus_peak: sei.hdr10_plus_peak,
        dolby_vision: sei.dolby_vision,
        session_generation: input.session_generation,
    }
}

/// Shared accounting for an unrecoverable `PipelineFull` frame drop: arms the stall clock,
/// increments `replaced`, logs once per open session, and returns [`DecodeStatus::NeedIdr`].
/// `Err` when frames have been dropped like this for [`SILENT_STALL_US`] with none decoded.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn record_pipeline_full_drop(
    shared: &Shared,
    stall_since_us: &mut Option<u64>,
    said_full: &mut bool,
    started: u64,
    label: &str,
) -> Result<DecodeStatus, String> {
    arm_stall_since(stall_since_us, started);
    check_stall(*stall_since_us, started, label)?;
    shared.counters.replaced.fetch_add(1, Ordering::Relaxed);
    if !*said_full {
        *said_full = true;
        eprintln!(
            "nightjar: {label}: every output picture is in use, dropping this frame (counted, not repeated) and asking for a key frame"
        );
    }
    Ok(pipeline_full_status(false))
}

/// Records one presented picture's timing sample into `shared.decode_window`.
pub(super) fn record_decode_window(shared: &Shared, enqueue_us: u64, input_us: u64, ready_us: u64) {
    let fps_millihz = shared.fps_millihz.load(Ordering::Relaxed).max(1);
    let mut timing = lock(&shared.decode_window);
    if timing.samples == 0 {
        timing.first_us = ready_us;
    }
    timing.last_us = ready_us;
    timing.samples += 1;
    timing.decoder_queue_us += input_us.saturating_sub(enqueue_us);
    let budget_us = 2_000_000_000 / u64::from(fps_millihz);
    timing.late += u32::from(ready_us.saturating_sub(enqueue_us) >= budget_us);
}

/// Packs frame number and RTP timestamp into the 64-bit presentation timestamp carried in
/// picture metadata.
pub(super) fn frame_pts(number: u32, rtp_timestamp: u32) -> i64 {
    (i64::from(number) << 32) | i64::from(rtp_timestamp)
}

/// Returns the visible crop rectangle when display dimensions are smaller than coded dimensions.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn visible_crop(
    width: i32,
    height: i32,
    coded_width: i32,
    coded_height: i32,
) -> Option<(i32, i32)> {
    (width < coded_width || height < coded_height).then_some((width.max(0), height.max(0)))
}

/// Maps `VideoSetup::color_space` to the FFmpeg/CICP matrix code stored in native picture metadata.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
fn meta_color_space(setup: &VideoSetup) -> i32 {
    match setup.color_space {
        COLORSPACE_REC_601 => 5,
        COLORSPACE_REC_2020 => 9,
        _ => 1,
    }
}

/// Maps `VideoSetup::color_range` to the FFmpeg range code stored in native picture metadata.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
fn meta_color_range(setup: &VideoSetup) -> i32 {
    if setup.color_range == COLOR_RANGE_FULL {
        2
    } else {
        1
    }
}

/// Resolves the FFmpeg/CICP matrix code for a native decoded picture, preferring the bitstream's
/// signalled VUI/sequence matrix coefficients when present and specified, and falling back to
/// `setup.color_space` otherwise.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn meta_color_space_for(setup: &VideoSetup, parsed: &Parsed) -> i32 {
    parsed_color_space(parsed).unwrap_or_else(|| meta_color_space(setup))
}

/// Resolves the FFmpeg range code (`1` limited, `2` full) for a native decoded picture, preferring
/// the bitstream's signalled VUI/sequence range flag when present and falling back to
/// `setup.color_range` otherwise.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn meta_color_range_for(setup: &VideoSetup, parsed: &Parsed) -> i32 {
    parsed_color_range(parsed).unwrap_or_else(|| meta_color_range(setup))
}

/// The `color_trc` a native picture's metadata carries for its parsed VUI/sequence transfer:
/// the signalled CICP value (18 for HLG, 16 for PQ, etc.) or 0 (unspecified) when absent.
#[cfg_attr(
    any(target_os = "macos", target_os = "ios", target_os = "tvos"),
    allow(dead_code)
)]
pub(super) fn meta_color_trc(transfer: Option<u32>) -> i32 {
    transfer.map_or(0, |t| t as i32)
}

/// The stream's codec as the native parsers see it (the FFmpeg ladder's `codec_of`).
#[cfg_attr(
    any(target_os = "macos", target_os = "ios", target_os = "tvos"),
    allow(dead_code)
)]
pub(super) fn native_codec_of(setup: &VideoSetup) -> Codec {
    match super::ffmpeg::codec_of(setup) {
        crate::media::Codec::H264 => Codec::H264,
        crate::media::Codec::Hevc => Codec::Hevc,
        crate::media::Codec::Av1 => Codec::Av1,
    }
}

/// Human-readable codec label for native-rung parse/decode diagnostics.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn codec_label(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "H.264",
        Codec::Hevc => "HEVC",
        Codec::Av1 => "AV1",
    }
}

/// The Phase 1 H.264 parser behind a sole-owner move: its cros-codecs SPS/PPS cache is `Rc`,
/// so the parser itself is not `Send`, but it is only ever touched through `&mut` by the one
/// decoder thread that owns it — moving the whole value transfers that sole ownership.
#[cfg_attr(
    any(target_os = "macos", target_os = "ios", target_os = "tvos"),
    allow(dead_code)
)]
struct SendParser(Parser);

// SAFETY: see the type doc; no `Rc` clone is ever shared across threads.
unsafe impl Send for SendParser {}

/// The Phase 1 HEVC parser behind the same sole-owner move.
#[cfg_attr(
    any(target_os = "macos", target_os = "ios", target_os = "tvos"),
    allow(dead_code)
)]
struct SendHevcParser(HevcParser);

// SAFETY: see `SendParser`; no `Rc` clone is ever shared across threads.
unsafe impl Send for SendHevcParser {}

/// The Phase 1 AV1 parser behind the same sole-owner move.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
struct SendAv1Parser(Av1Parser);

// SAFETY: see `SendParser`; no `Rc` clone is ever shared across threads.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
unsafe impl Send for SendAv1Parser {}

/// One parsed access unit, codec-shaped as its parser produced it. Variants are boxed because
/// the info types are multi-kilobyte and only one codec is live per stream.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) enum Parsed {
    H264(Box<PictureInfo>),
    Hevc(Box<HevcPictureInfo>),
    Av1(Box<Av1PictureInfo>),
}

/// Sole-owner bundle of the H.264, HEVC, and AV1 Phase 1 parsers for 3-codec native rungs
/// (`vk_direct`, `d3d12_direct`, `vaapi_direct`).
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) struct AllCodecParsers {
    h264: SendParser,
    hevc: SendHevcParser,
    av1: SendAv1Parser,
}

#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
impl AllCodecParsers {
    pub(super) fn new() -> Self {
        Self {
            h264: SendParser(Parser::new()),
            hevc: SendHevcParser(HevcParser::new()),
            av1: SendAv1Parser(Av1Parser::new()),
        }
    }

    pub(super) fn reset(&mut self, codec: Codec) {
        match codec {
            Codec::H264 => self.h264 = SendParser(Parser::new()),
            Codec::Hevc => self.hevc = SendHevcParser(HevcParser::new()),
            Codec::Av1 => self.av1 = SendAv1Parser(Av1Parser::new()),
        }
    }

    /// Parses one access unit into one or more codec-shaped pictures (AV1 AUs may carry
    /// multiple pictures such as a hidden reference plus a show-existing presentation).
    pub(super) fn parse_access_unit(
        &mut self,
        codec: Codec,
        data: &[u8],
    ) -> Result<smallvec::SmallVec<[Parsed; 1]>, ParseError> {
        match codec {
            Codec::H264 => self
                .h264
                .0
                .parse_access_unit(Codec::H264, data)
                .map(|info| smallvec::smallvec![Parsed::H264(Box::new(info))]),
            Codec::Hevc => self
                .hevc
                .0
                .parse_access_unit(data)
                .map(|info| smallvec::smallvec![Parsed::Hevc(Box::new(info))]),
            Codec::Av1 => self.av1.0.parse_access_unit_multi(data).map(|infos| {
                infos
                    .into_iter()
                    .map(|info| Parsed::Av1(Box::new(info)))
                    .collect()
            }),
        }
    }
}

/// Sole-owner bundle of the H.264 and HEVC Phase 1 parsers for `v4l2_direct`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) struct H264HevcParsers {
    h264: SendParser,
    hevc: SendHevcParser,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl H264HevcParsers {
    pub(super) fn new() -> Self {
        Self {
            h264: SendParser(Parser::new()),
            hevc: SendHevcParser(HevcParser::new()),
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn reset(&mut self, codec: Codec) {
        match codec {
            Codec::H264 => self.h264 = SendParser(Parser::new()),
            Codec::Hevc => self.hevc = SendHevcParser(HevcParser::new()),
            Codec::Av1 => {}
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn parse_access_unit(
        &mut self,
        codec: Codec,
        data: &[u8],
    ) -> Result<Parsed, ParseError> {
        match codec {
            Codec::H264 => self
                .h264
                .0
                .parse_access_unit(Codec::H264, data)
                .map(|info| Parsed::H264(Box::new(info))),
            Codec::Hevc => self
                .hevc
                .0
                .parse_access_unit(data)
                .map(|info| Parsed::Hevc(Box::new(info))),
            Codec::Av1 => Err(ParseError::UnsupportedPhase1(Codec::Av1)),
        }
    }
}

/// The parsed picture's signalled matrix coefficients (CICP), when its colour description is
/// present and specifies a matrix (excluding unspecified `2`).
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn parsed_color_space(parsed: &Parsed) -> Option<i32> {
    let matrix = match parsed {
        Parsed::H264(info) => info
            .params
            .h264
            .as_ref()
            .and_then(|h264| h264.vui.as_ref())
            .filter(|vui| vui.colour_description_present_flag)
            .map(|vui| i32::from(vui.matrix_coefficients)),
        Parsed::Hevc(info) => info
            .params
            .vui
            .as_ref()
            .filter(|vui| vui.colour_description_present_flag)
            .map(|vui| vui.matrix_coeffs as i32),
        Parsed::Av1(info) => info
            .params
            .color_description_present_flag
            .then_some(i32::from(info.params.matrix_coefficients)),
    }?;
    (matrix != 2).then_some(matrix)
}

/// The parsed picture's signalled colour range (`1` limited, `2` full), when present in the
/// bitstream: H.264/HEVC from SPS VUI `video_signal_type_present_flag`, AV1 from sequence
/// `color_config`.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn parsed_color_range(parsed: &Parsed) -> Option<i32> {
    let full = match parsed {
        Parsed::H264(info) => info
            .params
            .h264
            .as_ref()
            .and_then(|h264| h264.vui.as_ref())
            .filter(|vui| vui.video_signal_type_present_flag)
            .map(|vui| vui.video_full_range_flag)?,
        Parsed::Hevc(info) => info
            .params
            .vui
            .as_ref()
            .filter(|vui| vui.video_signal_type_present_flag)
            .map(|vui| vui.video_full_range_flag)?,
        Parsed::Av1(info) => info.params.color_range,
    };
    Some(if full { 2 } else { 1 })
}

/// The parsed picture's signalled transfer characteristics (CICP), when its colour description is
/// present and specifies a transfer (excluding unspecified `2`): H.264/HEVC from the SPS VUI, AV1
/// from the sequence colour config.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn parsed_transfer_characteristics(parsed: &Parsed) -> Option<u32> {
    let trc = match parsed {
        Parsed::H264(info) => info
            .params
            .h264
            .as_ref()
            .and_then(|h264| h264.vui.as_ref())
            .filter(|vui| vui.colour_description_present_flag)
            .map(|vui| u32::from(vui.transfer_characteristics)),
        Parsed::Hevc(info) => info
            .params
            .vui
            .as_ref()
            .filter(|vui| vui.colour_description_present_flag)
            .map(|vui| vui.transfer_characteristics),
        Parsed::Av1(info) => info
            .params
            .color_description_present_flag
            .then_some(u32::from(info.params.transfer_characteristics)),
    }?;
    (trc != 2).then_some(trc)
}

/// Whether the parsed picture's 4:2:0 chroma sits midway between two luma columns, matching
/// [`crate::media::centred_chroma`]: H.264/HEVC VUI `chroma_sample_loc_type_top_field` in
/// `{1 (center), 3 (top), 5 (bottom)}` when `chroma_loc_info_present_flag` is set; unspecified
/// or `{0 (left), 2 (top-left), 4 (bottom-left)}` counts as left-sited. AV1 §6.4.2 defines
/// only `CSP_UNKNOWN` (0), `CSP_VERTICAL` (1, left), and `CSP_COLOCATED` (2, top-left), none
/// of which are horizontally centred.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn parsed_centred_chroma(parsed: &Parsed) -> bool {
    match parsed {
        Parsed::H264(info) => info
            .params
            .h264
            .as_ref()
            .and_then(|h264| h264.vui.as_ref())
            .filter(|vui| vui.chroma_loc_info_present_flag)
            .is_some_and(|vui| matches!(vui.chroma_sample_loc_type_top_field, 1 | 3 | 5)),
        Parsed::Hevc(info) => info
            .params
            .vui
            .as_ref()
            .filter(|vui| vui.chroma_loc_info_present_flag)
            .is_some_and(|vui| matches!(vui.chroma_sample_loc_type_top_field, 1 | 3 | 5)),
        Parsed::Av1(info) => {
            let _ = info.params.chroma_sample_position;
            false
        }
    }
}

/// H.264 and HEVC accept the host's IDR indication. AV1 may pack
/// dependent pictures in the same access unit, so check the picture itself.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn parsed_is_keyframe(parsed: &Parsed, frame_type: FrameType) -> bool {
    match parsed {
        Parsed::H264(info) => info.is_idr || frame_type == FrameType::Idr,
        Parsed::Hevc(info) => info.is_idr || frame_type == FrameType::Idr,
        Parsed::Av1(info) => info.frame.is_recovery_point(),
    }
}

/// A later keyframe cannot repair leading pictures that would be submitted
/// against stale reference slots while recovering from a dropped access unit.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn starts_with_keyframe(pictures: &[Parsed], frame_type: FrameType) -> bool {
    pictures
        .first()
        .is_some_and(|parsed| parsed_is_keyframe(parsed, frame_type))
}

/// Dynamic HDR SEI/RPU metadata carried by a parsed access unit.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn parsed_sei(parsed: &Parsed) -> SeiMetadata {
    match parsed {
        Parsed::H264(info) => info.sei,
        Parsed::Hevc(info) => info.sei,
        Parsed::Av1(info) => info.sei,
    }
}

/// Display (render/cropped) dimensions carried by a parsed picture.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn parsed_display_size(parsed: &Parsed) -> (u32, u32) {
    match parsed {
        Parsed::H264(info) => (info.params.display_width, info.params.display_height),
        Parsed::Hevc(info) => (info.params.display_width, info.params.display_height),
        // An encoder that codes whole blocks renders less than it codes. One that codes less than
        // it renders wants the picture scaled, which showing all of it does.
        Parsed::Av1(info) => (
            info.frame.render_width.min(info.frame.upscaled_width),
            info.frame.render_height.min(info.frame.frame_height),
        ),
    }
}

/// Coded dimensions carried by a parsed picture.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn parsed_coded_size(parsed: &Parsed) -> (u32, u32) {
    match parsed {
        Parsed::H264(info) => (info.params.coded_width, info.params.coded_height),
        Parsed::Hevc(info) => (info.params.coded_width, info.params.coded_height),
        Parsed::Av1(info) => (info.frame.frame_width, info.frame.frame_height),
    }
}

/// Whether a parsed H.264/HEVC access unit is 8-bit 4:2:0 (the only format `v4l2_direct`
/// admits this wave).
#[cfg(target_os = "linux")]
pub(super) fn is_eight_bit_420_h264_hevc(parsed: &Parsed) -> bool {
    match parsed {
        Parsed::H264(info) => {
            info.params.chroma_format_idc == 1
                && matches!(
                    (info.params.bit_depth_luma, info.params.bit_depth_chroma),
                    (8, 8)
                )
        }
        Parsed::Hevc(info) => {
            info.params.chroma_format_idc == 1
                && !info.params.separate_colour_plane_flag
                && matches!(
                    (
                        info.params.bit_depth_luma_minus8,
                        info.params.bit_depth_chroma_minus8
                    ),
                    (0, 0)
                )
        }
        Parsed::Av1(_) => false,
    }
}

/// Shared tail of an in-rung session rebuild: clears the stall clock and one-shot full-ring
/// log flag, counts the rebuild, and advances the global decoder generation.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn finish_rebuild(
    stall_since_us: &mut Option<u64>,
    said_full: &mut bool,
    rebuilds: &mut u64,
) {
    *stall_since_us = None;
    *said_full = false;
    *rebuilds = rebuilds.saturating_add(1);
    super::bump_decoder_generation();
}

/// Whether dropping an access unit after `PipelineFull` requires requesting an IDR frame
/// versus proceeding normally when a retry succeeded.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn pipeline_full_status(succeeded_on_retry: bool) -> DecodeStatus {
    if succeeded_on_retry {
        DecodeStatus::Ok
    } else {
        DecodeStatus::NeedIdr
    }
}

/// Context for [`handle_parse_error`].
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) struct ParseErrorCtx<'a> {
    pub(super) waiting_for_idr: bool,
    pub(super) rebuilt: bool,
    pub(super) frame_type: FrameType,
    pub(super) backend_label: &'a str,
    pub(super) codec: Codec,
}

/// Returns `Ok(DecodeStatus::NeedIdr)` while waiting for an opening/recovery keyframe on a
/// non-IDR parse error; otherwise records a decode error and returns a formatted failure.
/// Waiting is no stall of the decoder's: `Decoder::frame_failed` bounds it.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(super) fn handle_parse_error(
    shared: &Shared,
    ctx: ParseErrorCtx<'_>,
    error: ParseError,
) -> Result<DecodeStatus, String> {
    if ctx.waiting_for_idr && !ctx.rebuilt && ctx.frame_type != FrameType::Idr {
        return Ok(DecodeStatus::NeedIdr);
    }
    shared
        .counters
        .decode_errors
        .fetch_add(1, Ordering::Relaxed);
    Err(format!(
        "{} {} could not parse the access unit: {error}",
        ctx.backend_label,
        codec_label(ctx.codec)
    ))
}

/// Validates that a parsed access unit for `v4l2_direct` is 8-bit 4:2:0 H.264/HEVC,
/// recording a decode error and returning a refusal message otherwise.
#[cfg(target_os = "linux")]
pub(super) fn require_eight_bit_420_dmabuf(
    shared: &Shared,
    parsed: &Parsed,
    backend_label: &str,
    detail: &str,
) -> Result<(), String> {
    if is_eight_bit_420_h264_hevc(parsed) {
        return Ok(());
    }
    shared
        .counters
        .decode_errors
        .fetch_add(1, Ordering::Relaxed);
    Err(format!(
        "{backend_label} only decodes 8-bit 4:2:0 H.264/HEVC ({detail})"
    ))
}

/// The pure rung gate of `v4l2_direct`: native decoders on, 8-bit unpacked 4:2:0 H.264 or
/// HEVC, not refused this stream, DMA-BUF presenter ready, probed device node available, and
/// `Hardware::Auto` selected.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(super) fn dmabuf_rung_eligible(
    native_on: bool,
    codec: Codec,
    ten_bit: bool,
    chroma444: bool,
    chroma_packing: u8,
    refused: bool,
    presenter_ready: bool,
    device_found: bool,
    auto_hardware: bool,
) -> bool {
    native_on
        && matches!(codec, Codec::H264 | Codec::Hevc)
        && !ten_bit
        && !chroma444
        && chroma_packing == 0
        && !refused
        && presenter_ready
        && device_found
        && auto_hardware
}

/// Direct VideoToolbox callbacks may overlap. Hold the sequence lock through publication.
#[cfg(any(target_vendor = "apple", test))]
pub(super) fn publish_newer(last: &std::sync::Mutex<u64>, seq: u64, publish: impl FnOnce()) {
    let mut last = lock(last);
    if seq > *last {
        *last = seq;
        publish();
    }
}

#[test]
fn direct_callbacks_publish_only_newer_pictures() {
    let last = std::sync::Mutex::new(0);
    let shown = std::sync::Mutex::new(Vec::new());
    let complete = |seq| publish_newer(&last, seq, || shown.lock().unwrap().push(seq));
    for seq in [102, 101, 103] {
        complete(seq);
    }
    assert_eq!(*shown.lock().unwrap(), [102, 103]);
    std::thread::scope(|scope| {
        for seq in 104..120 {
            scope.spawn(move || complete(seq));
        }
    });
    let pictures = shown.into_inner().unwrap();
    assert!(pictures.windows(2).all(|p| p[0] < p[1]));
    assert_eq!(pictures.last(), Some(&119));
}

#[cfg(all(
    test,
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos"))
))]
mod tests {
    use super::*;
    use nightjar_core::sdp::{COLOR_RANGE_LIMITED, COLORSPACE_REC_709};

    #[test]
    fn native_meta_prefers_bitstream_vui_range_and_matrix_and_falls_back_to_setup() {
        let samples = crate::mp4::read(crate::latency_bench::AV1_CLIP)
            .expect("bundled AV1 clip")
            .samples;
        let mut parser = Av1Parser::new();
        let mut info = parser
            .parse_access_unit(&samples[0])
            .expect("first AV1 AU parses");

        let make_setup = |color_space: i32, color_range: i32| VideoSetup {
            format: nightjar_core::sdp::VIDEO_FORMAT_AV1_MAIN8,
            width: 1920,
            height: 1080,
            fps: 60,
            chroma_packing: 0,
            logical_width: 1920,
            logical_height: 1080,
            color_space,
            color_range,
        };
        let setup_full_601 = make_setup(COLORSPACE_REC_601, COLOR_RANGE_FULL);
        // Explicit AV1 bitstream signalling (limited range, BT.709) overrides requested setup.
        info.params.color_range = false;
        info.params.color_description_present_flag = true;
        info.params.matrix_coefficients = 1;
        let parsed = Parsed::Av1(Box::new(info.clone()));
        assert_eq!(meta_color_range_for(&setup_full_601, &parsed), 1);
        assert_eq!(meta_color_space_for(&setup_full_601, &parsed), 1);

        // Full-range BT.2020 in bitstream overrides limited BT.709 setup.
        let setup_limited_709 = make_setup(COLORSPACE_REC_709, COLOR_RANGE_LIMITED);
        info.params.color_range = true;
        info.params.matrix_coefficients = 9;
        let parsed_bt2020 = Parsed::Av1(Box::new(info.clone()));
        assert_eq!(meta_color_range_for(&setup_limited_709, &parsed_bt2020), 2);
        assert_eq!(meta_color_space_for(&setup_limited_709, &parsed_bt2020), 9);

        // Explicit identity matrix (CICP 0) is preserved rather than treated as unspecified.
        info.params.matrix_coefficients = 0;
        let parsed_identity = Parsed::Av1(Box::new(info.clone()));
        assert_eq!(meta_color_space_for(&setup_full_601, &parsed_identity), 0);

        // Unspecified matrix (CICP 2) falls back to setup.color_space.
        info.params.matrix_coefficients = 2;
        let parsed_unspec = Parsed::Av1(Box::new(info));
        assert_eq!(meta_color_space_for(&setup_full_601, &parsed_unspec), 5);

        // H.264: absent VUI falls back to setup; range-only VUI uses VUI range + setup matrix.
        let h264_samples = crate::mp4::read(crate::latency_bench::H264_CLIP)
            .expect("bundled H.264 clip")
            .samples;
        let mut h264_parser = Parser::new();
        let mut h264_info = h264_parser
            .parse_access_unit(Codec::H264, &h264_samples[0])
            .expect("first H.264 AU parses");
        if let Some(h264) = h264_info.params.h264.as_mut() {
            h264.vui = None;
        }
        let parsed_no_vui = Parsed::H264(Box::new(h264_info.clone()));
        assert_eq!(meta_color_range_for(&setup_full_601, &parsed_no_vui), 2);
        assert_eq!(meta_color_space_for(&setup_full_601, &parsed_no_vui), 5);

        if let Some(h264) = h264_info.params.h264.as_mut() {
            h264.vui = Some(crate::native_decode::H264VuiParams {
                aspect_ratio_info_present_flag: false,
                aspect_ratio_idc: 0,
                sar_width: 0,
                sar_height: 0,
                overscan_info_present_flag: false,
                overscan_appropriate_flag: false,
                video_signal_type_present_flag: true,
                video_format: 5,
                video_full_range_flag: false,
                colour_description_present_flag: false,
                colour_primaries: 2,
                transfer_characteristics: 2,
                matrix_coefficients: 2,
                chroma_loc_info_present_flag: false,
                chroma_sample_loc_type_top_field: 0,
                chroma_sample_loc_type_bottom_field: 0,
                timing_info_present_flag: false,
                num_units_in_tick: 0,
                time_scale: 0,
                fixed_frame_rate_flag: false,
                nal_hrd_parameters_present_flag: false,
                vcl_hrd_parameters_present_flag: false,
                low_delay_hrd_flag: false,
                pic_struct_present_flag: false,
                bitstream_restriction_flag: false,
                motion_vectors_over_pic_boundaries_flag: false,
                max_bytes_per_pic_denom: 0,
                max_bits_per_mb_denom: 0,
                log2_max_mv_length_horizontal: 0,
                log2_max_mv_length_vertical: 0,
                max_num_reorder_frames: 0,
                max_dec_frame_buffering: 0,
            });
        }
        let parsed_range_only = Parsed::H264(Box::new(h264_info));
        assert_eq!(meta_color_range_for(&setup_full_601, &parsed_range_only), 1);
        assert_eq!(meta_color_space_for(&setup_full_601, &parsed_range_only), 5);
    }

    #[test]
    fn dmabuf_rung_gate_needs_every_condition() {
        // (native_on, codec, ten_bit, chroma444, packing, refused, presenter_ready, device_found, auto_hardware)
        let base = (
            true,
            Codec::H264,
            false,
            false,
            0u8,
            false,
            true,
            true,
            true,
        );
        let run = |gate: &dyn Fn(bool, Codec, bool, bool, u8, bool, bool, bool, bool) -> bool| {
            gate(
                base.0, base.1, base.2, base.3, base.4, base.5, base.6, base.7, base.8,
            )
        };
        assert!(
            run(&dmabuf_rung_eligible),
            "all conditions met opens the rung"
        );
        assert!(
            dmabuf_rung_eligible(
                base.0,
                Codec::Hevc,
                base.2,
                base.3,
                base.4,
                base.5,
                base.6,
                base.7,
                base.8
            ),
            "HEVC 8-bit opens the rung like H.264"
        );
        assert!(
            !dmabuf_rung_eligible(
                false, base.1, base.2, base.3, base.4, base.5, base.6, base.7, base.8
            ),
            "native decoders off"
        );
        assert!(
            !dmabuf_rung_eligible(
                base.0,
                Codec::Av1,
                base.2,
                base.3,
                base.4,
                base.5,
                base.6,
                base.7,
                base.8
            ),
            "AV1: the V4L2 rung opens H.264/HEVC only"
        );
        assert!(
            !dmabuf_rung_eligible(
                base.0, base.1, true, base.3, base.4, base.5, base.6, base.7, base.8
            ),
            "10-bit: the EGL importer takes NV12 layers only"
        );
        assert!(
            !dmabuf_rung_eligible(
                base.0, base.1, base.2, true, base.4, base.5, base.6, base.7, base.8
            ),
            "4:4:4"
        );
        assert!(
            !dmabuf_rung_eligible(
                base.0, base.1, base.2, base.3, 1, base.5, base.6, base.7, base.8
            ),
            "packed"
        );
        assert!(
            !dmabuf_rung_eligible(
                base.0, base.1, base.2, base.3, base.4, true, base.6, base.7, base.8
            ),
            "refused this stream"
        );
        assert!(
            !dmabuf_rung_eligible(
                base.0, base.1, base.2, base.3, base.4, base.5, false, base.7, base.8
            ),
            "presenter cannot import yet"
        );
        assert!(
            !dmabuf_rung_eligible(
                base.0, base.1, base.2, base.3, base.4, base.5, base.6, false, base.8
            ),
            "no probed decoder node"
        );
        assert!(
            !dmabuf_rung_eligible(
                base.0, base.1, base.2, base.3, base.4, base.5, base.6, base.7, false
            ),
            "a specific hardware decoder was requested: the rung must not override the user's selection"
        );
    }

    #[test]
    fn stall_bound_is_the_shared_one_and_a_half_seconds() {
        assert_eq!(SILENT_STALL_US, 1_500_000);
    }

    #[test]
    fn a_third_loss_within_ten_seconds_is_the_decoders_own() {
        let mut losses = Losses::default();
        assert!(!losses.keep_happening(1_000_000));
        assert!(!losses.keep_happening(2_000_000));
        // By now the first one is forgotten.
        assert!(!losses.keep_happening(11_500_000));
        assert!(losses.keep_happening(11_600_000));
    }

    #[test]
    fn a_late_key_frame_is_no_stall() {
        let check =
            |waiting| check_stall_unless_waiting(waiting, Some(0), SILENT_STALL_US, "test").is_ok();
        assert!(check(true));
        assert!(!check(false));
    }

    #[test]
    fn a_pool_that_stays_full_is_a_stall_after_one_and_a_half_seconds() {
        let shared = Shared::new(std::sync::Arc::new(|| {}), 1);
        let (mut stall, mut said) = (None, false);
        let mut full = |now| record_pipeline_full_drop(&shared, &mut stall, &mut said, now, "test");
        assert_eq!(full(1_000), Ok(DecodeStatus::NeedIdr));
        assert_eq!(full(1_000 + SILENT_STALL_US - 1), Ok(DecodeStatus::NeedIdr));
        assert!(full(1_000 + SILENT_STALL_US).is_err());
        assert_eq!(shared.counters.replaced.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn stall_arming_starts_once_and_never_restarts() {
        assert_eq!(
            arm_stall(None, 100),
            Some(100),
            "first no-output submit arms"
        );
        assert_eq!(
            arm_stall(Some(100), 200),
            Some(100),
            "a running stall keeps its start (the 1.5 s bound is not restarted)"
        );
        assert_eq!(
            arm_stall(None, 300),
            Some(300),
            "after output cleared it, the next no-output submit arms afresh"
        );
        let mut stall = None;
        arm_stall_since(&mut stall, 100);
        assert_eq!(stall, Some(100), "first pictureless submit arms the clock");
        arm_stall_since(&mut stall, 5_000);
        assert_eq!(stall, Some(100), "later submits do not restart it");
        stall = None;
        arm_stall_since(&mut stall, 9_000);
        assert_eq!(
            stall,
            Some(9_000),
            "a decoded picture cleared it; next arms fresh"
        );
    }

    #[test]
    fn stall_clears_on_gpu_confirmation_not_on_submit() {
        let mut applied = 0u64;
        let mut stall = None;
        arm_stall_since(&mut stall, 100);
        let delta = confirmed_delta(applied, 0);
        assert_eq!(delta, 0);
        if delta > 0 {
            stall = None;
        }
        assert_eq!(
            stall,
            Some(100),
            "submit return alone never clears the stall"
        );
        let delta = confirmed_delta(applied, 2);
        assert_eq!(delta, 2, "both confirmations sync into the shared counter");
        applied += delta;
        if delta > 0 {
            stall = None;
        }
        assert_eq!(stall, None, "confirmation clears the stall clock");
        assert_eq!(confirmed_delta(applied, 1), 0, "no underflow on restart");
    }

    #[test]
    fn meta_color_trc_carries_the_parsed_transfer_including_hlg() {
        assert_eq!(
            meta_color_trc(Some(18)),
            18,
            "ARIB STD-B67 (HLG) transfer 18 is carried into the meta, not refused"
        );
        assert_eq!(meta_color_trc(Some(16)), 16, "PQ transfer 16");
        assert_eq!(meta_color_trc(Some(1)), 1, "BT.709 transfer 1");
        assert_eq!(
            meta_color_trc(None),
            0,
            "no colour description reads as unspecified, as before"
        );
        assert_eq!(
            meta_color_trc(Some(0)),
            0,
            "signalled unspecified reads as 0"
        );
    }

    #[test]
    fn pipeline_full_status_maps_retry_outcome() {
        assert_eq!(pipeline_full_status(true), DecodeStatus::Ok);
        assert_eq!(pipeline_full_status(false), DecodeStatus::NeedIdr);
    }

    #[test]
    fn parsed_keyframe_detection_reads_each_codec_shape() {
        let h264 = crate::mp4::read(crate::latency_bench::H264_CLIP)
            .expect("bundled H.264 clip")
            .samples;
        let mut parser = Parser::new();
        let idr = parser
            .parse_access_unit(Codec::H264, &h264[0])
            .expect("first H.264 AU parses");
        assert!(idr.is_idr, "the clip opens on an IDR");
        let parsed = Parsed::H264(Box::new(idr));
        assert!(
            parsed_is_keyframe(&parsed, FrameType::P),
            "parsed IDR counts"
        );
        assert!(
            parsed_is_keyframe(&parsed, FrameType::Idr),
            "host IDR marking counts too"
        );

        let hevc = crate::mp4::read(crate::latency_bench::HEVC_CLIP)
            .expect("bundled HEVC clip")
            .samples;
        let mut hevc_parser = HevcParser::new();
        let idr = hevc_parser
            .parse_access_unit(&hevc[0])
            .expect("first HEVC AU parses");
        assert!(
            parsed_is_keyframe(&Parsed::Hevc(Box::new(idr)), FrameType::P),
            "the HEVC clip opens on an IDR"
        );

        let av1 = crate::mp4::read(crate::latency_bench::AV1_CLIP)
            .expect("bundled AV1 clip")
            .samples;
        let mut av1_parser = Av1Parser::new();
        let key = av1_parser
            .parse_access_unit(&av1[0])
            .expect("first AV1 AU parses");
        assert!(key.frame.is_recovery_point());
        let mut partial = key.clone();
        partial.frame.show_frame = false;
        partial.frame.refresh_frame_flags = 4;
        assert!(!parsed_is_keyframe(
            &Parsed::Av1(Box::new(partial)),
            FrameType::Idr
        ));
        let parsed = Parsed::Av1(Box::new(key));
        assert!(
            parsed_is_keyframe(&parsed, FrameType::P),
            "AV1 KeyFrame counts"
        );
        let inter = av1_parser
            .parse_access_unit(&av1[1])
            .expect("second AV1 AU parses");
        let mut mixed = [Parsed::Av1(Box::new(inter)), parsed];
        assert!(!starts_with_keyframe(&mixed, FrameType::Idr));
        mixed.reverse();
        assert!(starts_with_keyframe(&mixed, FrameType::P));
    }

    #[test]
    fn parsed_centred_chroma_follows_vui_and_av1_sample_locations() {
        // H.264 VUI chroma sample locations: 1 (center), 3 (top), 5 (bottom) are centred;
        // 0 (left), 2 (top-left), 4 (bottom-left) and absent flag are left-sited.
        let h264_samples = crate::mp4::read(crate::latency_bench::H264_CLIP)
            .expect("bundled H.264 clip")
            .samples;
        let mut h264_parser = Parser::new();
        let mut h264_info = h264_parser
            .parse_access_unit(Codec::H264, &h264_samples[0])
            .expect("first H.264 AU parses");
        if let Some(h264) = h264_info.params.h264.as_mut() {
            h264.vui = None;
        }
        assert!(!parsed_centred_chroma(&Parsed::H264(Box::new(
            h264_info.clone()
        ))));
        for (present, loc, expected) in [
            (false, 1u8, false),
            (true, 0, false),
            (true, 1, true),
            (true, 2, false),
            (true, 3, true),
            (true, 4, false),
            (true, 5, true),
        ] {
            if let Some(h264) = h264_info.params.h264.as_mut() {
                h264.vui = Some(crate::native_decode::H264VuiParams {
                    aspect_ratio_info_present_flag: false,
                    aspect_ratio_idc: 0,
                    sar_width: 0,
                    sar_height: 0,
                    overscan_info_present_flag: false,
                    overscan_appropriate_flag: false,
                    video_signal_type_present_flag: false,
                    video_format: 5,
                    video_full_range_flag: false,
                    colour_description_present_flag: false,
                    colour_primaries: 2,
                    transfer_characteristics: 2,
                    matrix_coefficients: 2,
                    chroma_loc_info_present_flag: present,
                    chroma_sample_loc_type_top_field: loc,
                    chroma_sample_loc_type_bottom_field: loc,
                    timing_info_present_flag: false,
                    num_units_in_tick: 0,
                    time_scale: 0,
                    fixed_frame_rate_flag: false,
                    nal_hrd_parameters_present_flag: false,
                    vcl_hrd_parameters_present_flag: false,
                    low_delay_hrd_flag: false,
                    pic_struct_present_flag: false,
                    bitstream_restriction_flag: false,
                    motion_vectors_over_pic_boundaries_flag: false,
                    max_bytes_per_pic_denom: 0,
                    max_bits_per_mb_denom: 0,
                    log2_max_mv_length_horizontal: 0,
                    log2_max_mv_length_vertical: 0,
                    max_num_reorder_frames: 0,
                    max_dec_frame_buffering: 0,
                });
            }
            assert_eq!(
                parsed_centred_chroma(&Parsed::H264(Box::new(h264_info.clone()))),
                expected,
                "H.264 present={present} loc={loc}"
            );
        }

        // HEVC VUI chroma sample locations follow the same H.265 Annex E numbering.
        let hevc_samples = crate::mp4::read(crate::latency_bench::HEVC_CLIP)
            .expect("bundled HEVC clip")
            .samples;
        let mut hevc_parser = HevcParser::new();
        let mut hevc_info = hevc_parser
            .parse_access_unit(&hevc_samples[0])
            .expect("first HEVC AU parses");
        let base_vui = hevc_info.params.vui.clone();
        hevc_info.params.vui = None;
        assert!(!parsed_centred_chroma(&Parsed::Hevc(Box::new(
            hevc_info.clone()
        ))));
        if let Some(mut vui) = base_vui {
            for (present, loc, expected) in [
                (false, 1u32, false),
                (true, 0, false),
                (true, 1, true),
                (true, 2, false),
                (true, 3, true),
                (true, 4, false),
                (true, 5, true),
            ] {
                vui.chroma_loc_info_present_flag = present;
                vui.chroma_sample_loc_type_top_field = loc;
                vui.chroma_sample_loc_type_bottom_field = loc;
                hevc_info.params.vui = Some(vui.clone());
                assert_eq!(
                    parsed_centred_chroma(&Parsed::Hevc(Box::new(hevc_info.clone()))),
                    expected,
                    "HEVC present={present} loc={loc}"
                );
            }
        }

        // AV1 chroma_sample_position (0 unknown, 1 vertical/left, 2 colocated/top-left) is never centred.
        let av1_samples = crate::mp4::read(crate::latency_bench::AV1_CLIP)
            .expect("bundled AV1 clip")
            .samples;
        let mut av1_parser = Av1Parser::new();
        let mut av1_info = av1_parser
            .parse_access_unit(&av1_samples[0])
            .expect("first AV1 AU parses");
        for pos in 0..=2u8 {
            av1_info.params.chroma_sample_position = pos;
            assert!(
                !parsed_centred_chroma(&Parsed::Av1(Box::new(av1_info.clone()))),
                "AV1 chroma_sample_position {pos} is left-sited"
            );
        }
    }

    #[test]
    fn parsed_transfer_characteristics_filters_unspecified_trc_2() {
        let av1_samples = crate::mp4::read(crate::latency_bench::AV1_CLIP)
            .expect("bundled AV1 clip")
            .samples;
        let mut av1_parser = Av1Parser::new();
        let mut av1_info = av1_parser
            .parse_access_unit(&av1_samples[0])
            .expect("first AV1 AU parses");
        av1_info.params.color_description_present_flag = true;
        av1_info.params.transfer_characteristics = 2;
        assert_eq!(
            parsed_transfer_characteristics(&Parsed::Av1(Box::new(av1_info.clone()))),
            None,
            "AVCOL_TRC_UNSPECIFIED (2) must be filtered out like parsed_color_space"
        );
        av1_info.params.transfer_characteristics = 16;
        assert_eq!(
            parsed_transfer_characteristics(&Parsed::Av1(Box::new(av1_info.clone()))),
            Some(16)
        );

        let hevc_samples = crate::mp4::read(crate::latency_bench::HEVC_CLIP)
            .expect("bundled HEVC clip")
            .samples;
        let mut hevc_parser = HevcParser::new();
        let mut hevc_info = hevc_parser
            .parse_access_unit(&hevc_samples[0])
            .expect("first HEVC AU parses");
        if let Some(mut vui) = hevc_info.params.vui.clone() {
            vui.colour_description_present_flag = true;
            vui.transfer_characteristics = 2;
            hevc_info.params.vui = Some(vui.clone());
            assert_eq!(
                parsed_transfer_characteristics(&Parsed::Hevc(Box::new(hevc_info.clone()))),
                None
            );
            vui.transfer_characteristics = 18;
            hevc_info.params.vui = Some(vui);
            assert_eq!(
                parsed_transfer_characteristics(&Parsed::Hevc(Box::new(hevc_info))),
                Some(18)
            );
        }
    }
}
