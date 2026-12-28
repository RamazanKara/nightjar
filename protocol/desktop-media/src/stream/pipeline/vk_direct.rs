//! Native Vulkan Video (H.264/HEVC/AV1) pipeline driver (only when native decoders are
//! enabled — the `native_decoding` setting, with `NIGHTJAR_NATIVE_DECODER` overriding):
//! the counterpart of `macos_vt_direct` — access units go through Phase 1's
//! parser into the Phase 2 `vk_decode`/`vk_decode_hevc`/`vk_decode_av1` session (fully
//! async submits: `decode_picture` acknowledges, the lease's timeline value is
//! the presenter's wait), and each submitted picture is queued as
//! [`Picture::VkVideo`] with its output lease. The session opens lazily on the first
//! parseable access unit (the SPS/PPS it needs live there, as the VT session's do), and
//! every failure — parse, open, decode, stall — is an `Err` the caller turns into the
//! sticky FFmpeg fallback, never a silent decoder switch. The one failure that does
//! not fall back is a parameter-set change (an SPS/PPS/VPS fingerprint or AV1
//! sequence refusal) on a keyframe access unit: the session and parser state are
//! dropped and rebuilt fresh, and the same access unit is retried exactly once on
//! the new session (see `submit_frame`); a retry failure, or a parameter change on
//! a non-keyframe, keeps the sticky fallback.
//!
//! The rung opens only when the presenter can sample the session's images: the session
//! decodes on the SDL renderer's own Vulkan device (the GPU device the pipeline was
//! built with, `Session::open_on_device`), and the presenter samples its leased output
//! images in place on that device (`Planes::sample_vk_image`). That presenter path
//! exists on Linux (the GPU renderer with the patched SDL's shared Vulkan device);
//! elsewhere [`presenter_wired`] stays false, the rung refuses visibly at setup, and no
//! GPU decode runs.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use nightjar_core::session::{self, DecodeStatus, VideoSetup};
use nightjar_core::video::Frame;
#[cfg(target_os = "linux")]
use sdl3_sys::everything::*;

use super::chip_time::ChipClock;
use super::native_common::{
    AllCodecParsers, Losses, ParseErrorCtx, Parsed, arm_stall_since, check_stall_unless_waiting,
    finish_rebuild, frame_pts, handle_parse_error, meta_color_range_for, meta_color_space_for,
    meta_color_trc, native_codec_of, parsed_centred_chroma, parsed_display_size,
    parsed_is_keyframe, parsed_sei, parsed_transfer_characteristics, record_decode_window,
    record_pipeline_full_drop, resolve_picture_geometry, starts_with_keyframe,
    sync_confirmed_decoded,
};
use super::{Decoded, Shared};
use crate::media::{Picture, VkMeta};
use crate::native_decode::Codec;
use crate::native_decode::vk_decode::{
    DecodedPicture, Session as H264Session, SharedDevice, VkDecodeError,
};
use crate::native_decode::vk_decode_av1::{Session as Av1Session, VkAv1DecodeError};
use crate::native_decode::vk_decode_hevc::{Session as HevcSession, VkHevcDecodeError};
#[cfg(target_os = "linux")]
use crate::stream::pyrowave_sdk::zero_copy::{self, SdlVulkan};

const LABEL: &str = "native Vulkan video";

/// Whether the presenter can sample native Vulkan pictures: the decode session opens on
/// the renderer's Vulkan device ([`Session::open_on_device`] on the pipeline's GPU
/// device) and the presenter samples its leased images in place on that device
/// (`Planes::sample_vk_image`). Both halves exist only on Linux — the sampling entry is
/// in the Linux-only presenter module, and the GPU renderer's shared Vulkan device is
/// the Linux Vulkan-video path — so the rung stays refused, visibly, everywhere else.
pub(super) fn presenter_wired() -> bool {
    cfg!(target_os = "linux")
}

/// The renderer's Vulkan device (`gpu`, the SDL GPU device the pipeline was built with)
/// as a [`SharedDevice`] for [`Session::open_on_device`]: refused, naming why, when the
/// renderer is not the GPU renderer, when its device was not made with the video
/// features or the video decode extensions, or when SDL does not share its device.
/// `held` pictures may be waiting or on the screen at once.
///
/// # Safety
/// `gpu` must be a live SDL GPU device that outlives the session made from it (the
/// renderer keeps its device alive while streams run on the decoder thread).
#[cfg(target_os = "linux")]
pub(in crate::stream) unsafe fn shared_device(
    gpu: *mut c_void,
    codec: Codec,
    held: u32,
) -> Result<SharedDevice, String> {
    // SAFETY: Caller guarantees `gpu` is the renderer's live SDL GPU device.
    unsafe {
        let sdl = SdlVulkan::of_device(gpu.cast::<SDL_GPUDevice>())?;
        sdl.require(zero_copy::Features::video())?;
        // The extensions the device was actually made with (marked at renderer creation),
        // as `device_context` checks them for FFmpeg's Vulkan video: the three the
        // session submits with must be among them, or its entry points do not exist.
        let props = SDL_GetGPUDeviceProperties(gpu.cast::<SDL_GPUDevice>());
        let made_with = crate::vulkan_video::Extensions(SDL_GetNumberProperty(
            props,
            crate::vulkan_video::EXTENSIONS_PROPERTY.as_ptr(),
            0,
        ) as u32)
        .usable();
        let (codec_extension, codec_label): (&std::ffi::CStr, &str) = match codec {
            Codec::H264 => (c"VK_KHR_video_decode_h264", "VK_KHR_video_decode_h264"),
            Codec::Hevc => (c"VK_KHR_video_decode_h265", "VK_KHR_video_decode_h265"),
            Codec::Av1 => (c"VK_KHR_video_decode_av1", "VK_KHR_video_decode_av1"),
        };
        let needed = crate::vulkan_video::Extensions::among([
            c"VK_KHR_video_queue",
            c"VK_KHR_video_decode_queue",
            codec_extension,
        ]);
        if made_with.and(needed) != needed {
            return Err(format!(
                "the renderer's Vulkan device was created without the Vulkan video decode \
                 extensions (VK_KHR_video_queue, VK_KHR_video_decode_queue, {codec_label})"
            ));
        }
        let decode_families = SDL_GetNumberProperty(
            props,
            c"SDL.gpu.device.vulkan.video_decode_queue_families".as_ptr(),
            0,
        ) as u32;
        // SDL deliberately excludes its graphics queue family (`sdl.family`) from
        // `video_decode_queue_families` because that family already has a created queue. The
        // union of `decode_families` and `1 << sdl.family` is the exact set of queue families
        // created on SDL's `VkDevice` (`VUID-vkGetDeviceQueue-queueFamilyIndex-00384`).
        let enabled_families = decode_families | 1u32.checked_shl(sdl.family).unwrap_or(0);
        let codec_op = match codec {
            Codec::H264 => ash::vk::VideoCodecOperationFlagsKHR::DECODE_H264,
            Codec::Hevc => ash::vk::VideoCodecOperationFlagsKHR::DECODE_H265,
            Codec::Av1 => ash::vk::VideoCodecOperationFlagsKHR::DECODE_AV1,
        };
        let get_instance_proc_addr = zero_copy::get_instance_proc_addr()?;
        let instance = ash::Instance::load(
            &ash::StaticFn {
                get_instance_proc_addr,
            },
            sdl.instance,
        );
        let Some(video_family) = crate::native_decode::vk_decode::pick_enabled_decode_family(
            &instance,
            sdl.physical_device,
            codec_op,
            enabled_families,
        ) else {
            return Err(format!(
                "no enabled queue family on SDL's Vulkan device supports {codec_label}"
            ));
        };
        let video_queue_family = Some(video_family);
        let device = ash::Device::load(instance.fp_v1_0(), sdl.device);
        Ok(SharedDevice {
            instance,
            device,
            physical_device: sdl.physical_device,
            video_queue_family,
            // SDL created its own graphics/present queue on `sdl.family`; passing it
            // avoids `copy_queue_family` picking a transfer-only family SDL never enabled
            // (`VUID-vkGetDeviceQueue-queueFamilyIndex-00384`).
            copy_queue_family: Some(sdl.family),
            queue_lock: sdl.lock.cast(),
            held,
            get_instance_proc_addr,
        })
    }
}

/// Non-Linux: no shared-device presenter exists (see [`presenter_wired`]), so the rung
/// refuses visibly instead of opening an owned-device session nobody can sample.
#[cfg(not(target_os = "linux"))]
unsafe fn shared_device(
    _gpu: *mut c_void,
    _codec: Codec,
    _held: u32,
) -> Result<SharedDevice, String> {
    Err("native Vulkan device sharing is Linux-only (presenter not wired here)".into())
}

/// The native rung's pure gate: native decoders on (the shared resolver's verdict:
/// the `native_decoding` setting, overridden by `NIGHTJAR_NATIVE_DECODER`), a capable
/// codec (H.264, HEVC or AV1,
/// at 8 or 10 bits — the presenter samples the two-plane image of the
/// session's chosen depth and chroma, `native_vk_sampleable`, and the
/// session's probe refuses visibly when the driver does not offer that
/// format, so depth alone no longer excludes a codec), unpacked, not refused
/// this stream, and a presenter that can sample the session's output.
/// 4:4:4 is eligible unpacked (`chroma_packing == 0`) for HEVC/AV1 only: the
/// Vulkan 4:4:4 formats are planar two-plane, while packed 4:4:4
/// (`chroma_packing != 0`, the D3D12VA AYUV/Y410 route) and H.264 4:4:4 stay
/// refused here. `ten_bit` stays a parameter (the call site's negotiated
/// depth) but no longer gates: both depths are eligible for every codec here.
#[allow(clippy::too_many_arguments)]
pub(super) fn rung_eligible(
    native_on: bool,
    codec: Codec,
    _ten_bit: bool,
    chroma444: bool,
    chroma_packing: u8,
    refused: bool,
    presenter_ready: bool,
) -> bool {
    native_on
        && matches!(codec, Codec::H264 | Codec::Hevc | Codec::Av1)
        && (!chroma444 || matches!(codec, Codec::Hevc | Codec::Av1))
        && chroma_packing == 0
        && !refused
        && presenter_ready
}

/// The open native session for the stream's codec: H.264 decodes through
/// `vk_decode`, HEVC through `vk_decode_hevc`, AV1 through `vk_decode_av1`;
/// all hand out the same lease/picture types. Every variant is boxed: the
/// session types are multi-kilobyte (`HevcSession` alone is 5 KiB+), a session
/// opens once per stream, and `Option<NativeSession>` in `VkDirect` should not
/// carry the largest codec's stack footprint for its whole lifetime.
enum NativeSession {
    H264(Box<H264Session>),
    Hevc(Box<HevcSession>),
    Av1(Box<Av1Session>),
}

/// Failure classification returned by [`VkDirect::submit_frame`]: normal failures fall back to
/// FFmpeg stickily, while confirmed Vulkan `VK_ERROR_DEVICE_LOST` on the shared render device
/// stops decoding and propagates `Notice::RenderDeviceLost` so the launcher recovers the renderer
/// instead of retrying FFmpeg on a dead device.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum VkDirectError {
    Fallback(String),
    DeviceLost(String),
}

impl NativeSession {
    /// Non-blocking GPU-confirmation poll (see each session's
    /// `confirmed_decoded`): how many decodes' fences have signalled.
    fn poll_confirmed(&mut self) -> Result<u64, VkDirectError> {
        match self {
            NativeSession::H264(session) => session.confirmed_decoded().map_err(|error| {
                if matches!(
                    error,
                    VkDecodeError::Vulkan(ash::vk::Result::ERROR_DEVICE_LOST)
                ) {
                    VkDirectError::DeviceLost(format!("native Vulkan video decode failed: {error}"))
                } else {
                    VkDirectError::Fallback(format!("native Vulkan video decode failed: {error}"))
                }
            }),
            NativeSession::Hevc(session) => session.confirmed_decoded().map_err(|error| {
                if matches!(
                    error,
                    VkHevcDecodeError::Vulkan(ash::vk::Result::ERROR_DEVICE_LOST)
                ) {
                    VkDirectError::DeviceLost(format!("native Vulkan HEVC decode failed: {error}"))
                } else {
                    VkDirectError::Fallback(format!("native Vulkan HEVC decode failed: {error}"))
                }
            }),
            NativeSession::Av1(session) => session.confirmed_decoded().map_err(|error| {
                if matches!(
                    error,
                    VkAv1DecodeError::Vulkan(ash::vk::Result::ERROR_DEVICE_LOST)
                ) {
                    VkDirectError::DeviceLost(format!("native Vulkan AV1 decode failed: {error}"))
                } else {
                    VkDirectError::Fallback(format!("native Vulkan AV1 decode failed: {error}"))
                }
            }),
        }
    }
}

/// A decode attempt's failure, normalized across the codec sessions so the
/// submit tail (counted drop on a full ring, sticky fallback otherwise) is one path.
#[derive(Debug)]
enum DecodeFail {
    /// Every output image stayed leased: drop this AU (counted), request an IDR,
    /// and skip non-keyframes until one arrives.
    Full,
    /// The session refused because the parameter identity changed under it
    /// (see the `*_rebuild_kind` classifiers): on a keyframe the submit retries
    /// this AU once on a rebuilt session, otherwise it is the sticky fallback.
    ParameterChange(String),
    /// The picture does not fit the pictures held: a reference is missing (`lost`), which asks
    /// for a key frame, or there is no slot for it (`DpbExhausted`, `ReferenceEvicted`), which
    /// is fatal. On a keyframe either takes one session rebuild.
    StaleDpb {
        why: String,
        lost: bool,
    },
    /// Shared Vulkan render device returned `VK_ERROR_DEVICE_LOST`.
    DeviceLost(String),
    Fatal(String),
}

fn hevc_shape_supported(params: &crate::native_decode::HevcParams) -> bool {
    matches!(params.chroma_format_idc, 1 | 3)
        && !params.separate_colour_plane_flag
        && matches!(
            (params.bit_depth_luma_minus8, params.bit_depth_chroma_minus8),
            (0, 0) | (2, 2)
        )
}

fn retry_while_full<T, FEvict, FRetry>(
    initial: Result<T, DecodeFail>,
    mut evict: FEvict,
    mut retry: FRetry,
) -> Result<T, DecodeFail>
where
    FEvict: FnMut() -> bool,
    FRetry: FnMut() -> Result<T, DecodeFail>,
{
    let mut result = initial;
    while matches!(result, Err(DecodeFail::Full)) && evict() {
        result = retry();
    }
    result
}

fn decode_vk_picture(
    session: &mut NativeSession,
    au: &[u8],
    parsed: &Parsed,
) -> Result<Option<DecodedPicture>, DecodeFail> {
    match (session, parsed) {
        (NativeSession::H264(session), Parsed::H264(info)) => session
            .decode_picture(au, info)
            .map_err(|error| match error {
                VkDecodeError::PipelineFull => DecodeFail::Full,
                error if h264_rebuild_kind(&error) == super::RebuildKind::ParameterChange => {
                    DecodeFail::ParameterChange(format!(
                        "native Vulkan video decode failed: {error}"
                    ))
                }
                error @ VkDecodeError::ReferenceEvicted => DecodeFail::StaleDpb {
                    why: format!("native Vulkan video decode failed: {error}"),
                    lost: false,
                },
                error @ VkDecodeError::Vulkan(ash::vk::Result::ERROR_DEVICE_LOST) => {
                    DecodeFail::DeviceLost(format!("native Vulkan video decode failed: {error}"))
                }
                other => DecodeFail::Fatal(format!("native Vulkan video decode failed: {other}")),
            })
            .map(Some),
        (NativeSession::Hevc(session), Parsed::Hevc(info)) => {
            hevc_attempt(session.decode_picture(au, info))
        }
        (NativeSession::Av1(session), Parsed::Av1(info)) => session
            .decode_picture(au, info)
            .map_err(|error| match error {
                VkAv1DecodeError::PipelineFull => DecodeFail::Full,
                error if av1_rebuild_kind(&error) == super::RebuildKind::ParameterChange => {
                    DecodeFail::ParameterChange(format!("native Vulkan AV1 decode failed: {error}"))
                }
                error @ VkAv1DecodeError::MissingReference => DecodeFail::StaleDpb {
                    why: format!("native Vulkan AV1 decode failed: {error}"),
                    lost: true,
                },
                error @ VkAv1DecodeError::Vulkan(ash::vk::Result::ERROR_DEVICE_LOST) => {
                    DecodeFail::DeviceLost(format!("native Vulkan AV1 decode failed: {error}"))
                }
                other => DecodeFail::Fatal(format!("native Vulkan AV1 decode failed: {other}")),
            })
            .map(Some),
        _ => Err(DecodeFail::Fatal(
            "native Vulkan parsed codec mismatch".to_owned(),
        )),
    }
}

/// Whether an H.264 session refusal is the parameter-set identity check in
/// `vk_decode::Session::decode_picture` (new SPS/PPS ids, or new contents under
/// the same ids): the session raises it as the typed
/// [`VkDecodeError::ParameterChange`], as opposed to any other `BadParams` it
/// raises on this picture's own derivations.
fn h264_rebuild_kind(error: &VkDecodeError) -> super::RebuildKind {
    match error {
        VkDecodeError::ParameterChange(_) => super::RebuildKind::ParameterChange,
        _ => super::RebuildKind::Other,
    }
}

/// Whether an HEVC session refusal is the fingerprint check in
/// `vk_decode_hevc::Session::decode_picture` (any VPS/PPS/SPS field the session
/// was built from differs): the session raises it as the typed
/// [`VkHevcDecodeError::ParameterChange`].
fn hevc_rebuild_kind(error: &VkHevcDecodeError) -> super::RebuildKind {
    match error {
        VkHevcDecodeError::ParameterChange(_) => super::RebuildKind::ParameterChange,
        _ => super::RebuildKind::Other,
    }
}

/// Whether an AV1 session refusal is the sequence-identity check in
/// `vk_decode_av1::Session::decode_picture` (`info.params != seq_params`):
/// the session raises it as the typed [`VkAv1DecodeError::ParameterChange`],
/// as opposed to the picture derivations AV1 refuses (`BadParams` on fields).
fn av1_rebuild_kind(error: &VkAv1DecodeError) -> super::RebuildKind {
    match error {
        VkAv1DecodeError::ParameterChange(_) => super::RebuildKind::ParameterChange,
        _ => super::RebuildKind::Other,
    }
}

/// Whether a decoded picture is presented: AV1 hidden frames (`show_frame`
/// clear, not show-existing) decode as references but are never queued —
/// their show-existing presentation arrives as its own picture. Every other
/// codec's `Some` picture is shown, as is an AV1 coded `show_frame` frame or
/// a show-existing copy.
fn parsed_picture_is_shown(parsed: &Parsed) -> bool {
    match parsed {
        Parsed::Av1(info) => info.frame.show_existing_frame || info.frame.show_frame,
        _ => true,
    }
}

/// Maps an HEVC session result onto the shared submit tail: `Ok(None)` is a
/// decoded-but-not-for-output reference picture (counted decoded by the
/// caller, never queued), `PipelineFull` is the counted drop, a fingerprint
/// refusal is the parameter-change retry, anything else is the sticky
/// fallback. Pure over the payload type so the mapping is unit-testable
/// without a live session.
fn hevc_attempt<T>(result: Result<Option<T>, VkHevcDecodeError>) -> Result<Option<T>, DecodeFail> {
    match result {
        Ok(picture) => Ok(picture),
        Err(VkHevcDecodeError::PipelineFull) => Err(DecodeFail::Full),
        Err(error) if hevc_rebuild_kind(&error) == super::RebuildKind::ParameterChange => Err(
            DecodeFail::ParameterChange(format!("native Vulkan HEVC decode failed: {error}")),
        ),
        Err(error @ (VkHevcDecodeError::MissingReference(_) | VkHevcDecodeError::DpbExhausted)) => {
            Err(DecodeFail::StaleDpb {
                why: format!("native Vulkan video decode failed: {error}"),
                lost: matches!(error, VkHevcDecodeError::MissingReference(_)),
            })
        }
        Err(error @ VkHevcDecodeError::Vulkan(ash::vk::Result::ERROR_DEVICE_LOST)) => Err(
            DecodeFail::DeviceLost(format!("native Vulkan HEVC decode failed: {error}")),
        ),
        Err(other) => Err(DecodeFail::Fatal(format!(
            "native Vulkan video decode failed: {other}"
        ))),
    }
}

/// Live native Vulkan Video decoder state owned by [`super::Decoder`]. The first access
/// unit that parses opens the session; until then non-IDR pictures are dropped asking for
/// a key frame, as the VT driver's session-less state does.
pub(super) struct VkDirect {
    setup: VideoSetup,
    shared: Arc<Shared>,
    /// The renderer's SDL GPU device to decode on (the pipeline's `Hardware` device),
    /// as a raw address so this state stays `Send` like the decoder it rides on; 0 when
    /// the renderer has none, which refuses the rung at the first frame.
    gpu: usize,
    /// Pictures that may wait for the presenter (`ffmpeg::pool_waiting`).
    waiting: usize,
    codec: Codec,
    parsers: AllCodecParsers,
    session: Option<NativeSession>,
    /// This session's confirmed-decode count already synced into
    /// `shared.counters.decoded` (stall accounting keys off GPU confirmation,
    /// never submit returns, under async submission).
    applied_confirmed: u64,
    stall_since_us: Option<u64>,
    said_full: bool,
    /// An unrecoverable `PipelineFull` dropped a frame, leaving the DPB behind
    /// the stream: non-keyframes are skipped requesting an IDR until a keyframe
    /// recovers cleanly without latching sticky FFmpeg fallback.
    awaiting_idr: bool,
    losses: Losses,
    /// In-rung session rebuilds this stream (parameter change on a keyframe):
    /// counted for the log line, deliberately uncapped — see
    /// `pipeline::rebuild_decision`.
    rebuilds: u64,
    /// Waits for the chip to end the pictures.
    chip: ChipClock,
    /// Reusable per-access-unit picture-shape validation scratch.
    shapes: Vec<(u32, u32, bool, bool)>,
}

impl VkDirect {
    pub(super) fn new(
        setup: VideoSetup,
        shared: Arc<Shared>,
        gpu: *mut c_void,
        waiting: usize,
    ) -> Self {
        let codec = native_codec_of(&setup);
        Self {
            setup,
            shared,
            gpu: gpu as usize,
            waiting,
            codec,
            parsers: AllCodecParsers::new(),
            session: None,
            applied_confirmed: 0,
            stall_since_us: None,
            said_full: false,
            awaiting_idr: false,
            losses: Losses::default(),
            rebuilds: 0,
            chip: ChipClock::default(),
            shapes: Vec::with_capacity(4),
        }
    }

    /// Drops the session and the active codec's parser state for an in-rung
    /// rebuild: the next parse of the same (keyframe) access unit re-seeds the
    /// parser from the parameter sets it carries, and the session reopens
    /// lazily on that AU. The stall clock restarts with the new session (the
    /// session-open arm in `submit_frame`), the confirmed-count sync restarts
    /// at the new session's zero, and the shared counters keep running — the
    /// stream was never refused, so no `vk_refused` state is touched here.
    fn reset_for_rebuild(&mut self) {
        self.session = None;
        self.parsers.reset(self.codec);
        self.applied_confirmed = 0;
        self.awaiting_idr = false;
        finish_rebuild(
            &mut self.stall_since_us,
            &mut self.said_full,
            &mut self.rebuilds,
        );
    }

    /// Submits one access unit. `Err(VkDirectError::Fallback(reason))` falls back to FFmpeg
    /// stickily; `Err(VkDirectError::DeviceLost(reason))` propagates `Notice::RenderDeviceLost`
    /// without retrying FFmpeg on a lost renderer; a picture whose output ring is fully leased is
    /// counted replaced and dropped (`Ok`), mirroring the queue it came from.
    pub(super) fn submit_frame(&mut self, frame: &Frame) -> Result<DecodeStatus, VkDirectError> {
        let now_us = session::now_us();
        // Stall accounting keys off GPU-confirmed decodes, never submit
        // returns: sync this session's confirmed count into the shared
        // `decoded` counter first (a confirmation clears the stall clock; a
        // submit that merely queued does not).
        if let Some(session) = self.session.as_mut() {
            let confirmed = match session.poll_confirmed() {
                Ok(confirmed) => confirmed,
                Err(err) => {
                    self.shared
                        .counters
                        .decode_errors
                        .fetch_add(1, Ordering::Relaxed);
                    return Err(err);
                }
            };
            sync_confirmed_decoded(
                &mut self.applied_confirmed,
                confirmed,
                &self.shared,
                &mut self.stall_since_us,
            );
        }
        let waiting = self.awaiting_idr || self.session.is_none();
        check_stall_unless_waiting(waiting, self.stall_since_us, now_us, LABEL)
            .map_err(VkDirectError::Fallback)?;

        let started = session::now_us();
        // Parse -> open -> decode, retried exactly once after an in-rung rebuild
        // (`rebuilt`): a parameter-set change on a keyframe drops the session and
        // parser state and re-runs this body on the same access unit, whose
        // parameter sets re-seed the fresh parser and open the fresh session.
        // Every other outcome leaves this loop exactly as before.
        let mut rebuilt = false;
        // An AV1 access unit may carry several pictures (hidden reference
        // frames plus show-existing presentations, in decode order): AV1
        // parses to a picture list and every picture is decoded in turn
        // below, queueing only the shown ones. H.264/HEVC carry one picture
        // per access unit, as before.
        'attempt: loop {
            let pictures = match self.parsers.parse_access_unit(self.codec, frame.data()) {
                Ok(pictures) => pictures,
                Err(error) => {
                    return handle_parse_error(
                        &self.shared,
                        ParseErrorCtx {
                            waiting_for_idr: waiting,
                            rebuilt,
                            frame_type: frame.frame_type,
                            backend_label: "native Vulkan",
                            codec: self.codec,
                        },
                        error,
                    )
                    .map_err(VkDirectError::Fallback);
                }
            };
            if self.awaiting_idr && !starts_with_keyframe(&pictures, frame.frame_type) {
                return Ok(DecodeStatus::NeedIdr);
            }
            // 8- or 10-bit 4:2:0 (all codecs) or 4:4:4 (HEVC `chroma_format_idc`
            // 3, AV1 profile 1 with no subsampling) at one depth: the presenter
            // samples the two-plane image of the picture's depth and chroma
            // (`Planes::sample_vk_image` validates format against the planes),
            // and each session's probe refuses visibly when the driver does not
            // offer that format. Other depths and chroma (4:2:2, mono) are
            // refused here, visibly, and never silently copied through another
            // path. Every picture's shape is validated before any of them is
            // decoded, so a refused shape cannot leave an earlier picture of
            // the same AU already queued.
            // (`display_*, ten_bit` below are per-picture.)
            self.shapes.clear();
            for shape_parsed in &pictures {
                let (display_w, display_h) = parsed_display_size(shape_parsed);
                let (supported_shape, ten_bit) = match shape_parsed {
                    Parsed::H264(info) => (
                        info.params.chroma_format_idc == 1
                            && matches!(
                                (info.params.bit_depth_luma, info.params.bit_depth_chroma),
                                (8, 8) | (10, 10)
                            ),
                        info.params.bit_depth_luma == 10,
                    ),
                    Parsed::Hevc(info) => (
                        hevc_shape_supported(&info.params),
                        info.params.bit_depth_luma_minus8 == 2,
                    ),
                    Parsed::Av1(info) => (
                        matches!(info.params.bit_depth, 8 | 10)
                            && !info.params.mono_chrome
                            && ((info.params.chroma_subsampling_x
                                && info.params.chroma_subsampling_y)
                                || (info.params.seq_profile == 1
                                    && !info.params.chroma_subsampling_x
                                    && !info.params.chroma_subsampling_y)),
                        info.params.bit_depth == 10,
                    ),
                };
                if !supported_shape {
                    self.shared
                        .counters
                        .decode_errors
                        .fetch_add(1, Ordering::Relaxed);
                    return Err(VkDirectError::Fallback(match self.codec {
                        Codec::Hevc => "native Vulkan HEVC only decodes 8- or 10-bit \
                         4:2:0/4:4:4 (other depths and chroma are refused here, not copied)"
                            .to_owned(),
                        Codec::Av1 => "native Vulkan AV1 only decodes 8- or 10-bit \
                         4:2:0/4:4:4 (other depths and chroma are refused here, not copied)"
                            .to_owned(),
                        _ => "native Vulkan video only decodes 8- or 10-bit 4:2:0 H.264".to_owned(),
                    }));
                }
                self.shapes
                    .push((display_w, display_h, supported_shape, ten_bit));
            }
            // Whether any picture of this AU was already submitted in this
            // attempt: a parameter-change rebuild below re-parses and
            // re-decodes the whole AU, so it is only sound before the first
            // submit (see the `ParameterChange` arm).
            let mut submitted_any = false;
            // The end of the last picture of the AU is the AU's.
            let mut last_end = None;
            for (index, parsed) in pictures.iter().enumerate() {
                let (display_w, display_h, _supported_shape, ten_bit) = self.shapes[index];
                let sei = parsed_sei(parsed);
                // The picture's parsed transfer rides its `VkMeta`
                // (`meta_color_trc`): 18 for HLG, which the presenter routes
                // to its HLG plane-shader draw — accepted on every access
                // unit, including a mid-stream switch after the session
                // opened, never refused here.
                let transfer = parsed_transfer_characteristics(parsed);

                if self.session.is_none() {
                    // Sized for this stream's access units (the packed slices of one AU), clamped
                    // so a small stream does not allocate the verification path's 8 MiB blindly.
                    let capacity = (frame.data().len() * 2).clamp(1 << 20, 64 << 20);
                    // The session decodes on the renderer's own Vulkan device, so the presenter
                    // can sample its pictures there; without that device there is nothing to
                    // present on, and the rung refuses visibly (sticky FFmpeg fallback).
                    if self.gpu == 0 {
                        return Err(VkDirectError::Fallback(
                            "native Vulkan video needs the GPU renderer's Vulkan device, which this \
                             renderer does not have"
                                .into(),
                        ));
                    }
                    // SAFETY: `gpu` is the renderer's live SDL GPU device, kept alive by the
                    // renderer for the stream's life (see `shared_device`).
                    let held = crate::media::pool_extra(self.waiting) as u32;
                    let shared =
                        unsafe { shared_device(self.gpu as *mut c_void, self.codec, held) }
                            .map_err(|error| {
                                VkDirectError::Fallback(format!(
                                    "native Vulkan video session refused: {error}"
                                ))
                            })?;
                    let session = match (&self.codec, parsed) {
                        (Codec::H264, Parsed::H264(info)) => {
                            let session = H264Session::open_on_device(
                                &info.params,
                                capacity,
                                shared,
                            )
                            .map_err(|error| {
                                if matches!(
                                    error,
                                    VkDecodeError::Vulkan(ash::vk::Result::ERROR_DEVICE_LOST)
                                ) {
                                    VkDirectError::DeviceLost(format!(
                                        "native Vulkan video session lost the device: {error}"
                                    ))
                                } else {
                                    VkDirectError::Fallback(format!(
                                        "native Vulkan video session refused: {error}"
                                    ))
                                }
                            })?;
                            eprintln!(
                                "nightjar: video decoder h264 native vulkan (direct, {})",
                                session.mode()
                            );
                            NativeSession::H264(Box::new(session))
                        }
                        (Codec::Hevc, Parsed::Hevc(info)) => {
                            let session = HevcSession::open_on_device(
                                &info.params,
                                capacity,
                                shared,
                            )
                            .map_err(|error| {
                                if matches!(
                                    error,
                                    VkHevcDecodeError::Vulkan(ash::vk::Result::ERROR_DEVICE_LOST)
                                ) {
                                    VkDirectError::DeviceLost(format!(
                                        "native Vulkan HEVC session lost the device: {error}"
                                    ))
                                } else {
                                    VkDirectError::Fallback(format!(
                                        "native Vulkan video session refused: {error}"
                                    ))
                                }
                            })?;
                            eprintln!(
                                "nightjar: video decoder hevc native vulkan (direct, {})",
                                session.mode()
                            );
                            NativeSession::Hevc(Box::new(session))
                        }
                        (Codec::Av1, Parsed::Av1(info)) => {
                            let session =
                                Av1Session::open_on_device(&info.params, capacity, shared)
                                    .map_err(|error| {
                                        if matches!(
                                            error,
                                            VkAv1DecodeError::Vulkan(
                                                ash::vk::Result::ERROR_DEVICE_LOST
                                            )
                                        ) {
                                            VkDirectError::DeviceLost(format!(
                                                "native Vulkan AV1 session lost the device: {error}"
                                            ))
                                        } else {
                                            VkDirectError::Fallback(format!(
                                                "native Vulkan video session refused: {error}"
                                            ))
                                        }
                                    })?;
                            eprintln!(
                                "nightjar: video decoder av1 native vulkan (direct, {})",
                                session.mode()
                            );
                            NativeSession::Av1(Box::new(session))
                        }
                        _ => {
                            return Err(VkDirectError::Fallback(
                                "native Vulkan parsed codec mismatch".to_owned(),
                            ));
                        }
                    };
                    arm_stall_since(&mut self.stall_since_us, started);
                    self.session = Some(session);
                }

                // `Ok(None)` is HEVC-only: decoded as a reference, marked
                // not-for-output by the bitstream (see the `Ok(None)` arm below).
                let shared = &self.shared;
                let session = self.session.as_mut().expect("opened above");
                let initial = decode_vk_picture(session, frame.data(), parsed);
                let attempted = retry_while_full(
                    initial,
                    || shared.evict_oldest(),
                    || decode_vk_picture(session, frame.data(), parsed),
                );
                match attempted {
                    Ok(Some(decoded)) => {
                        submitted_any = true;
                        last_end = decoded.lease.finish();
                        if parsed_picture_is_shown(parsed) {
                            // Queue this shown picture now (a multi-picture AU
                            // may queue several, each with its own shape/meta);
                            // hidden AV1 frames fall through and their lease
                            // drops at the end of the iteration, returning the
                            // output slot while the DPB keeps the picture.
                            // `decoded` + stall-clear stay at the entry poll's
                            // GPU confirmation (above); presented-picture
                            // accounting (decode window, queueing) stays at
                            // submit, as the presenter waits the lease timeline
                            // itself.
                            let ready = session::now_us();
                            record_decode_window(
                                &self.shared,
                                frame.enqueue_time_us,
                                started,
                                ready,
                            );

                            let setup = self.setup;
                            let pts = frame_pts(frame.number, frame.rtp_timestamp);
                            // The presenter samples the whole image and crops the picture out.
                            let (coded_w, coded_h) = decoded.lease.extent();
                            let (width, height, coded_width, coded_height, visible) =
                                resolve_picture_geometry(
                                    setup, display_w, display_h, coded_w, coded_h,
                                );
                            let meta = VkMeta {
                                width,
                                height,
                                coded_width,
                                coded_height,
                                format: decoded.lease.format(),
                                ten_bit,
                                pts,
                                color_space: meta_color_space_for(&setup, parsed),
                                color_range: meta_color_range_for(&setup, parsed),
                                color_trc: meta_color_trc(transfer),
                                centred_chroma: parsed_centred_chroma(parsed),
                                hdr10_plus_peak: sei.hdr10_plus_peak,
                                dolby_vision: sei.dolby_vision,
                                session_generation: decoded.lease.generation(),
                            };
                            let decoded = Decoded {
                                picture: Picture::VkVideo {
                                    lease: decoded.lease,
                                    meta,
                                },
                                setup,
                                rtp: frame.rtp_timestamp,
                                number: frame.number,
                                receive_us: frame.receive_time_us,
                                enqueue_us: frame.enqueue_time_us,
                                input_us: started,
                                ready_us: ready,
                                host_latency: frame.host_processing_latency,
                                capture_start_host_us: frame.capture_start_host_us,
                                early: 0,
                                first_block_us: 0,
                                visible,
                            };
                            self.shared.queue_pooled(decoded, self.waiting);
                        }
                    }
                    Ok(None) => {
                        // HEVC decoded-but-not-for-output: submitted as a reference
                        // by the session, but nothing is queued or leased for
                        // presentation and no IDR is asked. The shared `decoded`
                        // counter and the stall clock advance only when the GPU
                        // confirms this submit (next frame's entry poll), never on
                        // submit return; the pacing window samples only presented
                        // pictures, so it is untouched. The AU's remaining
                        // pictures (if any) still decode.
                        submitted_any = true;
                    }
                    Err(DecodeFail::Full) => {
                        self.awaiting_idr = true;
                        return record_pipeline_full_drop(
                            &self.shared,
                            &mut self.stall_since_us,
                            &mut self.said_full,
                            started,
                            LABEL,
                        )
                        .map_err(VkDirectError::Fallback);
                    }
                    Err(DecodeFail::ParameterChange(message)) => {
                        // In-rung rebuild, once: a parameter-identity change on a
                        // keyframe AU carries the new parameter sets, so a fresh
                        // parser + session can decode this same AU. A non-keyframe, or
                        // a second failure after the rebuild, is the sticky fallback
                        // exactly as before (`rebuilt` is the once-guard; the retry's
                        // own failure lands here with it set).
                        // `!submitted_any`: the rebuild re-parses and re-decodes
                        // the whole AU, which is only sound before its first
                        // picture was submitted (a later picture's rebuild would
                        // queue the earlier ones twice).
                        if !rebuilt
                            && !submitted_any
                            && super::rebuild_decision(
                                super::RebuildKind::ParameterChange,
                                parsed_is_keyframe(parsed, frame.frame_type),
                            )
                        {
                            eprintln!(
                                "nightjar: native Vulkan video parameter change on a keyframe ({message}); rebuilding the session and retrying this access unit once"
                            );
                            self.reset_for_rebuild();
                            rebuilt = true;
                            continue 'attempt;
                        }
                        self.shared
                            .counters
                            .decode_errors
                            .fetch_add(1, Ordering::Relaxed);
                        return Err(VkDirectError::Fallback(message));
                    }
                    Err(DecodeFail::StaleDpb { why, lost }) => {
                        if !rebuilt
                            && !submitted_any
                            && parsed_is_keyframe(parsed, frame.frame_type)
                        {
                            eprintln!(
                                "nightjar: native Vulkan video stale DPB on keyframe ({why}); rebuilding session once"
                            );
                            self.reset_for_rebuild();
                            rebuilt = true;
                            continue 'attempt;
                        }
                        self.shared
                            .counters
                            .decode_errors
                            .fetch_add(1, Ordering::Relaxed);
                        if lost
                            && !self.awaiting_idr
                            && !parsed_is_keyframe(parsed, frame.frame_type)
                            && !self.losses.keep_happening(started)
                        {
                            eprintln!("nightjar: {LABEL}: {why}; asking for a key frame");
                            self.awaiting_idr = true;
                            return Ok(DecodeStatus::NeedIdr);
                        }
                        return Err(VkDirectError::Fallback(why));
                    }
                    Err(DecodeFail::DeviceLost(message)) => {
                        self.shared
                            .counters
                            .decode_errors
                            .fetch_add(1, Ordering::Relaxed);
                        return Err(VkDirectError::DeviceLost(message));
                    }
                    Err(DecodeFail::Fatal(message)) => {
                        self.shared
                            .counters
                            .decode_errors
                            .fetch_add(1, Ordering::Relaxed);
                        return Err(VkDirectError::Fallback(message));
                    }
                }
            } // for (parsed, shape) in pictures
            if std::mem::take(&mut self.awaiting_idr) {
                // The GPU gets its whole 1.5 s to confirm the key frame that ended the wait.
                self.stall_since_us = Some(started);
            }
            // Every picture of the AU decoded (or was not for output); the
            // AU's decode time counts once, however many pictures it carried.
            let ready = session::now_us();
            self.shared
                .counters
                .record_decode_us(ready.saturating_sub(started));
            if let Some(finish) = last_end {
                self.chip.watch(&self.shared, started, finish);
            }
            return Ok(DecodeStatus::Ok);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_decode::{Av1Parser, HevcParser};

    #[test]
    fn env_override_is_tri_state() {
        use std::ffi::OsStr;
        assert_eq!(
            super::super::native_env_override(Some(OsStr::new("1"))),
            Some(true),
            "\"1\" forces the rung on"
        );
        assert_eq!(
            super::super::native_env_override(Some(OsStr::new("0"))),
            Some(false),
            "\"0\" forces the rung off"
        );
        for value in [
            None,
            Some(OsStr::new("")),
            Some(OsStr::new("true")),
            Some(OsStr::new("01")),
            Some(OsStr::new("1 ")),
            Some(OsStr::new(" 1")),
        ] {
            assert_eq!(
                super::super::native_env_override(value),
                None,
                "{value:?} defers to the setting"
            );
        }
        // The environment wins over the setting both ways; silence defers to it.
        use crate::config::NativeDecoding;
        for setting in NativeDecoding::ALL {
            let resolved = |env| super::super::resolve_native_decoding(env, setting);
            assert_eq!(resolved(Some(true)), NativeDecoding::On);
            assert_eq!(resolved(Some(false)), NativeDecoding::Off);
            assert_eq!(resolved(None), setting);
        }
    }

    #[test]
    fn env_read_is_cached_after_the_first_read() {
        use std::cell::Cell;
        use std::sync::OnceLock;
        let cell = OnceLock::new();
        let reads = Cell::new(0u32);
        assert_eq!(
            super::super::native_env_cached(&cell, || {
                reads.set(reads.get() + 1);
                Some(true)
            }),
            Some(true),
            "the first read's value is the cached one"
        );
        // A second read must neither run its source nor change the value: this
        // fails if the caching cell is ever bypassed.
        assert_eq!(
            super::super::native_env_cached(&cell, || {
                reads.set(reads.get() + 1);
                Some(false)
            }),
            Some(true),
            "the cached value survives a later differing source"
        );
        assert_eq!(reads.get(), 1, "the environment source ran exactly once");
    }

    #[test]
    fn rung_gate_needs_every_condition() {
        // (native_on, codec, ten_bit, chroma444, packing, refused, presenter_ready)
        let base = (true, Codec::H264, false, false, 0u8, false, true);
        let run = |gate: &dyn Fn(bool, Codec, bool, bool, u8, bool, bool) -> bool| {
            gate(base.0, base.1, base.2, base.3, base.4, base.5, base.6)
        };
        assert!(run(&rung_eligible), "all conditions met opens the rung");
        assert!(
            rung_eligible(base.0, Codec::Hevc, base.2, base.3, base.4, base.5, base.6),
            "HEVC 8-bit opens the rung like H.264"
        );
        assert!(
            !rung_eligible(false, base.1, base.2, base.3, base.4, base.5, base.6),
            "native decoders off"
        );
        assert!(
            rung_eligible(base.0, Codec::Av1, base.2, base.3, base.4, base.5, base.6),
            "AV1 8-bit opens the rung like H.264/HEVC"
        );
        // 10-bit opens the rung for every codec: the presenter matrix accepts the
        // 10-bit two-plane format at a 10-bit planes depth, and the session probe
        // refuses visibly where the driver does not offer that format.
        for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
            assert!(
                rung_eligible(base.0, codec, true, base.3, base.4, base.5, base.6),
                "{codec:?} 10-bit opens the rung like its 8-bit self"
            );
        }
        // Unpacked 4:4:4 opens for HEVC/AV1 at both depths (planar two-plane
        // Vulkan formats, sampled by the 4:4:4 presenter); H.264 4:4:4 and
        // packed 4:4:4 (any codec) stay excluded.
        for codec in [Codec::Hevc, Codec::Av1] {
            for ten_bit in [false, true] {
                assert!(
                    rung_eligible(base.0, codec, ten_bit, true, 0, base.5, base.6),
                    "{codec:?} unpacked 4:4:4 opens (ten_bit={ten_bit})"
                );
                assert!(
                    !rung_eligible(base.0, codec, ten_bit, true, 1, base.5, base.6),
                    "{codec:?} packed 4:4:4 stays excluded (ten_bit={ten_bit})"
                );
            }
        }
        assert!(
            !rung_eligible(base.0, Codec::H264, base.2, true, base.4, base.5, base.6),
            "H.264 4:4:4"
        );
        assert!(
            !rung_eligible(base.0, base.1, base.2, base.3, 1, base.5, base.6),
            "packed"
        );
        assert!(
            !rung_eligible(base.0, base.1, base.2, base.3, base.4, true, base.6),
            "refused"
        );
        assert!(
            !rung_eligible(base.0, base.1, base.2, base.3, base.4, base.5, false),
            "presenter cannot sample yet"
        );
    }

    #[test]
    fn hevc_not_for_output_attempt_queues_nothing_and_never_asks_idr() {
        // A not-for-output reference picture maps to Ok(None): the submit
        // tail queues no picture (only Some reaches the presenter queue;
        // the shared decoded counter advances later, on GPU confirmation),
        // and it is neither Full (counted replaced) nor Fatal (sticky
        // fallback / IDR request). The next output picture still presents
        // as Some.
        let outcomes: Vec<Option<()>> = [hevc_attempt(Ok(None::<()>)), hevc_attempt(Ok(Some(())))]
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("neither attempt fails");
        assert_eq!(outcomes, vec![None, Some(())]);

        assert!(matches!(
            hevc_attempt(Err::<Option<()>, _>(VkHevcDecodeError::PipelineFull)),
            Err(DecodeFail::Full)
        ));
        assert!(matches!(
            hevc_attempt(Err::<Option<()>, _>(VkHevcDecodeError::Vulkan(
                ash::vk::Result::ERROR_DEVICE_LOST
            ))),
            Err(DecodeFail::DeviceLost(_))
        ));
        assert!(matches!(
            hevc_attempt(Err::<Option<()>, _>(VkHevcDecodeError::BadParams("x"))),
            Err(DecodeFail::Fatal(_))
        ));
        // A fingerprint refusal is the parameter-change retry, not the fallback.
        assert!(matches!(
            hevc_attempt(Err::<Option<()>, _>(VkHevcDecodeError::ParameterChange(
                "SPS redefined"
            ))),
            Err(DecodeFail::ParameterChange(_))
        ));
    }

    #[test]
    fn param_change_classifiers_match_only_the_session_identity_refusals() {
        // The typed ParameterChange variant of each session's identity check
        // (vk_decode decode_picture, vk_decode_hevc fingerprint refusal,
        // vk_decode_av1 sequence check) classifies as ParameterChange; the
        // same wording carried by BadParams, every other BadParams, and every
        // non-BadParams variant stays Other, so a malformed picture can never
        // trigger a rebuild and classification never depends on the message.
        use super::super::RebuildKind;
        for why in ["new SPS/PPS ids", "new contents under the same ids"] {
            assert_eq!(
                h264_rebuild_kind(&VkDecodeError::ParameterChange(why)),
                RebuildKind::ParameterChange,
                "H.264 identity refusal: {why}"
            );
            assert_eq!(
                h264_rebuild_kind(&VkDecodeError::BadParams(why)),
                RebuildKind::Other,
                "H.264 BadParams wording must not classify: {why}"
            );
        }
        for error in [
            VkDecodeError::BadParams("picture carries no H.264 session parameters"),
            VkDecodeError::PipelineFull,
            VkDecodeError::Timeout,
            VkDecodeError::Overflow,
        ] {
            assert_eq!(
                h264_rebuild_kind(&error),
                RebuildKind::Other,
                "H.264 non-identity refusal: {error:?}"
            );
        }
        for why in ["VPS redefined", "PPS redefined", "SPS redefined"] {
            assert_eq!(
                hevc_rebuild_kind(&VkHevcDecodeError::ParameterChange(why)),
                RebuildKind::ParameterChange,
                "HEVC identity refusal: {why}"
            );
            assert_eq!(
                hevc_rebuild_kind(&VkHevcDecodeError::BadParams(why)),
                RebuildKind::Other,
                "HEVC BadParams wording must not classify: {why}"
            );
        }
        for error in [
            VkHevcDecodeError::BadParams(
                "the picture's used reference count exceeds the device's probed \
                 max active reference pictures",
            ),
            VkHevcDecodeError::PipelineFull,
            VkHevcDecodeError::Timeout,
            VkHevcDecodeError::MissingReference(3),
        ] {
            assert_eq!(
                hevc_rebuild_kind(&error),
                RebuildKind::Other,
                "HEVC non-identity refusal: {error:?}"
            );
        }
        assert_eq!(
            av1_rebuild_kind(&VkAv1DecodeError::ParameterChange("sequence changed")),
            RebuildKind::ParameterChange
        );
        assert_eq!(
            av1_rebuild_kind(&VkAv1DecodeError::BadParams("sequence changed")),
            RebuildKind::Other,
            "AV1 BadParams wording must not classify"
        );
        for error in [
            VkAv1DecodeError::BadParams("AV1 order_hint_bits_minus_1 out of u8 range"),
            VkAv1DecodeError::PipelineFull,
            VkAv1DecodeError::MissingReference,
        ] {
            assert_eq!(
                av1_rebuild_kind(&error),
                RebuildKind::Other,
                "AV1 non-identity refusal: {error:?}"
            );
        }
        // And the shared decision composes: identity change + keyframe only.
        assert!(super::super::rebuild_decision(
            h264_rebuild_kind(&VkDecodeError::ParameterChange("new SPS/PPS ids")),
            true
        ));
        assert!(!super::super::rebuild_decision(
            h264_rebuild_kind(&VkDecodeError::ParameterChange("new SPS/PPS ids")),
            false
        ));
    }

    #[test]
    fn av1_hidden_pictures_are_decoded_but_never_shown() {
        // A coded hidden frame (`show_frame` clear) is a reference only; the
        // show-existing header presenting it and a coded shown frame are
        // presented. H.264/HEVC `Some` pictures are always shown.
        let samples = crate::mp4::read(crate::latency_bench::AV1_CLIP)
            .expect("bundled AV1 clip")
            .samples;
        let mut parser = Av1Parser::new();
        let shown = parser
            .parse_access_unit(&samples[0])
            .expect("first AV1 AU parses");
        assert!(shown.frame.show_frame, "the bench clip's key frame shows");
        assert!(
            parsed_picture_is_shown(&Parsed::Av1(Box::new(shown.clone()))),
            "a coded show_frame picture is shown"
        );
        let mut hidden = shown.clone();
        hidden.frame.show_frame = false;
        assert!(
            !parsed_picture_is_shown(&Parsed::Av1(Box::new(hidden))),
            "a hidden coded frame is never queued"
        );
        let mut re_presented = shown;
        re_presented.frame.show_frame = false;
        re_presented.frame.show_existing_frame = true;
        assert!(
            parsed_picture_is_shown(&Parsed::Av1(Box::new(re_presented))),
            "a show-existing presentation is shown"
        );
    }

    #[test]
    fn hlg_is_carried_into_meta_from_the_parsed_transfer_characteristics() {
        // The bundled AV1 clip is SDR; signalling transfer 18 in its sequence
        // colour description makes the picture HLG, and that 18 is what the
        // meta carries (the presenter routing decision is pinned in
        // `present::tests`).
        let samples = crate::mp4::read(crate::latency_bench::AV1_CLIP)
            .expect("bundled AV1 clip")
            .samples;
        let mut parser = Av1Parser::new();
        let mut info = parser
            .parse_access_unit(&samples[0])
            .expect("first AV1 AU parses");
        assert_eq!(
            meta_color_trc(parsed_transfer_characteristics(&Parsed::Av1(Box::new(
                info.clone()
            )))),
            info.params
                .color_description_present_flag
                .then_some(u32::from(info.params.transfer_characteristics))
                .map_or(0, |t| t as i32),
            "the SDR clip carries its own parsed transfer"
        );
        info.params.color_description_present_flag = true;
        info.params.transfer_characteristics = 18;
        assert_eq!(
            meta_color_trc(parsed_transfer_characteristics(&Parsed::Av1(Box::new(
                info
            )))),
            18,
            "described transfer 18 (HLG) is carried into the meta"
        );
    }

    #[test]
    fn presenter_wiring_matches_the_sampling_entry() {
        // Real compile-time dependence, not a restatement of the flag: the
        // presenter's in-place sampling entry exists only in the Linux
        // presenter module, so referencing it fails the build if the entry
        // this rung relies on goes away.
        #[cfg(target_os = "linux")]
        {
            let _sampling_entry = crate::vulkan_video::Planes::sample_vk_image;
            assert!(
                presenter_wired(),
                "the Linux presenter samples native Vulkan pictures in place"
            );
        }
        #[cfg(not(target_os = "linux"))]
        assert!(
            !presenter_wired(),
            "no sampling entry off Linux: the rung stays refused"
        );
    }

    #[test]
    fn hevc_shape_accepts_444_and_rejects_separate_colour_plane() {
        let samples = crate::mp4::read(crate::latency_bench::HEVC_CLIP)
            .expect("bundled HEVC clip")
            .samples;
        let mut parser = HevcParser::new();
        let mut params = parser
            .parse_access_unit(&samples[0])
            .expect("first HEVC AU parses")
            .params;
        params.chroma_format_idc = 3;
        params.bit_depth_luma_minus8 = 0;
        params.bit_depth_chroma_minus8 = 0;
        params.separate_colour_plane_flag = false;
        assert!(hevc_shape_supported(&params));

        params.bit_depth_luma_minus8 = 2;
        params.bit_depth_chroma_minus8 = 2;
        assert!(hevc_shape_supported(&params));

        params.separate_colour_plane_flag = true;
        assert!(
            !hevc_shape_supported(&params),
            "separate_colour_plane_flag (4:4:4 planar 3-plane) is not 2-plane"
        );
    }

    #[test]
    fn retry_while_full_evicts_until_slot_frees_or_queue_empties() {
        let mut evicts = 0usize;
        let mut attempts = 0usize;
        let recovered = retry_while_full(
            Err(DecodeFail::Full),
            || {
                evicts += 1;
                evicts <= 3
            },
            || {
                attempts += 1;
                if attempts < 2 {
                    Err(DecodeFail::Full)
                } else {
                    Ok(42usize)
                }
            },
        );
        assert!(matches!(recovered, Ok(42)));
        assert_eq!(evicts, 2, "evicts only until retry succeeds");
        assert_eq!(attempts, 2);

        let mut evicts_empty = 0usize;
        let exhausted: Result<(), DecodeFail> = retry_while_full(
            Err(DecodeFail::Full),
            || {
                evicts_empty += 1;
                false
            },
            || unreachable!("should not retry when eviction returns false"),
        );
        assert!(matches!(exhausted, Err(DecodeFail::Full)));
        assert_eq!(evicts_empty, 1);

        let mut stale_evicts = 0usize;
        let stale: Result<(), DecodeFail> = retry_while_full(
            Err(DecodeFail::Full),
            || {
                stale_evicts += 1;
                true
            },
            || {
                Err(DecodeFail::StaleDpb {
                    why: "missing ref".into(),
                    lost: true,
                })
            },
        );
        assert!(matches!(stale, Err(DecodeFail::StaleDpb { .. })));
        assert_eq!(stale_evicts, 1, "stops evicting on non-Full error");
    }
}
