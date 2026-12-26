//! Phase 2 HEVC of the native FFmpeg-free desktop decoders: a standalone native HEVC
//! Vulkan Video decode session (`VK_KHR_video_decode_queue` + `VK_KHR_video_decode_h265`)
//! fed by Phase 1's `hevc::HevcParser` (`HevcPictureInfo`) and a POC-keyed slot table
//! local to this module (the Phase 1 `dpb` is `frame_num`-keyed for H.264; HEVC has no
//! frame numbers, so references resolve by full POC). It mirrors `vk_decode`'s H.264
//! session shape — probe, DPB/output pools, distinct-output leasing, timeline submits —
//! and hands out the same `vk_decode::OutputLease`/`DecodedPicture` types, so the
//! presenter's in-place sampling (`Planes::sample_vk_image`, Linux) works unchanged.
//!
//! Supported subset (everything else refuses visibly, never silently): 8-bit 4:2:0
//! (the presenter samples the one two-plane `G8_B8R8_2PLANE_420_UNORM` image),
//! 10-bit 4:2:0 Main10 (the two-plane `G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16`
//! image, sampled as `R16`/`R16G16` planes), and 8-/10-bit 4:4:4 (the two-plane
//! `G8_B8R8_2PLANE_444_UNORM` / `G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16` images,
//! sampled as full-resolution `R8`/`R8G8` or `R16`/`R16G16` planes; the probed
//! profile carries `TYPE_444` so the caps query only answers with 4:4:4 formats,
//! and a driver offering only 3-plane 4:4:4 refuses visibly at the format pick).
//! 4:2:2, mono and other depths refuse here and at the rung, not copied. One
//! SPS/PPS/VPS set
//! per session (a parameter-set change is `ParameterChange`, as in the H.264 path), and
//! distinct output images only (coincident DPB output cannot be leased).
//!
//! Audit notes against the Phase 1 mirrors (`types.rs`) and ash 0.38's `Std*` structs:
//!
//! - There is no `StdVideoDecodeH265SliceSegmentHeader` for decode (that struct exists
//!   only for encode): the driver parses slice segment headers from the bitstream
//!   itself, given `VideoDecodeH265PictureInfoKHR`'s slice-segment offsets (4-byte
//!   Annex-B start code per slice segment, the `vk_decode` H.264 packing convention)
//!   plus `StdVideoDecodeH265PictureInfo { PicOrderCntVal, NumDeltaPocsOfRefRpsIdx,
//!   NumBitsForSTRefPicSetInSlice, RefPicSetStCurrBefore/After/LtCurr slot arrays }`.
//! - For inter-predicted slice RPSs, `NumBitsForSTRefPicSetInSlice` uses the parser's
//!   measured length. A delta shifted to zero disappears from the resolved set.
//! - Scaling lists are handed over resolved exactly when the corresponding
//!   `*_scaling_list_data_present_flag` is set (SPS lists when the SPS signals
//!   data, PPS lists only when the PPS signals data); otherwise the pointers
//!   stay null and the driver applies the spec default matrices (for the PPS,
//!   the SPS lists), which is what an absent scaling-list set means.
//! - SPS/PPS palette predictor initializer entries are mirrored by the parser
//!   (cros exposes both arrays) and handed over in
//!   `StdVideoH265PredictorPaletteEntries` whenever the corresponding
//!   present flag is set; a stream whose entries do not fit the std `u16`
//!   entries (or the 128-entry arrays) refuses `BadParams`.
//! - The VPS profile-tier-level is mirrored independently: cros exposes and
//!   parses it, `HevcVpsParams` carries it, and the Std VPS struct points at
//!   its own owned `StdVideoH265ProfileTierLevel` (encoders usually signal the
//!   identical PTL in VPS and SPS, but nothing here assumes it — a differing
//!   VPS PTL reaches the driver as signalled). VPS timing/HRD fields are not
//!   mirrored and the timing flag stays clear with null HRD — timing/HRD
//!   never affect decoded pixels, the same driver-defaults treatment the
//!   H.264 path gives unmirrored VUI HRD sets.
//! - Short-term RPS conversion hands the driver the resolved cumulative deltas as
//!   explicit `delta_poc_s*_minus1` differences, preserving the signalled
//!   `inter_ref_pic_set_prediction_flag`, `delta_idx_minus1`, sign and
//!   `abs_delta_rps_minus1`. cros-codecs discards the per-entry
//!   `used_by_curr_pic_flag`/`use_delta_flag` bits of an inter-predicted set
//!   during parsing, so the parser reconstructs them from the resolved deltas
//!   against the referenced set (`hevc.rs`) and this conversion mirrors them
//!   into the std bitmasks over the referenced set's positions (§7.4.8), with
//!   the derived-entry `used_by_curr_pic_s*_flag` masks alongside. A predicted
//!   set whose mirror flags are missing or inconsistent (directly-built
//!   params) refuses here rather than reaching the driver in a shape it would
//!   derive differently; an explicit set carrying stray reference flags
//!   refuses likewise.
//! - `pic_output_flag` clear pictures are decoded and submitted as
//!   references exactly like presented ones, but `decode_picture` returns
//!   `Ok(None)` for them (no lease): the output slot returns to the pool
//!   after the timeline wait, the picture is counted, and the caller must
//!   not queue/present it or ask for an IDR on its account.
//!
//! The `#[ignore]` GPU test at the bottom mirrors the H.264 gate and must not be run
//! on this host either — Vulkan decode execution here is banned for this work (the
//! H.264 gate crashed the machine; see `vk_decode.rs`'s header).

use std::ffi::CStr;
use std::fmt;
use std::ptr;
use std::sync::Arc;

use ash::vk;
use vk::native::{
    StdVideoDecodeH265PictureInfo, StdVideoDecodeH265PictureInfoFlags,
    StdVideoDecodeH265ReferenceInfo, StdVideoDecodeH265ReferenceInfoFlags,
    StdVideoH265DecPicBufMgr, StdVideoH265LongTermRefPicsSps, StdVideoH265PictureParameterSet,
    StdVideoH265PpsFlags, StdVideoH265PredictorPaletteEntries, StdVideoH265ProfileTierLevel,
    StdVideoH265ProfileTierLevelFlags, StdVideoH265ScalingLists, StdVideoH265SequenceParameterSet,
    StdVideoH265SequenceParameterSetVui, StdVideoH265ShortTermRefPicSet,
    StdVideoH265ShortTermRefPicSetFlags, StdVideoH265SpsFlags, StdVideoH265SpsVuiFlags,
    StdVideoH265VideoParameterSet, StdVideoH265VpsFlags,
};

use super::hevc::{self, long_term_lsb_lt, long_term_used, needed_references};
use super::types::{
    HevcParams, HevcPictureInfo, HevcPpsRangeExtension, HevcPpsSccExtension, HevcProfileTierLevel,
    HevcScalingLists, HevcShortTermRefPicSet, HevcSpsRangeExtension, HevcSpsSccExtension,
    HevcVpsParams, HevcVuiParams,
};
use super::vk_common::{
    self, OpenedSource, OpenedVideoDevice, OwnedOpenGuard, SessionCore, SessionOpenCoreSpec,
    SubmitScratch,
};
use super::vk_decode::{
    BitstreamSink, DecodedPicture, MappedSlice, OpenSource, OutputLease, OutputMode, Probe,
    SharedDevice, VkDecodeError, WAIT, annex_b_slices_len, copy_queue_family,
    fill_begin_reference_slots, padded_bitstream_size, probe_device_general,
    probe_formats_for_profile,
};

/// Device extensions an owned HEVC session is created with.
const EXTENSIONS_HEVC: [&CStr; 3] = [
    c"VK_KHR_video_queue",
    c"VK_KHR_video_decode_queue",
    c"VK_KHR_video_decode_h265",
];

/// Why an HEVC Vulkan Video session could not be opened or a picture could not be decoded.
/// Mirrors `vk_decode::VkDecodeError`'s shape, plus the POC table's two typed failures
/// (a used reference whose picture was never inserted, and slot exhaustion).
#[derive(Clone, Debug, PartialEq)]
pub enum VkHevcDecodeError {
    /// The loader, device, extension set or capability flags do not offer this session.
    Unsupported(String),
    /// A Vulkan call failed.
    Vulkan(vk::Result),
    /// Session parameters this phase refuses (not 8-/10-bit 4:2:0, unmirrored fields a
    /// struct needs).
    BadParams(&'static str),
    /// The picture's parameter-set fingerprint differs from the session's
    /// open-time fingerprint (a VPS/PPS/SPS redefinition): a fresh session
    /// would accept this picture. Kept distinct from [`Self::BadParams`] so the
    /// pipeline can classify a rebuild without matching on the message text;
    /// the Display text is the same refusal wording `BadParams` carried.
    ParameterChange(&'static str),
    /// Every output image is leased to a presenter-held picture: the caller drops this
    /// access unit (counted) and retries with the next one. Nothing was decoded or
    /// marked in the POC table.
    PipelineFull,
    /// The timeline semaphore did not reach the picture's value within [`WAIT`].
    Timeout,
    /// The submission fence did not signal within [`WAIT`].
    FenceTimeout,
    /// A size computation overflowed.
    Overflow,
    /// Every POC-table slot is long-term pinned: nothing may be evicted.
    DpbExhausted,
    /// A reference the slice header marks used-by-current has no slot (its picture was
    /// dropped or never decoded): the strict 0-reorder table cannot conceal it, so the
    /// caller falls back visibly instead of decoding against a missing reference.
    MissingReference(i32),
}

impl fmt::Display for VkHevcDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(why) => write!(f, "unsupported: {why}"),
            Self::Vulkan(result) => write!(f, "Vulkan call failed: {result}"),
            Self::BadParams(why) | Self::ParameterChange(why) => {
                write!(f, "session parameters refused: {why}")
            }
            Self::PipelineFull => write!(f, "every output image is leased to a shown picture"),
            Self::Timeout => write!(f, "timeline semaphore wait timed out after {WAIT:?}"),
            Self::FenceTimeout => write!(f, "submission fence wait timed out after {WAIT:?}"),
            Self::Overflow => write!(f, "size computation overflowed"),
            Self::DpbExhausted => {
                write!(
                    f,
                    "HEVC POC table exhausted: all slots are long-term pinned"
                )
            }
            Self::MissingReference(poc) => {
                write!(
                    f,
                    "reference picture with POC {poc} is not in the decoded picture buffer"
                )
            }
        }
    }
}

impl std::error::Error for VkHevcDecodeError {}

impl From<vk::Result> for VkHevcDecodeError {
    fn from(result: vk::Result) -> Self {
        Self::Vulkan(result)
    }
}

impl From<VkDecodeError> for VkHevcDecodeError {
    fn from(error: VkDecodeError) -> Self {
        match error {
            VkDecodeError::Unsupported(why) => Self::Unsupported(why),
            VkDecodeError::Vulkan(result) => Self::Vulkan(result),
            VkDecodeError::Parse(error) => Self::Unsupported(error.to_string()),
            VkDecodeError::Dpb(_) => Self::DpbExhausted,
            VkDecodeError::BadParams(why) => Self::BadParams(why),
            VkDecodeError::ParameterChange(why) => Self::ParameterChange(why),
            VkDecodeError::PipelineFull => Self::PipelineFull,
            VkDecodeError::Timeout => Self::Timeout,
            VkDecodeError::FenceTimeout => Self::FenceTimeout,
            VkDecodeError::Overflow => Self::Overflow,
            VkDecodeError::ReferenceEvicted => Self::Unsupported(
                "a listed reference picture was replaced by the current picture's DPB \
                 allocation"
                    .into(),
            ),
        }
    }
}

type Result<T> = std::result::Result<T, VkHevcDecodeError>;

fn bad<T>(why: &'static str) -> Result<T> {
    Err(VkHevcDecodeError::BadParams(why))
}

fn unsupported<T>(why: impl Into<String>) -> Result<T> {
    Err(VkHevcDecodeError::Unsupported(why.into()))
}

/// The session-parameter checks every open runs first: 8- or 10-bit 4:2:0 or
/// 4:4:4 at one depth for luma and chroma (the presenter samples the two-plane
/// image of that depth and chroma; 4:2:2, mono and other depths are refused,
/// never copied), no separate colour planes,
/// inter-predicted SPS short-term sets are handed over with their reconstructed
/// per-reference flags (see the module header), SPS long-term counts past the
/// std 32-entry array refuse, and a usable DPB size (the largest
/// `max_dec_pic_buffering` over the signalled sub-layers).
fn open_params(params: &HevcParams) -> Result<(vk::Extent2D, u32)> {
    let depth_ok = matches!(
        (params.bit_depth_luma_minus8, params.bit_depth_chroma_minus8),
        (0, 0) | (2, 2)
    );
    if !matches!(params.chroma_format_idc, 1 | 3) || !depth_ok {
        return bad(
            "only 8- or 10-bit 4:2:0/4:4:4 HEVC opens in the native Vulkan session \
             (one depth for luma and chroma; 4:2:2, mono and other depths are refused here)",
        );
    }
    if params.coded_width == 0 || params.coded_height == 0 {
        return bad("HEVC SPS coded size is zero");
    }
    if params.separate_colour_plane_flag {
        return bad(
            "HEVC separate_colour_plane_flag streams refuse in the native Vulkan \
             session (the session and presenter assume one two-plane image)",
        );
    }
    if params.num_long_term_ref_pics_sps > 32 {
        return bad("HEVC SPS long-term reference count exceeds the StdVideoH265 array (32)");
    }
    let sublayers = usize::from(params.max_sub_layers_minus1.min(6)) + 1;
    let needed = params.max_dec_pic_buffering_minus1[..sublayers]
        .iter()
        .map(|&value| u32::from(value) + 1)
        .max()
        .unwrap_or(1);
    Ok((
        vk::Extent2D {
            width: params.coded_width,
            height: params.coded_height,
        },
        needed,
    ))
}

/// The session `maxCodedExtent` for one probed device: the SPS coded extent
/// rounded UP to the device's `pictureAccessGranularity` (the session extent,
/// the picture-image extents and every picture-resource `codedExtent` use the
/// rounded value; the display crop is unchanged). `None` refuses the device
/// when the rounded extent falls outside probed `[min, max]`.
fn hevc_session_extent(
    coded: vk::Extent2D,
    min_coded: vk::Extent2D,
    max_coded: vk::Extent2D,
    granularity: vk::Extent2D,
) -> Option<vk::Extent2D> {
    let round_up = |value: u32, step: u32| -> Option<u32> {
        let step = step.max(1);
        value.div_ceil(step).checked_mul(step)
    };
    let width = round_up(coded.width, granularity.width)?;
    let height = round_up(coded.height, granularity.height)?;
    if width < min_coded.width
        || height < min_coded.height
        || width > max_coded.width
        || height > max_coded.height
    {
        return None;
    }
    Some(vk::Extent2D { width, height })
}

/// Whether the SPS PTL level exceeds the probed codec segment's
/// `maxLevelIdc` (a `StdVideoH265LevelIdc` ordinal). A raw level with no std
/// equivalent counts as exceeding: the std mirror would refuse it anyway.
fn sps_level_exceeds(general_level_idc: u32, codec_max_level_idc: u32) -> bool {
    std_level_idc(general_level_idc).is_none_or(|level| level > codec_max_level_idc)
}

/// Why the SPS DPB need refuses one probed device, if it does: the need
/// (largest `max_dec_pic_buffering`) must fit both the device's DPB slots —
/// under this session's 60-slot cap (see `open_inner`) — and, without the picture
/// being decoded, its active reference pictures. Clamping below the SPS need would silently
/// under-provision the session, so the device is skipped instead.
fn dpb_need_refusal(
    needed_dpb: u32,
    max_dpb_slots: u32,
    max_active_reference_pictures: u32,
) -> Option<&'static str> {
    if needed_dpb > max_dpb_slots.min(60) {
        return Some(
            "the SPS-signalled DPB size exceeds the device's max DPB slots \
             (or this session's 60-slot cap)",
        );
    }
    if needed_dpb.saturating_sub(1) > max_active_reference_pictures {
        return Some(
            "the SPS-signalled DPB size exceeds the device's max active \
             reference pictures",
        );
    }
    None
}

/// The PPS fields the std PPS froze at open (every PPS field
/// `OwnedStdHevcParams::build` reads, compared directly — no hashing).
#[derive(Clone, Debug, PartialEq, Eq)]
struct HevcPpsFingerprint {
    dependent_slice_segments_enabled_flag: bool,
    output_flag_present_flag: bool,
    num_extra_slice_header_bits: u8,
    sign_data_hiding_enabled_flag: bool,
    cabac_init_present_flag: bool,
    num_ref_idx_l0_default_active_minus1: u8,
    num_ref_idx_l1_default_active_minus1: u8,
    init_qp_minus26: i8,
    constrained_intra_pred_flag: bool,
    transform_skip_enabled_flag: bool,
    cu_qp_delta_enabled_flag: bool,
    diff_cu_qp_delta_depth: u8,
    cb_qp_offset: i8,
    cr_qp_offset: i8,
    slice_chroma_qp_offsets_present_flag: bool,
    weighted_pred_flag: bool,
    weighted_bipred_flag: bool,
    transquant_bypass_enabled_flag: bool,
    tiles_enabled_flag: bool,
    entropy_coding_sync_enabled_flag: bool,
    num_tile_columns_minus1: u8,
    num_tile_rows_minus1: u8,
    uniform_spacing_flag: bool,
    column_width_minus1: Vec<u32>,
    row_height_minus1: Vec<u32>,
    loop_filter_across_tiles_enabled_flag: bool,
    loop_filter_across_slices_enabled_flag: bool,
    deblocking_filter_control_present_flag: bool,
    deblocking_filter_override_enabled_flag: bool,
    deblocking_filter_disabled_flag: bool,
    beta_offset_div2: i8,
    tc_offset_div2: i8,
    pps_scaling_list_data_present_flag: bool,
    pps_scaling_lists: HevcScalingLists,
    lists_modification_present_flag: bool,
    log2_parallel_merge_level_minus2: u8,
    slice_segment_header_extension_present_flag: bool,
    pps_extension_present_flag: bool,
    pps_range_extension: Option<HevcPpsRangeExtension>,
    pps_scc_extension_flag: bool,
    pps_scc_extension: Option<HevcPpsSccExtension>,
}

impl HevcPpsFingerprint {
    /// Compare every frozen PPS field against `params` by reference without cloning vectors or extensions.
    fn matches(&self, params: &HevcParams) -> bool {
        let Self {
            dependent_slice_segments_enabled_flag,
            output_flag_present_flag,
            num_extra_slice_header_bits,
            sign_data_hiding_enabled_flag,
            cabac_init_present_flag,
            num_ref_idx_l0_default_active_minus1,
            num_ref_idx_l1_default_active_minus1,
            init_qp_minus26,
            constrained_intra_pred_flag,
            transform_skip_enabled_flag,
            cu_qp_delta_enabled_flag,
            diff_cu_qp_delta_depth,
            cb_qp_offset,
            cr_qp_offset,
            slice_chroma_qp_offsets_present_flag,
            weighted_pred_flag,
            weighted_bipred_flag,
            transquant_bypass_enabled_flag,
            tiles_enabled_flag,
            entropy_coding_sync_enabled_flag,
            num_tile_columns_minus1,
            num_tile_rows_minus1,
            uniform_spacing_flag,
            column_width_minus1,
            row_height_minus1,
            loop_filter_across_tiles_enabled_flag,
            loop_filter_across_slices_enabled_flag,
            deblocking_filter_control_present_flag,
            deblocking_filter_override_enabled_flag,
            deblocking_filter_disabled_flag,
            beta_offset_div2,
            tc_offset_div2,
            pps_scaling_list_data_present_flag,
            pps_scaling_lists,
            lists_modification_present_flag,
            log2_parallel_merge_level_minus2,
            slice_segment_header_extension_present_flag,
            pps_extension_present_flag,
            pps_range_extension,
            pps_scc_extension_flag,
            pps_scc_extension,
        } = self;
        *dependent_slice_segments_enabled_flag == params.dependent_slice_segments_enabled_flag
            && *output_flag_present_flag == params.output_flag_present_flag
            && *num_extra_slice_header_bits == params.num_extra_slice_header_bits
            && *sign_data_hiding_enabled_flag == params.sign_data_hiding_enabled_flag
            && *cabac_init_present_flag == params.cabac_init_present_flag
            && *num_ref_idx_l0_default_active_minus1 == params.num_ref_idx_l0_default_active_minus1
            && *num_ref_idx_l1_default_active_minus1 == params.num_ref_idx_l1_default_active_minus1
            && *init_qp_minus26 == params.init_qp_minus26
            && *constrained_intra_pred_flag == params.constrained_intra_pred_flag
            && *transform_skip_enabled_flag == params.transform_skip_enabled_flag
            && *cu_qp_delta_enabled_flag == params.cu_qp_delta_enabled_flag
            && *diff_cu_qp_delta_depth == params.diff_cu_qp_delta_depth
            && *cb_qp_offset == params.cb_qp_offset
            && *cr_qp_offset == params.cr_qp_offset
            && *slice_chroma_qp_offsets_present_flag == params.slice_chroma_qp_offsets_present_flag
            && *weighted_pred_flag == params.weighted_pred_flag
            && *weighted_bipred_flag == params.weighted_bipred_flag
            && *transquant_bypass_enabled_flag == params.transquant_bypass_enabled_flag
            && *tiles_enabled_flag == params.tiles_enabled_flag
            && *entropy_coding_sync_enabled_flag == params.entropy_coding_sync_enabled_flag
            && *num_tile_columns_minus1 == params.num_tile_columns_minus1
            && *num_tile_rows_minus1 == params.num_tile_rows_minus1
            && *uniform_spacing_flag == params.uniform_spacing_flag
            && *column_width_minus1 == params.column_width_minus1
            && *row_height_minus1 == params.row_height_minus1
            && *loop_filter_across_tiles_enabled_flag
                == params.loop_filter_across_tiles_enabled_flag
            && *loop_filter_across_slices_enabled_flag
                == params.loop_filter_across_slices_enabled_flag
            && *deblocking_filter_control_present_flag
                == params.deblocking_filter_control_present_flag
            && *deblocking_filter_override_enabled_flag
                == params.deblocking_filter_override_enabled_flag
            && *deblocking_filter_disabled_flag == params.deblocking_filter_disabled_flag
            && *beta_offset_div2 == params.beta_offset_div2
            && *tc_offset_div2 == params.tc_offset_div2
            && *pps_scaling_list_data_present_flag == params.pps_scaling_list_data_present_flag
            && *pps_scaling_lists == params.pps_scaling_lists
            && *lists_modification_present_flag == params.lists_modification_present_flag
            && *log2_parallel_merge_level_minus2 == params.log2_parallel_merge_level_minus2
            && *slice_segment_header_extension_present_flag
                == params.slice_segment_header_extension_present_flag
            && *pps_extension_present_flag == params.pps_extension_present_flag
            && *pps_range_extension == params.pps_range_extension
            && *pps_scc_extension_flag == params.pps_scc_extension_flag
            && *pps_scc_extension == params.pps_scc_extension
    }
}

fn pps_fingerprint(params: &HevcParams) -> HevcPpsFingerprint {
    HevcPpsFingerprint {
        dependent_slice_segments_enabled_flag: params.dependent_slice_segments_enabled_flag,
        output_flag_present_flag: params.output_flag_present_flag,
        num_extra_slice_header_bits: params.num_extra_slice_header_bits,
        sign_data_hiding_enabled_flag: params.sign_data_hiding_enabled_flag,
        cabac_init_present_flag: params.cabac_init_present_flag,
        num_ref_idx_l0_default_active_minus1: params.num_ref_idx_l0_default_active_minus1,
        num_ref_idx_l1_default_active_minus1: params.num_ref_idx_l1_default_active_minus1,
        init_qp_minus26: params.init_qp_minus26,
        constrained_intra_pred_flag: params.constrained_intra_pred_flag,
        transform_skip_enabled_flag: params.transform_skip_enabled_flag,
        cu_qp_delta_enabled_flag: params.cu_qp_delta_enabled_flag,
        diff_cu_qp_delta_depth: params.diff_cu_qp_delta_depth,
        cb_qp_offset: params.cb_qp_offset,
        cr_qp_offset: params.cr_qp_offset,
        slice_chroma_qp_offsets_present_flag: params.slice_chroma_qp_offsets_present_flag,
        weighted_pred_flag: params.weighted_pred_flag,
        weighted_bipred_flag: params.weighted_bipred_flag,
        transquant_bypass_enabled_flag: params.transquant_bypass_enabled_flag,
        tiles_enabled_flag: params.tiles_enabled_flag,
        entropy_coding_sync_enabled_flag: params.entropy_coding_sync_enabled_flag,
        num_tile_columns_minus1: params.num_tile_columns_minus1,
        num_tile_rows_minus1: params.num_tile_rows_minus1,
        uniform_spacing_flag: params.uniform_spacing_flag,
        column_width_minus1: params.column_width_minus1.clone(),
        row_height_minus1: params.row_height_minus1.clone(),
        loop_filter_across_tiles_enabled_flag: params.loop_filter_across_tiles_enabled_flag,
        loop_filter_across_slices_enabled_flag: params.loop_filter_across_slices_enabled_flag,
        deblocking_filter_control_present_flag: params.deblocking_filter_control_present_flag,
        deblocking_filter_override_enabled_flag: params.deblocking_filter_override_enabled_flag,
        deblocking_filter_disabled_flag: params.deblocking_filter_disabled_flag,
        beta_offset_div2: params.beta_offset_div2,
        tc_offset_div2: params.tc_offset_div2,
        pps_scaling_list_data_present_flag: params.pps_scaling_list_data_present_flag,
        pps_scaling_lists: params.pps_scaling_lists.clone(),
        lists_modification_present_flag: params.lists_modification_present_flag,
        log2_parallel_merge_level_minus2: params.log2_parallel_merge_level_minus2,
        slice_segment_header_extension_present_flag: params
            .slice_segment_header_extension_present_flag,
        pps_extension_present_flag: params.pps_extension_present_flag,
        pps_range_extension: params.pps_range_extension.clone(),
        pps_scc_extension_flag: params.pps_scc_extension_flag,
        pps_scc_extension: params.pps_scc_extension.clone(),
    }
}

/// The open-time identity of one VPS/SPS/PPS combination: every
/// `HevcParams` field `OwnedStdHevcParams::build` froze into the std
/// session (ids, sizes, depths, chroma, PTLs, POC/DPB sizing scalars, the
/// SPS short-term sets as stored — predicted ones included — scaling lists,
/// long-term SPS arrays, extensions, VUI, and the PPS projection above),
/// compared directly with derived equality. Same-id redefinitions of any of
/// these must never decode against the open-time std sets while the parser
/// resolves references from new ones, so `decode_picture` compares this
/// fingerprint on every picture (the SCC extension structs carry the palette
/// predictor initializer entries, so those fingerprint with the extensions).
/// Not fingerprinted, because the mirror does not carry them: VUI HRD sets
/// (the builder clears the HRD flag, so nothing frozen depends on them).
#[derive(Clone, Debug, PartialEq, Eq)]
struct HevcSessionFingerprint {
    vps_id: Option<u8>,
    sps_id: u8,
    pps_id: u8,
    video_parameter_set_id: u8,
    coded_width: u32,
    coded_height: u32,
    display_width: u32,
    display_height: u32,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    chroma_format_idc: u8,
    chroma_array_type: u8,
    separate_colour_plane_flag: bool,
    temporal_id_nesting_flag: bool,
    conformance_window_flag: bool,
    conf_win_left_offset: u32,
    conf_win_right_offset: u32,
    conf_win_top_offset: u32,
    conf_win_bottom_offset: u32,
    /// Full SPS PTL as mirrored: every field `to_std_ptl` writes (profile
    /// space/idc, tier, progressive/interlaced/non-packed/frame-only flags,
    /// level) — storing the whole mirror also catches sub-layer changes the
    /// std build does not freeze, which refuse visibly rather than silently.
    profile_tier_level: HevcProfileTierLevel,
    vps_profile_tier_level: Option<HevcProfileTierLevel>,
    log2_max_pic_order_cnt_lsb_minus4: u8,
    max_sub_layers_minus1: u8,
    sub_layer_ordering_info_present_flag: bool,
    max_dec_pic_buffering_minus1: [u8; 7],
    max_num_reorder_pics: [u8; 7],
    max_latency_increase_plus1: [u8; 7],
    log2_min_luma_coding_block_size_minus3: u8,
    log2_diff_max_min_luma_coding_block_size: u8,
    log2_min_luma_transform_block_size_minus2: u8,
    log2_diff_max_min_luma_transform_block_size: u8,
    max_transform_hierarchy_depth_inter: u8,
    max_transform_hierarchy_depth_intra: u8,
    amp_enabled_flag: bool,
    sample_adaptive_offset_enabled_flag: bool,
    pcm_enabled_flag: bool,
    pcm_sample_bit_depth_luma_minus1: u8,
    pcm_sample_bit_depth_chroma_minus1: u8,
    log2_min_pcm_luma_coding_block_size_minus3: u8,
    log2_diff_max_min_pcm_luma_coding_block_size: u8,
    pcm_loop_filter_disabled_flag: bool,
    temporal_mvp_enabled_flag: bool,
    strong_intra_smoothing_enabled_flag: bool,
    extension_present_flag: bool,
    scc_extension_flag: bool,
    range_extension: Option<HevcSpsRangeExtension>,
    scc_extension: Option<HevcSpsSccExtension>,
    vui: Option<HevcVuiParams>,
    scaling_list_enabled_flag: bool,
    scaling_list_data_present_flag: bool,
    scaling_lists: HevcScalingLists,
    num_short_term_ref_pic_sets: u8,
    short_term_ref_pic_sets: Vec<HevcShortTermRefPicSet>,
    long_term_ref_pics_present_flag: bool,
    num_long_term_ref_pics_sps: u8,
    lt_ref_pic_poc_lsb_sps: Vec<u32>,
    used_by_curr_pic_lt_sps_flag: Vec<bool>,
    pps: HevcPpsFingerprint,
}

impl HevcSessionFingerprint {
    /// Verify `params` matches the open-time fingerprint by reference without cloning parameter sets.
    fn verify(&self, params: &HevcParams) -> std::result::Result<(), &'static str> {
        let Self {
            vps_id,
            sps_id,
            pps_id,
            video_parameter_set_id,
            coded_width,
            coded_height,
            display_width,
            display_height,
            bit_depth_luma_minus8,
            bit_depth_chroma_minus8,
            chroma_format_idc,
            chroma_array_type,
            separate_colour_plane_flag,
            temporal_id_nesting_flag,
            conformance_window_flag,
            conf_win_left_offset,
            conf_win_right_offset,
            conf_win_top_offset,
            conf_win_bottom_offset,
            profile_tier_level,
            vps_profile_tier_level,
            log2_max_pic_order_cnt_lsb_minus4,
            max_sub_layers_minus1,
            sub_layer_ordering_info_present_flag,
            max_dec_pic_buffering_minus1,
            max_num_reorder_pics,
            max_latency_increase_plus1,
            log2_min_luma_coding_block_size_minus3,
            log2_diff_max_min_luma_coding_block_size,
            log2_min_luma_transform_block_size_minus2,
            log2_diff_max_min_luma_transform_block_size,
            max_transform_hierarchy_depth_inter,
            max_transform_hierarchy_depth_intra,
            amp_enabled_flag,
            sample_adaptive_offset_enabled_flag,
            pcm_enabled_flag,
            pcm_sample_bit_depth_luma_minus1,
            pcm_sample_bit_depth_chroma_minus1,
            log2_min_pcm_luma_coding_block_size_minus3,
            log2_diff_max_min_pcm_luma_coding_block_size,
            pcm_loop_filter_disabled_flag,
            temporal_mvp_enabled_flag,
            strong_intra_smoothing_enabled_flag,
            extension_present_flag,
            scc_extension_flag,
            range_extension,
            scc_extension,
            vui,
            scaling_list_enabled_flag,
            scaling_list_data_present_flag,
            scaling_lists,
            num_short_term_ref_pic_sets,
            short_term_ref_pic_sets,
            long_term_ref_pics_present_flag,
            num_long_term_ref_pics_sps,
            lt_ref_pic_poc_lsb_sps,
            used_by_curr_pic_lt_sps_flag,
            pps,
        } = self;
        let param_vps_id = params.vps.as_ref().map(|vps| vps.video_parameter_set_id);
        let param_vps_ptl = params.vps.as_ref().map(|vps| &vps.profile_tier_level);
        if *vps_id != param_vps_id || vps_profile_tier_level.as_ref() != param_vps_ptl {
            return Err("VPS parameter-set redefinition needs a new video session \
                 (the VPS frozen into this session differs)");
        }
        if *pps_id != params.pps_id || !pps.matches(params) {
            return Err("PPS parameter-set redefinition needs a new video session \
                 (the PPS frozen into this session differs)");
        }
        let sps_matches = *sps_id == params.sps_id
            && *video_parameter_set_id == params.video_parameter_set_id
            && *coded_width == params.coded_width
            && *coded_height == params.coded_height
            && *display_width == params.display_width
            && *display_height == params.display_height
            && *bit_depth_luma_minus8 == params.bit_depth_luma_minus8
            && *bit_depth_chroma_minus8 == params.bit_depth_chroma_minus8
            && *chroma_format_idc == params.chroma_format_idc
            && *chroma_array_type == params.chroma_array_type
            && *separate_colour_plane_flag == params.separate_colour_plane_flag
            && *temporal_id_nesting_flag == params.temporal_id_nesting_flag
            && *conformance_window_flag == params.conformance_window_flag
            && *conf_win_left_offset == params.conf_win_left_offset
            && *conf_win_right_offset == params.conf_win_right_offset
            && *conf_win_top_offset == params.conf_win_top_offset
            && *conf_win_bottom_offset == params.conf_win_bottom_offset
            && *profile_tier_level == params.profile_tier_level
            && *log2_max_pic_order_cnt_lsb_minus4 == params.log2_max_pic_order_cnt_lsb_minus4
            && *max_sub_layers_minus1 == params.max_sub_layers_minus1
            && *sub_layer_ordering_info_present_flag == params.sub_layer_ordering_info_present_flag
            && *max_dec_pic_buffering_minus1 == params.max_dec_pic_buffering_minus1
            && *max_num_reorder_pics == params.max_num_reorder_pics
            && *max_latency_increase_plus1 == params.max_latency_increase_plus1
            && *log2_min_luma_coding_block_size_minus3
                == params.log2_min_luma_coding_block_size_minus3
            && *log2_diff_max_min_luma_coding_block_size
                == params.log2_diff_max_min_luma_coding_block_size
            && *log2_min_luma_transform_block_size_minus2
                == params.log2_min_luma_transform_block_size_minus2
            && *log2_diff_max_min_luma_transform_block_size
                == params.log2_diff_max_min_luma_transform_block_size
            && *max_transform_hierarchy_depth_inter == params.max_transform_hierarchy_depth_inter
            && *max_transform_hierarchy_depth_intra == params.max_transform_hierarchy_depth_intra
            && *amp_enabled_flag == params.amp_enabled_flag
            && *sample_adaptive_offset_enabled_flag == params.sample_adaptive_offset_enabled_flag
            && *pcm_enabled_flag == params.pcm_enabled_flag
            && *pcm_sample_bit_depth_luma_minus1 == params.pcm_sample_bit_depth_luma_minus1
            && *pcm_sample_bit_depth_chroma_minus1 == params.pcm_sample_bit_depth_chroma_minus1
            && *log2_min_pcm_luma_coding_block_size_minus3
                == params.log2_min_pcm_luma_coding_block_size_minus3
            && *log2_diff_max_min_pcm_luma_coding_block_size
                == params.log2_diff_max_min_pcm_luma_coding_block_size
            && *pcm_loop_filter_disabled_flag == params.pcm_loop_filter_disabled_flag
            && *temporal_mvp_enabled_flag == params.temporal_mvp_enabled_flag
            && *strong_intra_smoothing_enabled_flag == params.strong_intra_smoothing_enabled_flag
            && *extension_present_flag == params.extension_present_flag
            && *scc_extension_flag == params.scc_extension_flag
            && *range_extension == params.range_extension
            && *scc_extension == params.scc_extension
            && *vui == params.vui
            && *scaling_list_enabled_flag == params.scaling_list_enabled_flag
            && *scaling_list_data_present_flag == params.scaling_list_data_present_flag
            && *scaling_lists == params.scaling_lists
            && *num_short_term_ref_pic_sets == params.num_short_term_ref_pic_sets
            && *short_term_ref_pic_sets == params.short_term_ref_pic_sets
            && *long_term_ref_pics_present_flag == params.long_term_ref_pics_present_flag
            && *num_long_term_ref_pics_sps == params.num_long_term_ref_pics_sps
            && *lt_ref_pic_poc_lsb_sps == params.lt_ref_pic_poc_lsb_sps
            && *used_by_curr_pic_lt_sps_flag == params.used_by_curr_pic_lt_sps_flag;
        if sps_matches {
            Ok(())
        } else {
            Err("SPS parameter-set redefinition needs a new video session \
                 (the SPS frozen into this session differs)")
        }
    }

    /// Which parameter set's redefinition a mismatch names (checked VPS,
    /// then PPS, then SPS — a picture whose ids already matched the session
    /// can only differ inside one set's frozen contents).
    #[cfg(test)]
    fn refusal(&self, other: &Self) -> &'static str {
        if self.vps_id != other.vps_id
            || self.vps_profile_tier_level != other.vps_profile_tier_level
        {
            "VPS parameter-set redefinition needs a new video session \
             (the VPS frozen into this session differs)"
        } else if self.pps_id != other.pps_id || self.pps != other.pps {
            "PPS parameter-set redefinition needs a new video session \
             (the PPS frozen into this session differs)"
        } else {
            "SPS parameter-set redefinition needs a new video session \
             (the SPS frozen into this session differs)"
        }
    }
}

fn session_fingerprint(params: &HevcParams) -> HevcSessionFingerprint {
    let ptl = &params.profile_tier_level;
    HevcSessionFingerprint {
        vps_id: params.vps.as_ref().map(|vps| vps.video_parameter_set_id),
        sps_id: params.sps_id,
        pps_id: params.pps_id,
        video_parameter_set_id: params.video_parameter_set_id,
        coded_width: params.coded_width,
        coded_height: params.coded_height,
        display_width: params.display_width,
        display_height: params.display_height,
        bit_depth_luma_minus8: params.bit_depth_luma_minus8,
        bit_depth_chroma_minus8: params.bit_depth_chroma_minus8,
        chroma_format_idc: params.chroma_format_idc,
        chroma_array_type: params.chroma_array_type,
        separate_colour_plane_flag: params.separate_colour_plane_flag,
        temporal_id_nesting_flag: params.temporal_id_nesting_flag,
        conformance_window_flag: params.conformance_window_flag,
        conf_win_left_offset: params.conf_win_left_offset,
        conf_win_right_offset: params.conf_win_right_offset,
        conf_win_top_offset: params.conf_win_top_offset,
        conf_win_bottom_offset: params.conf_win_bottom_offset,
        profile_tier_level: ptl.clone(),
        vps_profile_tier_level: params
            .vps
            .as_ref()
            .map(|vps| vps.profile_tier_level.clone()),
        log2_max_pic_order_cnt_lsb_minus4: params.log2_max_pic_order_cnt_lsb_minus4,
        max_sub_layers_minus1: params.max_sub_layers_minus1,
        sub_layer_ordering_info_present_flag: params.sub_layer_ordering_info_present_flag,
        max_dec_pic_buffering_minus1: params.max_dec_pic_buffering_minus1,
        max_num_reorder_pics: params.max_num_reorder_pics,
        max_latency_increase_plus1: params.max_latency_increase_plus1,
        log2_min_luma_coding_block_size_minus3: params.log2_min_luma_coding_block_size_minus3,
        log2_diff_max_min_luma_coding_block_size: params.log2_diff_max_min_luma_coding_block_size,
        log2_min_luma_transform_block_size_minus2: params.log2_min_luma_transform_block_size_minus2,
        log2_diff_max_min_luma_transform_block_size: params
            .log2_diff_max_min_luma_transform_block_size,
        max_transform_hierarchy_depth_inter: params.max_transform_hierarchy_depth_inter,
        max_transform_hierarchy_depth_intra: params.max_transform_hierarchy_depth_intra,
        amp_enabled_flag: params.amp_enabled_flag,
        sample_adaptive_offset_enabled_flag: params.sample_adaptive_offset_enabled_flag,
        pcm_enabled_flag: params.pcm_enabled_flag,
        pcm_sample_bit_depth_luma_minus1: params.pcm_sample_bit_depth_luma_minus1,
        pcm_sample_bit_depth_chroma_minus1: params.pcm_sample_bit_depth_chroma_minus1,
        log2_min_pcm_luma_coding_block_size_minus3: params
            .log2_min_pcm_luma_coding_block_size_minus3,
        log2_diff_max_min_pcm_luma_coding_block_size: params
            .log2_diff_max_min_pcm_luma_coding_block_size,
        pcm_loop_filter_disabled_flag: params.pcm_loop_filter_disabled_flag,
        temporal_mvp_enabled_flag: params.temporal_mvp_enabled_flag,
        strong_intra_smoothing_enabled_flag: params.strong_intra_smoothing_enabled_flag,
        extension_present_flag: params.extension_present_flag,
        scc_extension_flag: params.scc_extension_flag,
        range_extension: params.range_extension.clone(),
        scc_extension: params.scc_extension.clone(),
        vui: params.vui.clone(),
        scaling_list_enabled_flag: params.scaling_list_enabled_flag,
        scaling_list_data_present_flag: params.scaling_list_data_present_flag,
        scaling_lists: params.scaling_lists.clone(),
        num_short_term_ref_pic_sets: params.num_short_term_ref_pic_sets,
        short_term_ref_pic_sets: params.short_term_ref_pic_sets.clone(),
        long_term_ref_pics_present_flag: params.long_term_ref_pics_present_flag,
        num_long_term_ref_pics_sps: params.num_long_term_ref_pics_sps,
        lt_ref_pic_poc_lsb_sps: params.lt_ref_pic_poc_lsb_sps.clone(),
        used_by_curr_pic_lt_sps_flag: params.used_by_curr_pic_lt_sps_flag.clone(),
        pps: pps_fingerprint(params),
    }
}

/// `general_profile_idc` (raw PTL value) to `StdVideoH265ProfileIdc`; only the
/// profiles an 8-bit/10-bit 4:2:0 or 4:4:4 stream can carry are mirrored: Main,
/// Main 10, and Format Range Extensions (4 — the profile an 8-/10-bit 4:4:4
/// encoder signals; the std value is 4 in ash's `StdVideoH265ProfileIdc` table).
/// Still Picture (3) and SCC Extensions (9) keep refusing visibly.
fn std_profile_idc(general_profile_idc: u8) -> Option<u32> {
    Some(match general_profile_idc {
        1 => vk::native::StdVideoH265ProfileIdc_STD_VIDEO_H265_PROFILE_IDC_MAIN,
        2 => vk::native::StdVideoH265ProfileIdc_STD_VIDEO_H265_PROFILE_IDC_MAIN_10,
        4 => vk::native::StdVideoH265ProfileIdc_STD_VIDEO_H265_PROFILE_IDC_FORMAT_RANGE_EXTENSIONS,
        _ => return None,
    })
}

/// `general_level_idc` (raw PTL value, e.g. 123 for level 4.1) to the `StdVideoH265LevelIdc`
/// ordinal the std structs carry.
fn std_level_idc(general_level_idc: u32) -> Option<u32> {
    Some(match general_level_idc {
        30 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_1_0,
        60 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_2_0,
        63 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_2_1,
        90 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_3_0,
        93 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_3_1,
        120 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_4_0,
        123 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_4_1,
        150 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_5_0,
        153 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_5_1,
        156 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_5_2,
        180 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_6_0,
        183 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_6_1,
        186 => vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_6_2,
        _ => return None,
    })
}

fn clamp_u16(value: u32) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

fn clamp_u8_u32(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

fn clamp_u8_i32(value: i32) -> u8 {
    u8::try_from(value).unwrap_or(if value < 0 { 0 } else { u8::MAX })
}

fn clamp_i8(value: i32) -> i8 {
    i8::try_from(value).unwrap_or(if value < 0 { i8::MIN } else { i8::MAX })
}

/// The `StdVideoH265ProfileTierLevel` for a parsed PTL: the std struct carries only the
/// general profile/level (sub-layer PTL stays in the parser mirror). A non-zero
/// `general_profile_space` has no std equivalent and refuses.
fn to_std_ptl(ptl: &HevcProfileTierLevel) -> Result<StdVideoH265ProfileTierLevel> {
    if ptl.general_profile_space != 0 {
        return bad("HEVC general_profile_space is not 0 (no StdVideoH265 equivalent)");
    }
    let profile_idc =
        std_profile_idc(ptl.general_profile_idc).ok_or(VkHevcDecodeError::BadParams(
            "HEVC general_profile_idc has no StdVideoH265 equivalent in this phase",
        ))?;
    let level_idc = std_level_idc(ptl.general_level_idc).ok_or(VkHevcDecodeError::BadParams(
        "HEVC general_level_idc has no StdVideoH265 equivalent",
    ))?;
    let mut flags = unsafe { std::mem::zeroed::<StdVideoH265ProfileTierLevelFlags>() };
    flags.set_general_tier_flag(u32::from(ptl.general_tier_flag));
    flags.set_general_progressive_source_flag(u32::from(ptl.general_progressive_source_flag));
    flags.set_general_interlaced_source_flag(u32::from(ptl.general_interlaced_source_flag));
    flags.set_general_non_packed_constraint_flag(u32::from(ptl.general_non_packed_constraint_flag));
    flags.set_general_frame_only_constraint_flag(u32::from(ptl.general_frame_only_constraint_flag));
    Ok(StdVideoH265ProfileTierLevel {
        flags,
        general_profile_idc: profile_idc,
        general_level_idc: level_idc,
    })
}

/// The SPS decoded-picture-buffer manager from the SPS sub-layer arrays.
fn sps_dec_pic_buf_mgr(params: &HevcParams) -> StdVideoH265DecPicBufMgr {
    StdVideoH265DecPicBufMgr {
        max_latency_increase_plus1: params.max_latency_increase_plus1.map(u32::from),
        max_dec_pic_buffering_minus1: params.max_dec_pic_buffering_minus1,
        max_num_reorder_pics: params.max_num_reorder_pics,
    }
}

/// The VPS decoded-picture-buffer manager from the VPS sub-layer arrays (the parser
/// mirror widens these to `u32`; the std arrays are the SPS shapes).
fn vps_dec_pic_buf_mgr(vps: &HevcVpsParams) -> StdVideoH265DecPicBufMgr {
    let to_u8 = |values: &[u32; 7]| {
        let mut out = [0u8; 7];
        for (slot, &value) in out.iter_mut().zip(values.iter()) {
            *slot = u8::try_from(value).unwrap_or(u8::MAX);
        }
        out
    };
    StdVideoH265DecPicBufMgr {
        max_latency_increase_plus1: vps.max_latency_increase_plus1,
        max_dec_pic_buffering_minus1: to_u8(&vps.max_dec_pic_buffering_minus1),
        max_num_reorder_pics: to_u8(&vps.max_num_reorder_pics),
    }
}

/// Resolved scaling lists into the std shape: DC coefficients are stored +8 (the parser
/// mirror keeps the signalled `minus8` values), and the 32x32 size has two lists in the
/// std struct. cros stores those two at matrixId 0 and 3 (its `size_id == 3` loop
/// steps matrixId by 3 and never writes slot 1), so the std lists take slots [0]
/// and [3] — reading [1] would hand the driver a zero chroma 32x32 list.
fn to_std_scaling_lists(lists: &HevcScalingLists) -> StdVideoH265ScalingLists {
    let dc16 = lists
        .scaling_list_dc_coef_minus8_16x16
        .map(|value| clamp_u8_i32(i32::from(value) + 8));
    let dc32 = [0usize, 3]
        .map(|slot| clamp_u8_i32(i32::from(lists.scaling_list_dc_coef_minus8_32x32[slot]) + 8));
    let mut list32 = [[0u8; 64]; 2];
    list32[0] = lists.scaling_list_32x32[0];
    list32[1] = lists.scaling_list_32x32[3];
    StdVideoH265ScalingLists {
        ScalingList4x4: lists.scaling_list_4x4,
        ScalingList8x8: lists.scaling_list_8x8,
        ScalingList16x16: lists.scaling_list_16x16,
        ScalingList32x32: list32,
        ScalingListDCCoef16x16: dc16,
        ScalingListDCCoef32x32: dc32,
    }
}

/// The `delta_poc_s*_minus1` syntax values for a resolved set's cumulative deltas:
/// consecutive differences minus one (spec §7.4.8 derivation inverted). A non-monotonic
/// resolved set (parser bug or crafted stream) refuses instead of wrapping.
fn delta_poc_minus1s(deltas: &[i32], positive: bool) -> Result<Vec<u16>> {
    let mut out = Vec::with_capacity(deltas.len());
    let mut prev = 0i32;
    for &delta in deltas {
        let step = if positive {
            delta.checked_sub(prev)
        } else {
            prev.checked_sub(delta)
        };
        let Some(step) = step else {
            return bad("HEVC short-term RPS deltas overflow i32");
        };
        if step < 1 || step > i32::from(u16::MAX) + 1 {
            return bad("HEVC short-term RPS deltas are not strictly monotonic (cannot encode)");
        }
        out.push((step - 1) as u16);
        prev = delta;
    }
    Ok(out)
}

/// One resolved `HevcShortTermRefPicSet` into its std shape: the resolved
/// cumulative deltas as explicit `delta_poc_s*_minus1` differences and the
/// derived-entry used masks for every set; for an inter-predicted set the
/// reconstructed per-reference `used_by_curr_pic_flag`/`use_delta_flag`
/// bitmasks over the referenced set's positions (§7.4.8) replace the unified
/// derived-entry used mask (see the module header). A predicted set without
/// consistent mirror flags, an explicit set carrying stray reference flags,
/// or any mask bit past the std `u16` masks refuses `BadParams`.
fn to_std_short_term_ref_set(
    src: &HevcShortTermRefPicSet,
) -> Result<StdVideoH265ShortTermRefPicSet> {
    let num_negative = usize::from(src.num_negative_pics);
    let num_positive = usize::from(src.num_positive_pics);
    if num_negative > 16 || num_positive > 16 {
        return bad("HEVC short-term RPS entry count exceeds the StdVideoH265 arrays");
    }
    if src.delta_poc_s0.len() != num_negative
        || src.delta_poc_s1.len() != num_positive
        || src.used_by_curr_pic_s0.len() != num_negative
        || src.used_by_curr_pic_s1.len() != num_positive
    {
        return bad("HEVC short-term RPS mirror vectors disagree with its entry counts");
    }
    // Builds a std `u16` bitmask from per-entry flags, refusing any set bit
    // at an index the mask cannot carry instead of truncating it away.
    let to_mask = |flags: &[bool], what: &'static str| -> Result<u16> {
        let mut mask: u32 = 0;
        for (index, &set) in flags.iter().enumerate() {
            if set {
                if index >= 16 {
                    return bad(what);
                }
                mask |= 1 << index;
            }
        }
        Ok(mask as u16)
    };
    let (use_delta_flag, used_by_curr_pic_flag) = if src.inter_ref_pic_set_prediction_flag {
        if src.use_delta_flag.is_empty()
            || src.use_delta_flag.len() != src.used_by_curr_pic_flag.len()
        {
            return bad(
                "HEVC inter-predicted short-term RPS mirror flags are missing or \
                 inconsistent (cannot build the StdVideoH265 set)",
            );
        }
        (
            to_mask(
                &src.use_delta_flag,
                "HEVC inter-predicted short-term RPS use_delta_flag exceeds the \
                 StdVideoH265 u16 bitmask",
            )?,
            to_mask(
                &src.used_by_curr_pic_flag,
                "HEVC inter-predicted short-term RPS used_by_curr_pic_flag exceeds \
                 the StdVideoH265 u16 bitmask",
            )?,
        )
    } else {
        if !src.use_delta_flag.is_empty() || !src.used_by_curr_pic_flag.is_empty() {
            return bad(
                "HEVC explicit short-term RPS carries stray per-reference flags \
                 (cannot build the StdVideoH265 set)",
            );
        }
        // Unified derived-entry mask: negatives low, positives above them.
        let mut unified = vec![false; num_negative + num_positive];
        for (index, &used) in src.used_by_curr_pic_s0.iter().enumerate() {
            unified[index] = used;
        }
        for (index, &used) in src.used_by_curr_pic_s1.iter().enumerate() {
            unified[num_negative + index] = used;
        }
        (
            0,
            to_mask(
                &unified,
                "HEVC short-term RPS used_by_curr_pic_flag exceeds the \
                 StdVideoH265 u16 bitmask",
            )?,
        )
    };
    let mut flags = unsafe { std::mem::zeroed::<StdVideoH265ShortTermRefPicSetFlags>() };
    flags.set_inter_ref_pic_set_prediction_flag(u32::from(src.inter_ref_pic_set_prediction_flag));
    flags.set_delta_rps_sign(u32::from(src.delta_rps_sign));
    let mut std_set = StdVideoH265ShortTermRefPicSet {
        flags,
        delta_idx_minus1: u32::from(src.delta_idx_minus1),
        use_delta_flag,
        abs_delta_rps_minus1: src.abs_delta_rps_minus1,
        used_by_curr_pic_flag,
        used_by_curr_pic_s0_flag: 0,
        used_by_curr_pic_s1_flag: 0,
        reserved1: 0,
        reserved2: 0,
        reserved3: 0,
        num_negative_pics: src.num_negative_pics,
        num_positive_pics: src.num_positive_pics,
        delta_poc_s0_minus1: [0; 16],
        delta_poc_s1_minus1: [0; 16],
    };
    for (index, &used) in src.used_by_curr_pic_s0.iter().enumerate() {
        if used {
            std_set.used_by_curr_pic_s0_flag |= 1 << index;
        }
    }
    for (index, &used) in src.used_by_curr_pic_s1.iter().enumerate() {
        if used {
            std_set.used_by_curr_pic_s1_flag |= 1 << index;
        }
    }
    for (index, value) in delta_poc_minus1s(&src.delta_poc_s0, false)?
        .iter()
        .enumerate()
    {
        std_set.delta_poc_s0_minus1[index] = *value;
    }
    for (index, value) in delta_poc_minus1s(&src.delta_poc_s1, true)?
        .iter()
        .enumerate()
    {
        std_set.delta_poc_s1_minus1[index] = *value;
    }
    Ok(std_set)
}

/// The SPS long-term set into its std shape (used-flag bitmask + LSB array
/// over the first `num_long_term_ref_pics_sps` entries). A count past the std
/// 32-entry arrays, or mirror arrays shorter than that count, refuses
/// `BadParams` — parser-built params trim both arrays to the count.
fn to_std_long_term_sps(params: &HevcParams) -> Result<StdVideoH265LongTermRefPicsSps> {
    let count = usize::from(params.num_long_term_ref_pics_sps);
    if count > 32 {
        return bad("HEVC SPS long-term reference count exceeds the StdVideoH265 array");
    }
    if params.lt_ref_pic_poc_lsb_sps.len() < count
        || params.used_by_curr_pic_lt_sps_flag.len() < count
    {
        return bad("HEVC SPS long-term arrays are shorter than num_long_term_ref_pics_sps");
    }
    let mut used_mask: u32 = 0;
    for (index, &used) in params
        .used_by_curr_pic_lt_sps_flag
        .iter()
        .take(count)
        .enumerate()
    {
        if used {
            used_mask |= 1 << index;
        }
    }
    let mut lsb = [0u32; 32];
    for (slot, &value) in lsb
        .iter_mut()
        .zip(params.lt_ref_pic_poc_lsb_sps.iter().take(count))
    {
        *slot = value;
    }
    Ok(StdVideoH265LongTermRefPicsSps {
        used_by_curr_pic_lt_sps_flag: used_mask,
        lt_ref_pic_poc_lsb_sps: lsb,
    })
}

/// The SPS palette predictor initializer entries into their std shape
/// (`[[u16; 128]; 3]`): the first `num_palette_predictor_initializer_minus1 + 1`
/// entries per component, zero elsewhere. An entry past the std `u16` range
/// or a count past the 128-entry arrays refuses `BadParams` (parser-built
/// counts are bounded by `palette_max_size + delta` in cros already).
fn to_std_sps_palette(ext: &HevcSpsSccExtension) -> Result<StdVideoH265PredictorPaletteEntries> {
    let count = usize::from(ext.num_palette_predictor_initializer_minus1) + 1;
    if count > 128 {
        return bad("HEVC SPS palette predictor initializer count exceeds the StdVideoH265 array");
    }
    let mut entries = [[0u16; 128]; 3];
    for (component, slot) in entries.iter_mut().enumerate() {
        for (index, &value) in ext.palette_predictor_initializer[component][..count]
            .iter()
            .enumerate()
        {
            *slot.get_mut(index).expect("count checked against 128") = u16::try_from(value)
                .map_err(|_| {
                    VkHevcDecodeError::BadParams(
                        "HEVC SPS palette predictor initializer entry exceeds the \
                         StdVideoH265 u16 entries",
                    )
                })?;
        }
    }
    Ok(StdVideoH265PredictorPaletteEntries {
        PredictorPaletteEntries: entries,
    })
}

/// The PPS palette predictor initializer entries into their std shape: the
/// first `num_palette_predictor_initializers` entries per component (cros
/// stores `u8`, so every entry fits the std `u16` shape; a count past the
/// 128-entry arrays refuses `BadParams`).
fn to_std_pps_palette(ext: &HevcPpsSccExtension) -> Result<StdVideoH265PredictorPaletteEntries> {
    let count = usize::from(ext.num_palette_predictor_initializers);
    if count > 128 {
        return bad("HEVC PPS palette predictor initializer count exceeds the StdVideoH265 array");
    }
    let mut entries = [[0u16; 128]; 3];
    for (component, slot) in entries.iter_mut().enumerate() {
        for (index, &value) in ext.palette_predictor_initializer[component][..count]
            .iter()
            .enumerate()
        {
            slot[index] = u16::from(value);
        }
    }
    Ok(StdVideoH265PredictorPaletteEntries {
        PredictorPaletteEntries: entries,
    })
}

/// The SPS VUI scalars into the std shape. HRD parameter sets stay in the parser
/// mirror, so the HRD present flag stays clear (the H.264 path's treatment).
fn to_std_vui(vui: &HevcVuiParams) -> StdVideoH265SequenceParameterSetVui {
    let mut flags = unsafe { std::mem::zeroed::<StdVideoH265SpsVuiFlags>() };
    flags.set_aspect_ratio_info_present_flag(u32::from(vui.aspect_ratio_info_present_flag));
    flags.set_overscan_info_present_flag(u32::from(vui.overscan_info_present_flag));
    flags.set_overscan_appropriate_flag(u32::from(vui.overscan_appropriate_flag));
    flags.set_video_signal_type_present_flag(u32::from(vui.video_signal_type_present_flag));
    flags.set_video_full_range_flag(u32::from(vui.video_full_range_flag));
    flags.set_colour_description_present_flag(u32::from(vui.colour_description_present_flag));
    flags.set_chroma_loc_info_present_flag(u32::from(vui.chroma_loc_info_present_flag));
    flags.set_neutral_chroma_indication_flag(u32::from(vui.neutral_chroma_indication_flag));
    flags.set_field_seq_flag(u32::from(vui.field_seq_flag));
    flags.set_frame_field_info_present_flag(u32::from(vui.frame_field_info_present_flag));
    flags.set_default_display_window_flag(u32::from(vui.default_display_window_flag));
    flags.set_vui_timing_info_present_flag(u32::from(vui.timing_info_present_flag));
    flags.set_vui_poc_proportional_to_timing_flag(u32::from(vui.poc_proportional_to_timing_flag));
    // vui_hrd_parameters_present_flag stays clear: the HRD sets are not mirrored.
    flags.set_bitstream_restriction_flag(u32::from(vui.bitstream_restriction_flag));
    flags.set_tiles_fixed_structure_flag(u32::from(vui.tiles_fixed_structure_flag));
    flags.set_motion_vectors_over_pic_boundaries_flag(u32::from(
        vui.motion_vectors_over_pic_boundaries_flag,
    ));
    flags.set_restricted_ref_pic_lists_flag(u32::from(vui.restricted_ref_pic_lists_flag));
    StdVideoH265SequenceParameterSetVui {
        flags,
        aspect_ratio_idc: vui.aspect_ratio_idc,
        sar_width: clamp_u16(vui.sar_width),
        sar_height: clamp_u16(vui.sar_height),
        video_format: vui.video_format,
        colour_primaries: clamp_u8_u32(vui.colour_primaries),
        transfer_characteristics: clamp_u8_u32(vui.transfer_characteristics),
        matrix_coeffs: clamp_u8_u32(vui.matrix_coeffs),
        chroma_sample_loc_type_top_field: clamp_u8_u32(vui.chroma_sample_loc_type_top_field),
        chroma_sample_loc_type_bottom_field: clamp_u8_u32(vui.chroma_sample_loc_type_bottom_field),
        reserved1: 0,
        reserved2: 0,
        def_disp_win_left_offset: clamp_u16(vui.def_disp_win_left_offset),
        def_disp_win_right_offset: clamp_u16(vui.def_disp_win_right_offset),
        def_disp_win_top_offset: clamp_u16(vui.def_disp_win_top_offset),
        def_disp_win_bottom_offset: clamp_u16(vui.def_disp_win_bottom_offset),
        vui_num_units_in_tick: vui.num_units_in_tick,
        vui_time_scale: vui.time_scale,
        vui_num_ticks_poc_diff_one_minus1: vui.num_ticks_poc_diff_one_minus1,
        min_spatial_segmentation_idc: clamp_u16(vui.min_spatial_segmentation_idc),
        reserved3: 0,
        max_bytes_per_pic_denom: clamp_u8_u32(vui.max_bytes_per_pic_denom),
        max_bits_per_min_cu_denom: clamp_u8_u32(vui.max_bits_per_min_cu_denom),
        log2_max_mv_length_horizontal: clamp_u8_u32(vui.log2_max_mv_length_horizontal),
        log2_max_mv_length_vertical: clamp_u8_u32(vui.log2_max_mv_length_vertical),
        pHrdParameters: ptr::null(),
    }
}

/// The VPS/PPS/SPS session data in `Std*` shapes, owned stably behind a `Box` so the raw
/// pointers inside the structs stay valid for the session's life. Pointers are fixed up
/// once by [`OwnedStdHevcParams::fixup`].
struct OwnedStdHevcParams {
    vps: Option<StdVideoH265VideoParameterSet>,
    sps: StdVideoH265SequenceParameterSet,
    pps: StdVideoH265PictureParameterSet,
    ptl: StdVideoH265ProfileTierLevel,
    /// The VPS's own signalled PTL, mirrored independently of the SPS PTL
    /// (inline in this `Box`, so its fixed-up pointer is stable like `ptl`).
    vps_ptl: Option<StdVideoH265ProfileTierLevel>,
    mgr_sps: StdVideoH265DecPicBufMgr,
    mgr_vps: Option<StdVideoH265DecPicBufMgr>,
    sps_lists: Option<StdVideoH265ScalingLists>,
    pps_lists: Option<StdVideoH265ScalingLists>,
    short_term_sets: Vec<StdVideoH265ShortTermRefPicSet>,
    long_term: Option<StdVideoH265LongTermRefPicsSps>,
    vui: Option<StdVideoH265SequenceParameterSetVui>,
    sps_palette: Option<StdVideoH265PredictorPaletteEntries>,
    pps_palette: Option<StdVideoH265PredictorPaletteEntries>,
}

/// Whether the SPS signalled short-term RPS count matches the resolved sets
/// handed to the driver, and stays within the spec's 32-set range: a count
/// naming sets the array does not carry (or the reverse) is invalid input to
/// the driver, exactly the contract `vk_decode::poc_offsets_valid` enforces
/// for the H.264 SPS arrays (a null/short array with a nonzero count is
/// refused by the driver or read out of bounds). Pure.
fn hevc_short_term_sets_valid(num_short_term_ref_pic_sets: u8, sets_len: usize) -> bool {
    u32::from(num_short_term_ref_pic_sets) <= 32
        && sets_len == usize::from(num_short_term_ref_pic_sets)
}

impl OwnedStdHevcParams {
    /// Mirrors `params` (VPS/SPS/PPS) into the `Std*` structs. Refusals name the exact
    /// field that cannot be represented at the stage that needs it.
    fn build(params: &HevcParams) -> Result<Box<Self>> {
        if !hevc_short_term_sets_valid(
            params.num_short_term_ref_pic_sets,
            params.short_term_ref_pic_sets.len(),
        ) {
            return bad("SPS short-term reference picture sets do not match \
                 num_short_term_ref_pic_sets (StdVideoH265SequenceParameterSet \
                 would name sets pShortTermRefPicSet does not carry)");
        }
        let ptl = to_std_ptl(&params.profile_tier_level)?;
        let mgr_sps = sps_dec_pic_buf_mgr(params);
        // Scaling lists ride along only when the bitstream signals their data (the
        // parser's resolved lists); absent data keeps null pointers (driver defaults).
        let sps_lists = params
            .scaling_list_data_present_flag
            .then(|| to_std_scaling_lists(&params.scaling_lists));
        // The PPS pointer stays null while `pps_scaling_list_data_present_flag`
        // is clear, even when the SPS signals lists: the driver then applies
        // the SPS lists itself, instead of a duplicate PPS copy under a clear flag.
        let pps_lists = params
            .pps_scaling_list_data_present_flag
            .then(|| to_std_scaling_lists(&params.pps_scaling_lists));
        let mut short_term_sets = Vec::with_capacity(params.short_term_ref_pic_sets.len());
        for set in &params.short_term_ref_pic_sets {
            short_term_sets.push(to_std_short_term_ref_set(set)?);
        }
        let long_term = params
            .long_term_ref_pics_present_flag
            .then(|| to_std_long_term_sps(params))
            .transpose()?;
        // Palette predictor initializers ride along exactly when the
        // corresponding present flag is set; otherwise the SPS/PPS pointers
        // stay null and the driver applies the spec zero/SPS derivation.
        let sps_palette = params
            .scc_extension
            .as_ref()
            .filter(|ext| ext.palette_predictor_initializers_present_flag)
            .map(to_std_sps_palette)
            .transpose()?;
        let pps_palette = params
            .pps_scc_extension
            .as_ref()
            .filter(|ext| ext.palette_predictor_initializers_present_flag)
            .map(to_std_pps_palette)
            .transpose()?;
        let vui = params.vui.as_ref().map(to_std_vui);
        let range = params.range_extension.as_ref();
        let scc = params.scc_extension.as_ref();
        let mut sps_flags = unsafe { std::mem::zeroed::<StdVideoH265SpsFlags>() };
        sps_flags.set_sps_temporal_id_nesting_flag(u32::from(params.temporal_id_nesting_flag));
        sps_flags.set_separate_colour_plane_flag(u32::from(params.separate_colour_plane_flag));
        sps_flags.set_conformance_window_flag(u32::from(params.conformance_window_flag));
        sps_flags.set_sps_sub_layer_ordering_info_present_flag(u32::from(
            params.sub_layer_ordering_info_present_flag,
        ));
        sps_flags.set_scaling_list_enabled_flag(u32::from(params.scaling_list_enabled_flag));
        sps_flags.set_sps_scaling_list_data_present_flag(u32::from(
            params.scaling_list_data_present_flag,
        ));
        sps_flags.set_amp_enabled_flag(u32::from(params.amp_enabled_flag));
        sps_flags.set_sample_adaptive_offset_enabled_flag(u32::from(
            params.sample_adaptive_offset_enabled_flag,
        ));
        sps_flags.set_pcm_enabled_flag(u32::from(params.pcm_enabled_flag));
        sps_flags
            .set_pcm_loop_filter_disabled_flag(u32::from(params.pcm_loop_filter_disabled_flag));
        sps_flags
            .set_long_term_ref_pics_present_flag(u32::from(params.long_term_ref_pics_present_flag));
        sps_flags.set_sps_temporal_mvp_enabled_flag(u32::from(params.temporal_mvp_enabled_flag));
        sps_flags.set_strong_intra_smoothing_enabled_flag(u32::from(
            params.strong_intra_smoothing_enabled_flag,
        ));
        sps_flags.set_vui_parameters_present_flag(u32::from(params.vui.is_some()));
        sps_flags.set_sps_extension_present_flag(u32::from(params.extension_present_flag));
        sps_flags.set_sps_range_extension_flag(u32::from(range.is_some()));
        sps_flags.set_transform_skip_rotation_enabled_flag(u32::from(
            range
                .as_ref()
                .is_some_and(|ext| ext.transform_skip_rotation_enabled_flag),
        ));
        sps_flags.set_transform_skip_context_enabled_flag(u32::from(
            range
                .as_ref()
                .is_some_and(|ext| ext.transform_skip_context_enabled_flag),
        ));
        sps_flags.set_implicit_rdpcm_enabled_flag(u32::from(
            range
                .as_ref()
                .is_some_and(|ext| ext.implicit_rdpcm_enabled_flag),
        ));
        sps_flags.set_explicit_rdpcm_enabled_flag(u32::from(
            range
                .as_ref()
                .is_some_and(|ext| ext.explicit_rdpcm_enabled_flag),
        ));
        sps_flags.set_extended_precision_processing_flag(u32::from(
            range
                .as_ref()
                .is_some_and(|ext| ext.extended_precision_processing_flag),
        ));
        sps_flags.set_intra_smoothing_disabled_flag(u32::from(
            range
                .as_ref()
                .is_some_and(|ext| ext.intra_smoothing_disabled_flag),
        ));
        sps_flags.set_high_precision_offsets_enabled_flag(u32::from(
            range
                .as_ref()
                .is_some_and(|ext| ext.high_precision_offsets_enabled_flag),
        ));
        sps_flags.set_persistent_rice_adaptation_enabled_flag(u32::from(
            range
                .as_ref()
                .is_some_and(|ext| ext.persistent_rice_adaptation_enabled_flag),
        ));
        sps_flags.set_cabac_bypass_alignment_enabled_flag(u32::from(
            range
                .as_ref()
                .is_some_and(|ext| ext.cabac_bypass_alignment_enabled_flag),
        ));
        sps_flags.set_sps_scc_extension_flag(u32::from(params.scc_extension_flag));
        sps_flags.set_sps_curr_pic_ref_enabled_flag(u32::from(
            scc.as_ref()
                .is_some_and(|ext| ext.curr_pic_ref_enabled_flag),
        ));
        sps_flags.set_palette_mode_enabled_flag(u32::from(
            scc.as_ref()
                .is_some_and(|ext| ext.palette_mode_enabled_flag),
        ));
        sps_flags.set_sps_palette_predictor_initializers_present_flag(u32::from(
            scc.as_ref()
                .is_some_and(|ext| ext.palette_predictor_initializers_present_flag),
        ));
        sps_flags.set_intra_boundary_filtering_disabled_flag(u32::from(
            scc.as_ref()
                .is_some_and(|ext| ext.intra_boundary_filtering_disabled_flag),
        ));
        let mut pps_flags = unsafe { std::mem::zeroed::<StdVideoH265PpsFlags>() };
        pps_flags.set_dependent_slice_segments_enabled_flag(u32::from(
            params.dependent_slice_segments_enabled_flag,
        ));
        pps_flags.set_output_flag_present_flag(u32::from(params.output_flag_present_flag));
        pps_flags
            .set_sign_data_hiding_enabled_flag(u32::from(params.sign_data_hiding_enabled_flag));
        pps_flags.set_cabac_init_present_flag(u32::from(params.cabac_init_present_flag));
        pps_flags.set_constrained_intra_pred_flag(u32::from(params.constrained_intra_pred_flag));
        pps_flags.set_transform_skip_enabled_flag(u32::from(params.transform_skip_enabled_flag));
        pps_flags.set_cu_qp_delta_enabled_flag(u32::from(params.cu_qp_delta_enabled_flag));
        pps_flags.set_pps_slice_chroma_qp_offsets_present_flag(u32::from(
            params.slice_chroma_qp_offsets_present_flag,
        ));
        pps_flags.set_weighted_pred_flag(u32::from(params.weighted_pred_flag));
        pps_flags.set_weighted_bipred_flag(u32::from(params.weighted_bipred_flag));
        pps_flags
            .set_transquant_bypass_enabled_flag(u32::from(params.transquant_bypass_enabled_flag));
        pps_flags.set_tiles_enabled_flag(u32::from(params.tiles_enabled_flag));
        pps_flags.set_entropy_coding_sync_enabled_flag(u32::from(
            params.entropy_coding_sync_enabled_flag,
        ));
        pps_flags.set_uniform_spacing_flag(u32::from(params.uniform_spacing_flag));
        pps_flags.set_loop_filter_across_tiles_enabled_flag(u32::from(
            params.loop_filter_across_tiles_enabled_flag,
        ));
        pps_flags.set_pps_loop_filter_across_slices_enabled_flag(u32::from(
            params.loop_filter_across_slices_enabled_flag,
        ));
        pps_flags.set_deblocking_filter_control_present_flag(u32::from(
            params.deblocking_filter_control_present_flag,
        ));
        pps_flags.set_deblocking_filter_override_enabled_flag(u32::from(
            params.deblocking_filter_override_enabled_flag,
        ));
        pps_flags.set_pps_deblocking_filter_disabled_flag(u32::from(
            params.deblocking_filter_disabled_flag,
        ));
        pps_flags.set_pps_scaling_list_data_present_flag(u32::from(
            params.pps_scaling_list_data_present_flag,
        ));
        pps_flags
            .set_lists_modification_present_flag(u32::from(params.lists_modification_present_flag));
        pps_flags.set_slice_segment_header_extension_present_flag(u32::from(
            params.slice_segment_header_extension_present_flag,
        ));
        pps_flags.set_pps_extension_present_flag(u32::from(params.pps_extension_present_flag));
        let pps_range = params.pps_range_extension.as_ref();
        let pps_scc = params.pps_scc_extension.as_ref();
        pps_flags.set_cross_component_prediction_enabled_flag(u32::from(
            pps_range
                .as_ref()
                .is_some_and(|ext| ext.cross_component_prediction_enabled_flag),
        ));
        pps_flags.set_chroma_qp_offset_list_enabled_flag(u32::from(
            pps_range
                .as_ref()
                .is_some_and(|ext| ext.chroma_qp_offset_list_enabled_flag),
        ));
        pps_flags.set_pps_curr_pic_ref_enabled_flag(u32::from(
            pps_scc
                .as_ref()
                .is_some_and(|ext| ext.curr_pic_ref_enabled_flag),
        ));
        pps_flags.set_residual_adaptive_colour_transform_enabled_flag(u32::from(
            pps_scc
                .as_ref()
                .is_some_and(|ext| ext.residual_adaptive_colour_transform_enabled_flag),
        ));
        pps_flags.set_pps_slice_act_qp_offsets_present_flag(u32::from(
            pps_scc
                .as_ref()
                .is_some_and(|ext| ext.slice_act_qp_offsets_present_flag),
        ));
        pps_flags.set_pps_palette_predictor_initializers_present_flag(u32::from(
            pps_scc
                .as_ref()
                .is_some_and(|ext| ext.palette_predictor_initializers_present_flag),
        ));
        pps_flags.set_monochrome_palette_flag(u32::from(
            pps_scc
                .as_ref()
                .is_some_and(|ext| ext.monochrome_palette_flag),
        ));
        pps_flags.set_pps_range_extension_flag(u32::from(pps_range.is_some()));
        let mut column_width = [0u16; 19];
        for (slot, &value) in column_width
            .iter_mut()
            .zip(params.column_width_minus1.iter())
        {
            *slot = clamp_u16(value);
        }
        let mut row_height = [0u16; 21];
        for (slot, &value) in row_height.iter_mut().zip(params.row_height_minus1.iter()) {
            *slot = clamp_u16(value);
        }
        let mut cb_offsets = [0i8; 6];
        let mut cr_offsets = [0i8; 6];
        if let Some(ext) = pps_range {
            for (slot, &value) in cb_offsets.iter_mut().zip(ext.cb_qp_offset_list.iter()) {
                *slot = clamp_i8(value);
            }
            for (slot, &value) in cr_offsets.iter_mut().zip(ext.cr_qp_offset_list.iter()) {
                *slot = clamp_i8(value);
            }
        }
        let vps_ptl = params
            .vps
            .as_ref()
            .map(|vps_params| to_std_ptl(&vps_params.profile_tier_level))
            .transpose()?;
        let (mgr_vps, vps) = match params.vps.as_ref() {
            Some(vps_params) => {
                let mut vps_flags = unsafe { std::mem::zeroed::<StdVideoH265VpsFlags>() };
                vps_flags.set_vps_temporal_id_nesting_flag(u32::from(
                    vps_params.temporal_id_nesting_flag,
                ));
                vps_flags.set_vps_sub_layer_ordering_info_present_flag(u32::from(
                    vps_params.sub_layer_ordering_info_present_flag,
                ));
                // vps_timing_info_present_flag / poc-proportional-to-timing stay clear:
                // those fields are not mirrored in HevcVpsParams (module header).
                let mgr = vps_dec_pic_buf_mgr(vps_params);
                let vps = StdVideoH265VideoParameterSet {
                    flags: vps_flags,
                    vps_video_parameter_set_id: vps_params.video_parameter_set_id,
                    vps_max_sub_layers_minus1: vps_params.max_sub_layers_minus1,
                    reserved1: 0,
                    reserved2: 0,
                    vps_num_units_in_tick: 0,
                    vps_time_scale: 0,
                    vps_num_ticks_poc_diff_one_minus1: 0,
                    reserved3: 0,
                    pDecPicBufMgr: ptr::null(),
                    pHrdParameters: ptr::null(),
                    pProfileTierLevel: ptr::null(),
                };
                (Some(mgr), Some(vps))
            }
            None => (None, None),
        };
        let owned = Self {
            vps,
            sps: StdVideoH265SequenceParameterSet {
                flags: sps_flags,
                chroma_format_idc: std_chroma_format_idc(params.chroma_format_idc)?,
                pic_width_in_luma_samples: params.coded_width,
                pic_height_in_luma_samples: params.coded_height,
                sps_video_parameter_set_id: params.video_parameter_set_id,
                sps_max_sub_layers_minus1: params.max_sub_layers_minus1,
                sps_seq_parameter_set_id: params.sps_id,
                bit_depth_luma_minus8: params.bit_depth_luma_minus8,
                bit_depth_chroma_minus8: params.bit_depth_chroma_minus8,
                log2_max_pic_order_cnt_lsb_minus4: params.log2_max_pic_order_cnt_lsb_minus4,
                log2_min_luma_coding_block_size_minus3: params
                    .log2_min_luma_coding_block_size_minus3,
                log2_diff_max_min_luma_coding_block_size: params
                    .log2_diff_max_min_luma_coding_block_size,
                log2_min_luma_transform_block_size_minus2: params
                    .log2_min_luma_transform_block_size_minus2,
                log2_diff_max_min_luma_transform_block_size: params
                    .log2_diff_max_min_luma_transform_block_size,
                max_transform_hierarchy_depth_inter: params.max_transform_hierarchy_depth_inter,
                max_transform_hierarchy_depth_intra: params.max_transform_hierarchy_depth_intra,
                num_short_term_ref_pic_sets: params.num_short_term_ref_pic_sets,
                num_long_term_ref_pics_sps: params.num_long_term_ref_pics_sps,
                pcm_sample_bit_depth_luma_minus1: params.pcm_sample_bit_depth_luma_minus1,
                pcm_sample_bit_depth_chroma_minus1: params.pcm_sample_bit_depth_chroma_minus1,
                log2_min_pcm_luma_coding_block_size_minus3: params
                    .log2_min_pcm_luma_coding_block_size_minus3,
                log2_diff_max_min_pcm_luma_coding_block_size: params
                    .log2_diff_max_min_pcm_luma_coding_block_size,
                reserved1: 0,
                reserved2: 0,
                palette_max_size: scc.as_ref().map_or(0, |ext| ext.palette_max_size),
                delta_palette_max_predictor_size: scc
                    .map_or(0, |ext| ext.delta_palette_max_predictor_size),
                motion_vector_resolution_control_idc: scc
                    .map_or(0, |ext| ext.motion_vector_resolution_control_idc),
                sps_num_palette_predictor_initializers_minus1: scc
                    .map_or(0, |ext| ext.num_palette_predictor_initializer_minus1),
                conf_win_left_offset: params.conf_win_left_offset,
                conf_win_right_offset: params.conf_win_right_offset,
                conf_win_top_offset: params.conf_win_top_offset,
                conf_win_bottom_offset: params.conf_win_bottom_offset,
                pProfileTierLevel: ptr::null(),
                pDecPicBufMgr: ptr::null(),
                pScalingLists: ptr::null(),
                pShortTermRefPicSet: ptr::null(),
                pLongTermRefPicsSps: ptr::null(),
                pSequenceParameterSetVui: ptr::null(),
                pPredictorPaletteEntries: ptr::null(),
            },
            pps: StdVideoH265PictureParameterSet {
                flags: pps_flags,
                pps_pic_parameter_set_id: params.pps_id,
                pps_seq_parameter_set_id: params.sps_id,
                sps_video_parameter_set_id: params.video_parameter_set_id,
                num_extra_slice_header_bits: params.num_extra_slice_header_bits,
                num_ref_idx_l0_default_active_minus1: params.num_ref_idx_l0_default_active_minus1,
                num_ref_idx_l1_default_active_minus1: params.num_ref_idx_l1_default_active_minus1,
                init_qp_minus26: params.init_qp_minus26,
                diff_cu_qp_delta_depth: params.diff_cu_qp_delta_depth,
                pps_cb_qp_offset: params.cb_qp_offset,
                pps_cr_qp_offset: params.cr_qp_offset,
                pps_beta_offset_div2: params.beta_offset_div2,
                pps_tc_offset_div2: params.tc_offset_div2,
                log2_parallel_merge_level_minus2: params.log2_parallel_merge_level_minus2,
                log2_max_transform_skip_block_size_minus2: pps_range.as_ref().map_or(0, |ext| {
                    clamp_u8_u32(ext.log2_max_transform_skip_block_size_minus2)
                }),
                diff_cu_chroma_qp_offset_depth: pps_range
                    .as_ref()
                    .map_or(0, |ext| clamp_u8_u32(ext.diff_cu_chroma_qp_offset_depth)),
                chroma_qp_offset_list_len_minus1: pps_range
                    .as_ref()
                    .map_or(0, |ext| clamp_u8_u32(ext.chroma_qp_offset_list_len_minus1)),
                cb_qp_offset_list: cb_offsets,
                cr_qp_offset_list: cr_offsets,
                log2_sao_offset_scale_luma: pps_range
                    .map_or(0, |ext| clamp_u8_u32(ext.log2_sao_offset_scale_luma)),
                log2_sao_offset_scale_chroma: pps_range
                    .as_ref()
                    .map_or(0, |ext| clamp_u8_u32(ext.log2_sao_offset_scale_chroma)),
                pps_act_y_qp_offset_plus5: pps_scc
                    .as_ref()
                    .map_or(0, |ext| ext.act_y_qp_offset_plus5),
                pps_act_cb_qp_offset_plus5: pps_scc
                    .as_ref()
                    .map_or(0, |ext| ext.act_cb_qp_offset_plus5),
                pps_act_cr_qp_offset_plus3: pps_scc
                    .as_ref()
                    .map_or(0, |ext| ext.act_cr_qp_offset_plus3),
                pps_num_palette_predictor_initializers: pps_scc
                    .map_or(0, |ext| ext.num_palette_predictor_initializers),
                luma_bit_depth_entry_minus8: pps_scc
                    .map_or(0, |ext| ext.luma_bit_depth_entry_minus8),
                chroma_bit_depth_entry_minus8: pps_scc
                    .map_or(0, |ext| ext.chroma_bit_depth_entry_minus8),
                num_tile_columns_minus1: params.num_tile_columns_minus1,
                num_tile_rows_minus1: params.num_tile_rows_minus1,
                reserved1: 0,
                reserved2: 0,
                column_width_minus1: column_width,
                row_height_minus1: row_height,
                reserved3: 0,
                pScalingLists: ptr::null(),
                pPredictorPaletteEntries: ptr::null(),
            },
            ptl,
            vps_ptl,
            mgr_sps,
            mgr_vps,
            sps_lists,
            pps_lists,
            short_term_sets,
            long_term,
            vui,
            sps_palette,
            pps_palette,
        };
        // Box first, fix up second: the internal pointers must address the boxed
        // allocation, never the stack local they were built in.
        let mut boxed = Box::new(owned);
        boxed.fixup();
        Ok(boxed)
    }

    /// Points the SPS/PPS/VPS pointers at this struct's own fields. Call once the struct
    /// is behind its final `Box` (the box move is what stability rests on; the
    /// short-term-set vector's heap buffer does not move with the box).
    fn fixup(&mut self) {
        self.sps.pProfileTierLevel = ptr::from_ref(&self.ptl);
        self.sps.pDecPicBufMgr = ptr::from_ref(&self.mgr_sps);
        self.sps.pScalingLists = self.sps_lists.as_ref().map_or(ptr::null(), ptr::from_ref);
        self.sps.pShortTermRefPicSet = if self.short_term_sets.is_empty() {
            ptr::null()
        } else {
            self.short_term_sets.as_ptr()
        };
        self.sps.pLongTermRefPicsSps = self.long_term.as_ref().map_or(ptr::null(), ptr::from_ref);
        self.sps.pSequenceParameterSetVui = self.vui.as_ref().map_or(ptr::null(), ptr::from_ref);
        self.sps.pPredictorPaletteEntries =
            self.sps_palette.as_ref().map_or(ptr::null(), ptr::from_ref);
        self.pps.pScalingLists = self.pps_lists.as_ref().map_or(ptr::null(), ptr::from_ref);
        self.pps.pPredictorPaletteEntries =
            self.pps_palette.as_ref().map_or(ptr::null(), ptr::from_ref);
        if let (Some(vps), Some(mgr)) = (self.vps.as_mut(), self.mgr_vps.as_ref()) {
            vps.pDecPicBufMgr = ptr::from_ref(mgr);
            // The VPS struct carries the VPS's own signalled PTL, mirrored
            // independently of the SPS PTL (encoders usually signal identical
            // values in both, but nothing here assumes it).
            vps.pProfileTierLevel = self.vps_ptl.as_ref().map_or(ptr::null(), ptr::from_ref);
        }
    }
}

/// Maps HEVC SPS `chroma_format_idc` (`0..=3`) to `StdVideoH265ChromaFormatIdc`.
fn std_chroma_format_idc(chroma_format_idc: u8) -> Result<vk::native::StdVideoH265ChromaFormatIdc> {
    match chroma_format_idc {
        0 => {
            Ok(vk::native::StdVideoH265ChromaFormatIdc_STD_VIDEO_H265_CHROMA_FORMAT_IDC_MONOCHROME)
        }
        1 => Ok(vk::native::StdVideoH265ChromaFormatIdc_STD_VIDEO_H265_CHROMA_FORMAT_IDC_420),
        2 => Ok(vk::native::StdVideoH265ChromaFormatIdc_STD_VIDEO_H265_CHROMA_FORMAT_IDC_422),
        3 => Ok(vk::native::StdVideoH265ChromaFormatIdc_STD_VIDEO_H265_CHROMA_FORMAT_IDC_444),
        _ => bad("HEVC chroma_format_idc is out of range (expected 0..=3)"),
    }
}

/// The `VkVideoProfileInfoKHR` (+ usage-hints and H.265 chain) for `params`:
/// the SPS chroma (4:2:0 or 4:4:4 — the caps/format queries then only answer
/// with formats of that chroma, and the shared pick requires the two-plane
/// format of it), the SPS depths (8 or 10 bits), the PTL's general profile.
/// Returns the usage-hints struct alongside so every caller keeps the whole
/// chain alive: chain them (then the usage struct) via
/// `profile.push_next(&mut usage).push_next(&mut h265_profile)`, mirroring the
/// H.264 session (`vk_decode::video_profile`).
fn video_profile_hevc(
    params: &HevcParams,
) -> Result<(
    vk::VideoProfileInfoKHR<'static>,
    vk::VideoDecodeUsageInfoKHR<'static>,
    vk::VideoDecodeH265ProfileInfoKHR<'static>,
)> {
    let profile_idc = std_profile_idc(params.profile_tier_level.general_profile_idc).ok_or(
        VkHevcDecodeError::BadParams(
            "HEVC general_profile_idc has no StdVideoH265 equivalent in this phase",
        ),
    )?;
    let depth = |minus8: u8| match minus8 {
        0 => Ok(vk::VideoComponentBitDepthFlagsKHR::TYPE_8),
        2 => Ok(vk::VideoComponentBitDepthFlagsKHR::TYPE_10),
        _ => bad("only 8- or 10-bit 4:2:0/4:4:4 HEVC opens in the native Vulkan session"),
    };
    let subsampling = match params.chroma_format_idc {
        1 => vk::VideoChromaSubsamplingFlagsKHR::TYPE_420,
        3 => vk::VideoChromaSubsamplingFlagsKHR::TYPE_444,
        _ => {
            return bad(
                "only 4:2:0 or 4:4:4 HEVC opens in the native Vulkan session \
                 (4:2:2 and mono are refused here)",
            );
        }
    };
    Ok((
        vk::VideoProfileInfoKHR::default()
            .video_codec_operation(vk::VideoCodecOperationFlagsKHR::DECODE_H265)
            .chroma_subsampling(subsampling)
            .luma_bit_depth(depth(params.bit_depth_luma_minus8)?)
            .chroma_bit_depth(depth(params.bit_depth_chroma_minus8)?),
        vk::VideoDecodeUsageInfoKHR::default()
            .video_usage_hints(vk::VideoDecodeUsageFlagsKHR::DEFAULT),
        vk::VideoDecodeH265ProfileInfoKHR::default().std_profile_idc(profile_idc),
    ))
}

/// Appends one access unit's slice segments to `out` as Annex-B NAL units (fresh
/// start codes, payload ranges verbatim) and returns each segment's offset in `out` —
/// the `pSliceSegmentOffsets` the H.265 picture info points at, the same packing the
/// H.264 path uses.
fn pack_hevc_slice_ranges(
    au: &[u8],
    info: &HevcPictureInfo,
    out: &mut impl BitstreamSink,
) -> Result<Vec<u32>> {
    let mut offsets = Vec::with_capacity(info.slices.len());
    for slice in &info.slices {
        let start = u32::try_from(out.byte_len()).map_err(|_| VkHevcDecodeError::Overflow)?;
        offsets.push(start);
        out.append(&[0, 0, 0, 1])
            .ok_or(VkHevcDecodeError::Overflow)?;
        out.append(
            au.get(slice.nal_range.clone())
                .ok_or(VkHevcDecodeError::Overflow)?,
        )
        .ok_or(VkHevcDecodeError::Overflow)?;
    }
    Ok(offsets)
}

/// `ue(v)` code length in bits (the `st_ref_pic_set` syntax count below).
fn ue_bits(value: u32) -> u32 {
    let code_num = value + 1;
    2 * (32 - code_num.leading_zeros()) - 1
}

/// Bit length of a non-predicted slice-signalled `st_ref_pic_set( )` (HEVC §7.3.7
/// syntax, counted from the resolved deltas): the leading
/// `inter_ref_pic_set_prediction_flag` bit when `sps.num_short_term_ref_pic_sets > 0`
/// (`StRpsIdx == num_short_term_ref_pic_sets != 0`), then `ue(num_negative) +
/// ue(num_positive)`, then per entry `ue(delta_poc_s*_minus1) + 1` used-by-current bit.
fn st_ref_pic_set_bits(set: &HevcShortTermRefPicSet, has_sps_sets: bool) -> Result<u32> {
    let mut bits = u32::from(has_sps_sets)
        + ue_bits(u32::from(set.num_negative_pics))
        + ue_bits(u32::from(set.num_positive_pics));
    for &minus1 in delta_poc_minus1s(&set.delta_poc_s0, false)?.iter() {
        bits += ue_bits(u32::from(minus1)) + 1;
    }
    for &minus1 in delta_poc_minus1s(&set.delta_poc_s1, true)?.iter() {
        bits += ue_bits(u32::from(minus1)) + 1;
    }
    Ok(bits)
}

/// Validate the resolved positions and report the syntax length and referenced SPS count.
fn predicted_st_ref_pic_set_bits(info: &HevcPictureInfo) -> Result<(u32, u32)> {
    let set = &info.short_term_ref_pic_set;
    if info.params.num_short_term_ref_pic_sets == 0
        || set.use_delta_flag.is_empty()
        || set.use_delta_flag.len() != set.used_by_curr_pic_flag.len()
    {
        return bad(
            "slice-signalled inter-predicted short-term RPS mirror flags are missing \
             (NumBitsForSTRefPicSetInSlice cannot be derived)",
        );
    }
    let ref_idx = u32::from(info.curr_rps_idx)
        .checked_sub(u32::from(set.delta_idx_minus1) + 1)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| info.params.short_term_ref_pic_sets.get(index))
        .ok_or(VkHevcDecodeError::BadParams(
            "slice-signalled inter-predicted short-term RPS references a missing SPS \
             short-term set (NumBitsForSTRefPicSetInSlice cannot be derived)",
        ))?;
    if set.use_delta_flag.len() != ref_idx.num_delta_pocs as usize + 1 {
        return bad(
            "slice-signalled inter-predicted short-term RPS mirror flags do not cover \
             the referenced set's positions (NumBitsForSTRefPicSetInSlice cannot be \
             derived)",
        );
    }
    // A shifted delta of zero leaves no picture. Its original flag may have
    // consumed one bit or two, which the reconstructed flags cannot tell apart.
    let bits =
        info.slice_rps_bit_length
            .filter(|&bits| bits > 0)
            .ok_or(VkHevcDecodeError::BadParams(
                "missing inter-predicted HEVC slice RPS bit length",
            ))?;
    Ok((bits, ref_idx.num_delta_pocs))
}

fn short_term_poc(info: &HevcPictureInfo, delta: i32) -> Result<i32> {
    info.poc
        .checked_add(delta)
        .ok_or(VkHevcDecodeError::BadParams(
            "HEVC short-term picture order count overflow",
        ))
}

/// Explicit cycles name one full POC. With no MSB, an LSB must identify a
/// unique retained picture, which may be many cycles older than this picture.
fn long_term_poc(info: &HevcPictureInfo, index: usize, dpb: &HevcPocDpb) -> Result<i32> {
    if info.delta_poc_msb_present_flag.get(index) == Some(&true) {
        return hevc::long_term_poc(info, index).ok_or(VkHevcDecodeError::BadParams(
            "invalid HEVC long-term picture order count cycle",
        ));
    }
    let bits = u32::from(info.params.log2_max_pic_order_cnt_lsb_minus4) + 4;
    if bits > 16 {
        return bad("invalid HEVC picture order count width");
    }
    let lsb = long_term_lsb_lt(info, index);
    let mut matches = dpb
        .slots
        .iter()
        .flatten()
        .filter(|held| held.poc.rem_euclid(1 << bits) == lsb);
    let first = matches
        .next()
        .ok_or(VkHevcDecodeError::MissingReference(lsb))?;
    if matches.next().is_some() {
        return bad("ambiguous HEVC long-term reference without an MSB cycle");
    }
    Ok(first.poc)
}

/// One `RefPicSetStCurrBefore`/`RefPicSetStCurrAfter`/`RefPicSetLtCurr` array
/// (`VkVideoDecodeH265PictureInfoKHR`): the DPB slot of each picture in this part
/// of the reference picture set, padded with `STD_VIDEO_H265_NO_REFERENCE_PICTURE`
/// (0xFF). These are slot indices, not bitmasks, as in FFmpeg's
/// `vk_hevc_start_frame`.
fn ref_pic_set_slots(refs: &[PocRef]) -> Result<[u8; 8]> {
    let mut out = [0xFFu8; 8];
    if refs.len() > out.len() {
        return bad(
            "HEVC used-by-current reference list exceeds the 8-entry StdVideo \
             RefPicSet arrays",
        );
    }
    for (entry, reference) in out.iter_mut().zip(refs) {
        *entry = u8::try_from(reference.slot)
            .ok()
            .filter(|&slot| slot != 0xFF)
            .ok_or(VkHevcDecodeError::BadParams(
                "HEVC DPB slot index does not fit the StdVideo slot arrays",
            ))?;
    }
    Ok(out)
}

/// Builds the per-picture std info from its parsed slice header and `refs`, what
/// [`HevcPocDpb::resolve`] made of the same picture: full POC, its slice-header bit
/// count (SPS-flag sets count 0), and the StCurrBefore/StCurrAfter/LtCurr slot
/// arrays. `NumDeltaPocsOfRefRpsIdx` carries the referenced SPS set's delta count
/// only for a slice-signalled inter-predicted set (FFmpeg's `vk_hevc_start_frame`
/// does the same), and 0 for SPS sets and slice-signalled non-predicted sets alike.
fn build_std_picture_info(
    info: &HevcPictureInfo,
    refs: &[PocRef],
) -> Result<StdVideoDecodeH265PictureInfo> {
    let set = &info.short_term_ref_pic_set;
    // IDR slice headers signal no `st_ref_pic_set` syntax at all, so the count
    // is 0 even when the resolved set is non-empty.
    let (num_bits, num_delta_ref) = if info.is_idr || info.short_term_ref_pic_set_sps_flag {
        (0, 0)
    } else if set.inter_ref_pic_set_prediction_flag {
        predicted_st_ref_pic_set_bits(info)?
    } else {
        (
            st_ref_pic_set_bits(set, info.params.num_short_term_ref_pic_sets > 0)?,
            0,
        )
    };
    let used = |flags: &[bool]| flags.iter().filter(|&&used| used).count();
    let before = used(&set.used_by_curr_pic_s0).min(refs.len());
    let (before, refs) = refs.split_at(before);
    let after = used(&set.used_by_curr_pic_s1).min(refs.len());
    let (after, long_term) = refs.split_at(after);
    let mut flags = unsafe { std::mem::zeroed::<StdVideoDecodeH265PictureInfoFlags>() };
    flags.set_IrapPicFlag(u32::from(info.is_irap));
    flags.set_IdrPicFlag(u32::from(info.is_idr));
    flags.set_IsReference(u32::from(info.is_reference));
    flags.set_short_term_ref_pic_set_sps_flag(u32::from(info.short_term_ref_pic_set_sps_flag));
    Ok(StdVideoDecodeH265PictureInfo {
        flags,
        sps_video_parameter_set_id: info.params.video_parameter_set_id,
        pps_seq_parameter_set_id: info.params.sps_id,
        pps_pic_parameter_set_id: info.params.pps_id,
        NumDeltaPocsOfRefRpsIdx: u8::try_from(num_delta_ref)
            .map_err(|_| VkHevcDecodeError::Overflow)?,
        PicOrderCntVal: info.poc,
        NumBitsForSTRefPicSetInSlice: u16::try_from(num_bits)
            .map_err(|_| VkHevcDecodeError::Overflow)?,
        reserved: 0,
        RefPicSetStCurrBefore: ref_pic_set_slots(before)?,
        RefPicSetStCurrAfter: ref_pic_set_slots(after)?,
        RefPicSetLtCurr: ref_pic_set_slots(long_term)?,
    })
}

/// Whether a decoded picture may be presented: `pic_output_flag` clear
/// pictures decode (and may serve as references) but must never be queued
/// for output. Pure so the policy is unit-testable without a live session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputDisposition {
    Present,
    DecodeOnly,
}

fn output_disposition(info: &HevcPictureInfo) -> OutputDisposition {
    if info.pic_output_flag {
        OutputDisposition::Present
    } else {
        OutputDisposition::DecodeOnly
    }
}

/// One resolved reference for a submit: the POC-table slot, its POC, and whether the
/// picture is in the slice header's long-term set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PocRef {
    pub slot: usize,
    pub poc: i32,
    pub long_term: bool,
}

/// Deduplicates resolved references by slot, preserving first-seen order and
/// merging the long-term mark: a slot that is both a short-term and a
/// long-term reference keeps one entry with `long_term` set, instead of
/// dropping the long-term meaning of the later entry.
fn dedup_references(refs: &[PocRef]) -> smallvec::SmallVec<[PocRef; 16]> {
    let mut out = smallvec::SmallVec::<[PocRef; 16]>::new();
    for reference in refs {
        if let Some(seen) = out.iter_mut().find(|seen| seen.slot == reference.slot) {
            seen.long_term |= reference.long_term;
        } else {
            out.push(*reference);
        }
    }
    out
}

/// The pictures the driver is told of for the one [`HevcPocDpb::apply`] placed in `current`: those
/// it predicts from (`used`), then those its reference picture set only keeps for later ones, as
/// far as `limit` goes. FFmpeg's `vk_hevc_start_frame` lists both. AMD's decoder forgets the motion
/// of a picture that is not listed, which a later picture may still predict from.
fn listed_references(
    dpb: &HevcPocDpb,
    current: usize,
    used: &[PocRef],
    limit: usize,
) -> smallvec::SmallVec<[PocRef; 16]> {
    let mut listed = dedup_references(used);
    listed.extend(dpb.kept_unused(current, used));
    listed.truncate(limit);
    listed
}

#[derive(Clone, Copy, Debug)]
struct PocSlot {
    poc: i32,
    /// Long-term while the active RPS still includes the picture.
    long_term: bool,
}

/// The HEVC software decoded-picture buffer: a fixed slot pool keyed by full POC
/// (HEVC has no frame numbers). References resolve from the picture's resolved
/// short-term RPS deltas (`poc + delta`) and its long-term entries ([`long_term_poc`]);
/// IDR clears every slot. Each step retires pictures absent from the current RPS.
/// A full set with no output slot reports [`VkHevcDecodeError::DpbExhausted`].
/// Pure data structure; slot indices map onto the session's DPB images.
#[derive(Clone, Debug)]
pub struct HevcPocDpb {
    slots: smallvec::SmallVec<[Option<PocSlot>; 17]>,
}

impl HevcPocDpb {
    /// A pool of `capacity` slots (the session's slot count, clamped to at least one).
    pub fn new(capacity: usize) -> Self {
        Self {
            slots: smallvec::smallvec![None; capacity.max(1)],
        }
    }

    /// Total slots in the pool.
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Occupied slots.
    pub fn len(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }

    /// Whether the pool holds nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The slot holding `poc`, or `None`.
    pub fn slot_of(&self, poc: i32) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| slot.is_some_and(|held| held.poc == poc))
    }

    /// Whether `poc` sits in a long-term pinned slot.
    pub fn is_long_term_pinned(&self, poc: i32) -> bool {
        self.slot_of(poc)
            .is_some_and(|index| self.slots[index].is_some_and(|held| held.long_term))
    }

    fn held(&self, poc: i32, long_term: bool) -> std::result::Result<PocRef, i32> {
        let slot = self.slot_of(poc).ok_or(poc)?;
        Ok(PocRef {
            slot,
            poc,
            long_term,
        })
    }

    /// The slot of every picture `info` may predict from, in the order of
    /// [`hevc::active_references`]. Read-only: a [`VkHevcDecodeError::MissingReference`]
    /// (or any error) leaves the table untouched, so the caller can drop the access
    /// unit without state damage. Unused RPS entries never need a slot.
    ///
    /// The driver parses the slices itself and counts through this set, so a lost
    /// picture that no slice predicts from keeps its place, filled by another one.
    /// Empty when no picture of the set is left.
    pub fn resolve(&self, info: &HevcPictureInfo) -> Result<smallvec::SmallVec<[PocRef; 16]>> {
        let mut refs = smallvec::SmallVec::new();
        if info.is_idr {
            return Ok(refs);
        }
        let mut used = smallvec::SmallVec::<[std::result::Result<PocRef, i32>; 16]>::new();
        let set = &info.short_term_ref_pic_set;
        for (deltas, flags) in [
            (&set.delta_poc_s0, &set.used_by_curr_pic_s0),
            (&set.delta_poc_s1, &set.used_by_curr_pic_s1),
        ] {
            for (&delta, _) in deltas.iter().zip(flags).filter(|&(_, &used)| used) {
                used.push(self.held(short_term_poc(info, delta)?, false));
            }
        }
        for index in 0..usize::from(info.num_long_term_sps) + usize::from(info.num_long_term_pics) {
            if long_term_used(info, index) {
                used.push(match long_term_poc(info, index, self) {
                    Ok(poc) => self.held(poc, true),
                    Err(VkHevcDecodeError::MissingReference(lsb)) => Err(lsb),
                    Err(error) => return Err(error),
                });
            }
        }
        let needed = needed_references(info);
        let stand_in = used.iter().find_map(|reference| reference.ok());
        for (position, reference) in used.into_iter().enumerate() {
            match reference {
                Err(poc) if needed >> position & 1 == 1 => {
                    return Err(VkHevcDecodeError::MissingReference(poc));
                }
                reference => refs.extend(reference.ok().or(stand_in)),
            }
        }
        Ok(refs)
    }

    /// The reference picture set describes both the inputs to this decode
    /// and pictures retained for future frames. Only the former go to the
    /// driver. Stage the complete set here before changing any slot.
    pub fn apply(&mut self, info: &HevcPictureInfo, refs: &[PocRef]) -> Result<usize> {
        if !info.is_idr
            && let Some(existing) = self.slot_of(info.poc)
        {
            return Ok(existing);
        }
        // Vulkan opens at most 60 slots and D3D12 at most 16. Keep marking
        // local so a refused picture leaves the table unchanged.
        let mut marking = [None; 60];
        let Some(keep) = marking.get_mut(..self.slots.len()) else {
            return bad("HEVC picture buffer exceeds the supported slot count");
        };
        if !info.is_idr {
            for reference in refs {
                let Some(marking) = keep.get_mut(reference.slot) else {
                    return bad("HEVC reference slot outside the picture buffer");
                };
                *marking = Some(reference.long_term);
            }
            let set = &info.short_term_ref_pic_set;
            for (deltas, used) in [
                (&set.delta_poc_s0, &set.used_by_curr_pic_s0),
                (&set.delta_poc_s1, &set.used_by_curr_pic_s1),
            ] {
                for (i, &delta) in deltas.iter().enumerate() {
                    if used.get(i) != Some(&true)
                        && let Some(slot) = self.slot_of(short_term_poc(info, delta)?)
                    {
                        keep[slot] = Some(false);
                    }
                }
            }
            let count = usize::from(info.num_long_term_sps) + usize::from(info.num_long_term_pics);
            for index in 0..count {
                if long_term_used(info, index) {
                    continue;
                }
                let poc = match long_term_poc(info, index, self) {
                    Ok(poc) => poc,
                    Err(VkHevcDecodeError::MissingReference(_)) => continue,
                    Err(error) => return Err(error),
                };
                if let Some(slot) = self.slot_of(poc) {
                    keep[slot] = Some(true);
                }
            }
        }
        let target = keep
            .iter()
            .position(Option::is_none)
            .ok_or(VkHevcDecodeError::DpbExhausted)?;
        for (slot, &marking) in self.slots.iter_mut().zip(keep.iter()) {
            match marking {
                Some(long_term) => {
                    if let Some(held) = slot {
                        held.long_term = long_term;
                    }
                }
                None => *slot = None,
            }
        }
        self.slots[target] = Some(PocSlot {
            poc: info.poc,
            long_term: false,
        });
        Ok(target)
    }

    /// After [`Self::apply`] placed a picture in `current`: the pictures its reference
    /// picture set keeps for later ones without predicting from them (not in `used`).
    pub fn kept_unused(&self, current: usize, used: &[PocRef]) -> smallvec::SmallVec<[PocRef; 16]> {
        self.slots
            .iter()
            .enumerate()
            .filter(|&(slot, _)| slot != current && used.iter().all(|held| held.slot != slot))
            .filter_map(|(slot, held)| {
                held.map(|held| PocRef {
                    slot,
                    poc: held.poc,
                    long_term: held.long_term,
                })
            })
            .collect()
    }
}

/// The setup reference slot's std reference info for the current picture: ash's
/// `StdVideoDecodeH265ReferenceInfo` carries only the long-term/unused flags and
/// the full POC, so those are all a setup slot can (and must) supply. The setup
/// slot is always bound, so a picture the bitstream does not keep for reference
/// must reach the driver with `unused_for_reference` set (and the long-term
/// flag clear) instead of looking like a live reference.
fn build_setup_reference_info(
    poc: i32,
    used_for_long_term_reference: bool,
    unused_for_reference: bool,
) -> StdVideoDecodeH265ReferenceInfo {
    let mut flags = unsafe { std::mem::zeroed::<StdVideoDecodeH265ReferenceInfoFlags>() };
    flags.set_used_for_long_term_reference(u32::from(used_for_long_term_reference));
    flags.set_unused_for_reference(u32::from(unused_for_reference));
    StdVideoDecodeH265ReferenceInfo {
        flags,
        PicOrderCntVal: poc,
    }
}

/// Drops every parked DecodeOnly lease whose timeline value the semaphore
/// counter has passed (`vkGetSemaphoreCounterValue`): dropping returns its
/// output slot to the pool.
fn drain_pending_returns_inner(
    device: &ash::Device,
    semaphore: vk::Semaphore,
    pending_returns: &mut std::collections::VecDeque<(u64, Arc<OutputLease>)>,
) -> Result<()> {
    if pending_returns.is_empty() {
        return Ok(());
    }
    // SAFETY: plain Vulkan call on this session's timeline semaphore.
    let counter = unsafe { device.get_semaphore_counter_value(semaphore) }
        .map_err(VkHevcDecodeError::Vulkan)?;
    while let Some(&(value, _)) = pending_returns.front() {
        if value > counter {
            break;
        }
        let _ = pending_returns.pop_front();
    }
    Ok(())
}

/// A live native HEVC Vulkan Video decode session: the probe's chosen device/queue,
/// the video session + parameters, the DPB/output image pools, a ring of
/// command-buffer/fence/bitstream-buffer triples for fully-async submits, and one
/// timeline semaphore signalled per picture. Mirrors the H.264
/// `vk_decode::Session`'s shape and contracts (distinct output only, leased images
/// never reused while outstanding). Not thread-safe; in-order submits.
pub struct Session {
    /// DecodeOnly leases parked until the timeline counter passes their
    /// value: dropping one returns its output slot to the pool for the next
    /// decode, exactly when the synchronous timeline wait used to release it.
    pending_returns: std::collections::VecDeque<(u64, Arc<OutputLease>)>,
    core: SessionCore<StdVideoDecodeH265ReferenceInfo, vk::VideoDecodeH265DpbSlotInfoKHR<'static>>,
    /// Open-time parameter-set identity; any same-id redefinition refuses.
    opened_params: HevcParams,
    /// Pictures decoded with `pic_output_flag` clear (counted; see
    /// `decode_picture` for why their lease is still returned today).
    not_for_output: u64,
    poc_dpb: HevcPocDpb,
    /// Kept alive for the session: the SPS/PPS structs inside the video session point here.
    #[allow(dead_code)]
    std_params: Box<OwnedStdHevcParams>,
}

// SAFETY: a session is owned outright by one decoder at a time and moved only by
// ownership (never shared); its methods take `&mut self` for every submit, and the raw
// staging pointer is touched only by that owner. Moving it between threads therefore
// cannot race itself.
unsafe impl Send for Session {}

impl Session {
    /// Probes the loader's devices for HEVC Vulkan Video decode of `params` and opens a
    /// session on the first device that offers it (see `vk_decode::Session::open`).
    pub fn open(params: &HevcParams, bitstream_capacity: usize) -> Result<Self> {
        Self::open_inner(params, bitstream_capacity, OpenSource::Owned)
    }

    /// Opens a session on the caller's shared device (see `vk_decode::Session::open_on_device`):
    /// the presenter on that device samples the leased output images in place.
    pub fn open_on_device(
        params: &HevcParams,
        bitstream_capacity: usize,
        shared: SharedDevice,
    ) -> Result<Self> {
        Self::open_inner(params, bitstream_capacity, OpenSource::Shared(shared))
    }

    fn open_inner(
        params: &HevcParams,
        bitstream_capacity: usize,
        source: OpenSource,
    ) -> Result<Self> {
        let (coded, needed_dpb) = open_params(params)?;
        // Pure mirrors first: building the std params and the video profile
        // before any Vulkan handle exists means their `?` refusals leak
        // nothing (no instance, device, session or memory to clean up).
        let std_params = OwnedStdHevcParams::build(params)?;
        let (profile_base, mut usage_info, mut h265_profile) = video_profile_hevc(params)?;
        let opened_params = params.clone();
        // SAFETY: plain Vulkan calls on handles made here (an owned open) or lent by the
        // caller (a shared open, whose instance/device this function never destroys);
        // the returned Session's Drop frees everything it created, in creation order.
        unsafe {
            let OpenedSource {
                owned,
                entry,
                instance,
                physical_devices,
                shared_device,
                video_family_hint,
                copy_family_hint,
                queue_lock,
                held,
                instance_fns,
                validation,
            } = vk_common::open_vulkan_source(source)?;
            let mut owned_guard = OwnedOpenGuard::new(owned, &instance, validation);
            // The probe: extensions, then an HEVC decode queue family, then caps.
            // This one profile chain serves the probe, the video session and
            // every picture image's `VkVideoProfileListInfoKHR`
            // (VUID-VkImageCreateInfo-usage-04815).
            let profile = profile_base
                .push_next(&mut usage_info)
                .push_next(&mut h265_profile);
            let mut chosen: Option<(
                vk::PhysicalDevice,
                Probe,
                vk::VideoFormatPropertiesKHR<'static>,
                vk::VideoFormatPropertiesKHR<'static>,
                OutputMode,
                u32,
                vk::Extent2D,
            )> = None;
            let mut first_refusal: Option<String> = None;
            for physical in physical_devices {
                let probed = match probe_device_general(
                    &instance,
                    &instance_fns,
                    physical,
                    &profile,
                    vk::VideoCodecOperationFlagsKHR::DECODE_H265,
                    c"VK_KHR_video_decode_h265",
                    &coded,
                    video_family_hint,
                ) {
                    Ok(Some(found)) => found,
                    Ok(None) => continue,
                    Err(e) => {
                        eprintln!("nightjar vk_decode_hevc probe: {e}");
                        if first_refusal.is_none() {
                            first_refusal = Some(e.to_string());
                        }
                        continue;
                    }
                };
                let (family, probe) = probed;
                eprintln!("nightjar vk_decode_hevc probe: {}", probe.describe());
                // The probed caps gate this device before any format query:
                // the granularity-rounded coded extent must fit [min, max],
                // the SPS PTL level must fit the codec segment's max level,
                // and the SPS DPB need must fit slots and active limits.
                let Some(session_coded) =
                    hevc_session_extent(coded, probe.min_coded, probe.max_coded, probe.granularity)
                else {
                    eprintln!(
                        "nightjar vk_decode_hevc probe: {} cannot take coded extent \
                         {}x{} at granularity {}x{} within {}x{}..{}x{}",
                        probe.device_name,
                        coded.width,
                        coded.height,
                        probe.granularity.width,
                        probe.granularity.height,
                        probe.min_coded.width,
                        probe.min_coded.height,
                        probe.max_coded.width,
                        probe.max_coded.height
                    );
                    if first_refusal.is_none() {
                        first_refusal = Some(format!(
                            "{:?} cannot take the HEVC coded extent {}x{} at its \
                             picture-access granularity within its probed range",
                            probe.device_name, coded.width, coded.height
                        ));
                    }
                    continue;
                };
                if sps_level_exceeds(
                    params.profile_tier_level.general_level_idc,
                    probe.codec_max_level_idc,
                ) {
                    eprintln!(
                        "nightjar vk_decode_hevc probe: {} codec max level {} is below \
                         the SPS PTL level {}",
                        probe.device_name,
                        probe.codec_max_level_idc,
                        params.profile_tier_level.general_level_idc
                    );
                    if first_refusal.is_none() {
                        first_refusal = Some(format!(
                            "{:?} codec max level {} is below the SPS PTL level {}",
                            probe.device_name,
                            probe.codec_max_level_idc,
                            params.profile_tier_level.general_level_idc
                        ));
                    }
                    continue;
                }
                if let Some(why) = dpb_need_refusal(
                    needed_dpb,
                    probe.max_dpb_slots,
                    probe.max_active_reference_pictures,
                ) {
                    eprintln!(
                        "nightjar vk_decode_hevc probe: {} refused: {why} \
                         (SPS need {needed_dpb}, max_dpb_slots={}, \
                         max_active_reference_pictures={})",
                        probe.device_name, probe.max_dpb_slots, probe.max_active_reference_pictures
                    );
                    if first_refusal.is_none() {
                        first_refusal = Some(format!("{:?}: {why}", probe.device_name));
                    }
                    continue;
                }
                let found = match probe_formats_for_profile(
                    &instance,
                    &instance_fns,
                    physical,
                    &profile,
                    probe.decode_flags,
                ) {
                    Ok(Some(found)) => found,
                    Ok(None) => {
                        eprintln!(
                            "nightjar vk_decode_hevc probe: no picture format for {} on {:?}",
                            probe.describe(),
                            probe.device_name
                        );
                        continue;
                    }
                    Err(e) => {
                        eprintln!("nightjar vk_decode_hevc probe: format query failed: {e}");
                        if first_refusal.is_none() {
                            first_refusal = Some(e.to_string());
                        }
                        continue;
                    }
                };
                let (dpb_props, output_props, mode) = found;
                chosen = Some((
                    physical,
                    probe,
                    dpb_props,
                    output_props,
                    mode,
                    family,
                    session_coded,
                ));
                break;
            }
            let Some((physical, probe, dpb_props, output_props, mode, queue_family, session_coded)) =
                chosen
            else {
                return match first_refusal {
                    Some(why) => unsupported(why),
                    None => unsupported(
                        "no Vulkan device offers VK_KHR_video_decode_queue + \
                         VK_KHR_video_decode_h265 with an HEVC decode queue family \
                         (see the probe lines above for each device's caps)",
                    ),
                };
            };
            vk_common::validate_queue_and_mode(
                "HEVC",
                "nightjar vk_decode_hevc",
                video_family_hint,
                queue_family,
                mode,
                &probe,
            )?;
            let (_dpb_features, output_features) = vk_common::check_format_features(
                &instance,
                physical,
                dpb_props.format,
                output_props.format,
                &probe,
            )?;
            let copy_family = copy_family_hint
                .unwrap_or_else(|| copy_queue_family(&instance, physical, queue_family));
            let OpenedVideoDevice {
                device,
                video_queue,
                decode_queue,
                queue,
                copy_queue,
            } = vk_common::open_video_device(
                &instance,
                physical,
                shared_device,
                &EXTENSIONS_HEVC,
                queue_family,
                copy_family,
                &probe,
            )?;
            if owned {
                owned_guard.arm_device(device.clone());
            }
            let mem_props = instance.get_physical_device_memory_properties(physical);
            // Cap at 60: output images are slots + 2, so at most 62 images
            // reach the presenter's 64-image native texture cache, with
            // headroom under it (see vk_decode).
            let slots = needed_dpb.clamp(1, probe.max_dpb_slots.clamp(1, 60));
            let core = SessionCore::open(
                SessionOpenCoreSpec {
                    instance,
                    entry,
                    owned,
                    owned_guard,
                    physical_device: physical,
                    device,
                    queue_lock,
                    queue,
                    queue_family,
                    copy_queue,
                    copy_family,
                    video_queue,
                    decode_queue,
                    mem_props: &mem_props,
                    probe: &probe,
                    profile: &profile,
                    dpb_props: &dpb_props,
                    output_props: &output_props,
                    output_features,
                    dpb_create_flags: dpb_props.image_create_flags,
                    dpb_extra_usage: vk::ImageUsageFlags::empty(),
                    output_extra_usage: vk::ImageUsageFlags::empty(),
                    mode,
                    coded: session_coded,
                    display: (params.display_width, params.display_height),
                    slots,
                    held,
                    submit_scratch_len: (probe.max_active_reference_pictures as usize).max(1) + 2,
                    bitstream_capacity,
                    log_prefix: "nightjar vk_decode_hevc",
                    extra_pool_log: "",
                },
                |device, video_queue, video_session| {
                    let add_info = vk::VideoDecodeH265SessionParametersAddInfoKHR::default()
                        .std_vp_ss(std_params.vps.as_slice())
                        .std_sp_ss(std::slice::from_ref(&std_params.sps))
                        .std_pp_ss(std::slice::from_ref(&std_params.pps));
                    let mut h265_params =
                        vk::VideoDecodeH265SessionParametersCreateInfoKHR::default()
                            .max_std_vps_count(1)
                            .max_std_sps_count(1)
                            .max_std_pps_count(1)
                            .parameters_add_info(&add_info);
                    let create = vk::VideoSessionParametersCreateInfoKHR::default()
                        .video_session(video_session)
                        .push_next(&mut h265_params);
                    let mut parameters = vk::VideoSessionParametersKHR::null();
                    let result = (video_queue.create_video_session_parameters_khr)(
                        device.handle(),
                        &create,
                        ptr::null(),
                        &mut parameters,
                    );
                    if result != vk::Result::SUCCESS {
                        return Err(VkHevcDecodeError::Vulkan(result));
                    }
                    Ok(parameters)
                },
            )?;
            Ok(Self {
                pending_returns: std::collections::VecDeque::new(),
                core,
                opened_params,
                not_for_output: 0,
                // Capacity is the session slot count, so POC-table slots and image-pool
                // slots always agree (a driver advertising fewer slots than the SPS
                // needs must not index past the pools; overflow is a typed exhaustion).
                poc_dpb: HevcPocDpb::new(slots as usize),
                std_params,
            })
        }
    }

    /// The mode this session decodes with, as decided by the probe.
    pub fn mode(&self) -> OutputMode {
        self.core.mode
    }

    /// This session's generation stamp, carried by every lease it hands out.
    pub fn generation(&self) -> u64 {
        self.core.generation
    }

    /// The session timeline semaphore every decode submit signals.
    pub fn semaphore(&self) -> vk::Semaphore {
        self.core.semaphore
    }

    /// The logical device this session decodes on (its own, or the shared lender's).
    pub fn device_handle(&self) -> vk::Device {
        self.core.device.handle()
    }

    /// The decode queue family submits run on.
    pub fn queue_family(&self) -> u32 {
        self.core.queue_family
    }

    /// The whole-picture format DPB (and, in `Distinct` mode, output) images carry.
    pub fn picture_format(&self) -> vk::Format {
        self.core.format
    }

    /// Decodes one access unit (`au` + its Phase-1 `info`) and acknowledges
    /// its submit on the async decode ring without waiting for the GPU (the
    /// lease's timeline value is the presenter's wait; see
    /// `begin_decode_submit`). Reference slots resolve by POC before the
    /// picture is placed; every derived quantity that can refuse (std picture
    /// info, reference resolution, packing) is built before the POC table
    /// mutates, and the output image is reserved before marking, so
    /// `PipelineFull`/`MissingReference` leave no trace.
    ///
    /// Returns `Ok(None)` for a picture the bitstream marks not-for-output
    /// (`pic_output_flag` clear): it was decoded and submitted as a
    /// reference exactly like a presented picture, but no lease is handed
    /// out — the lease is parked in `pending_returns` and dropped (returning
    /// its output slot to the pool) once the timeline counter passes its
    /// value — and the caller must not queue it for presentation.
    pub fn decode_picture(
        &mut self,
        au: &[u8],
        info: &HevcPictureInfo,
    ) -> Result<Option<DecodedPicture>> {
        // A shared snapshot cannot change in place. If a VPS/SPS/PPS was
        // repeated or redefined, check every field frozen into this session,
        // including same-id replacements. Remember equivalent snapshots too.
        if !std::ptr::eq(&*self.opened_params, &*info.params) {
            session_fingerprint(&self.opened_params)
                .verify(&info.params)
                .map_err(VkHevcDecodeError::ParameterChange)?;
            self.opened_params = info.params.clone();
        }
        let refs = self.poc_dpb.resolve(info)?;
        let std_picture = build_std_picture_info(info, &refs)?;
        // Deduplicated by slot, and checked against the probed active limit before
        // anything mutates.
        let active_references = self.core.active_reference_pictures as usize;
        if dedup_references(&refs).len() > active_references {
            return bad(
                "the picture's used reference count exceeds the device's probed \
                 max active reference pictures",
            );
        }
        // Validate packed + aligned bitstream size before claiming a ring slot, then pack
        // directly into host-visible staging memory with no intermediate heap allocation.
        let packed_len = annex_b_slices_len(au, info.slices.iter().map(|s| &s.nal_range))
            .ok_or(VkHevcDecodeError::Overflow)?;
        let padded = match padded_bitstream_size(
            packed_len,
            self.core.min_bitstream_size_alignment,
            self.core.bitstream_capacity,
        ) {
            Some(Ok(padded)) => padded,
            Some(Err(padded)) => {
                return unsupported(format!(
                    "access unit packs to {padded} bytes, over the {}-byte bitstream buffer",
                    self.core.bitstream_capacity
                ));
            }
            None => return Err(VkHevcDecodeError::Overflow),
        };
        // Claim the next ring slot before touching its bitstream buffer (see
        // the H.264 session): poll, and bounded-wait only at ring wrap.
        let ring_slot = self.begin_decode_submit()?;
        if self.core.mode != OutputMode::Distinct {
            return unsupported(
                "coincident DPB output cannot be leased; distinct output images are required",
            );
        }
        // Take a free output slot before bitstream packing and POC table
        // mutation (see `vk_decode::Session::decode_picture`): any error below
        // drops the lease, returning the slot to the pool without repacking.
        let Some(output_slot) = self.core.output_pool.take() else {
            return Err(VkHevcDecodeError::PipelineFull);
        };
        let lease = Arc::new(OutputLease::new(
            Arc::clone(&output_slot),
            self.core.signalled + 1,
            self.core.queue_family,
            self.core.output_format,
            self.core.generation,
            Arc::clone(&self.core.output_pool),
        ));
        let slice_offsets = {
            // SAFETY: the staging buffer is `self.core.bitstream_capacity` bytes of host-visible,
            // coherent memory; `begin_decode_submit` above proved no GPU work reads this slot.
            let mut mapped = unsafe {
                MappedSlice::new(
                    self.core.ring[ring_slot].bitstream_mapped,
                    self.core.bitstream_capacity,
                )
            };
            let offsets = pack_hevc_slice_ranges(au, info, &mut mapped)?;
            mapped.zero_pad(padded);
            offsets
        };
        let slot_index = self.poc_dpb.apply(info, &refs)?;
        let references = listed_references(&self.poc_dpb, slot_index, &refs, active_references);
        self.core.submit_scratch.clear();
        let SubmitScratch {
            std_references,
            dpb_slot_infos,
            resources,
            slots,
            reference_slots,
            begin_reference_slots,
            barrier_images,
            seen,
            image_barriers,
            ..
        } = &mut self.core.submit_scratch;
        let layered = vk_common::is_layered(self.core.layered_dpb, self.core.mode);
        for reference in &references {
            resources.push(vk_common::dpb_picture_resource(
                &self.core.dpb_images,
                layered,
                self.core.coded,
                reference.slot,
            ));
        }
        for reference in &references {
            let mut flags = unsafe { std::mem::zeroed::<StdVideoDecodeH265ReferenceInfoFlags>() };
            flags.set_used_for_long_term_reference(u32::from(reference.long_term));
            flags.set_unused_for_reference(0);
            std_references.push(StdVideoDecodeH265ReferenceInfo {
                flags,
                PicOrderCntVal: reference.poc,
            });
        }
        for index in 0..references.len() {
            dpb_slot_infos.push(vk::VideoDecodeH265DpbSlotInfoKHR {
                // SAFETY: all reference infos were pushed above and `index < len`; the vector
                // is not reallocated before submission.
                p_std_reference_info: unsafe { std_references.as_ptr().add(index) },
                ..Default::default()
            });
        }
        for (index, reference) in references.iter().enumerate() {
            slots.push(vk::VideoReferenceSlotInfoKHR {
                slot_index: reference.slot as i32,
                // SAFETY: all picture resources were pushed above and `index < len`; the
                // vector is not reallocated before submission.
                p_picture_resource: unsafe { resources.as_ptr().add(index) },
                ..Default::default()
            });
        }
        for (index, slot) in slots.iter().enumerate() {
            let mut chained = *slot;
            // SAFETY: all DPB slot infos were pushed above and `index < len`; the vector is
            // not reallocated before submission.
            chained.p_next = unsafe { dpb_slot_infos.as_ptr().add(index) }.cast();
            reference_slots.push(chained);
        }
        let dpb_resource = vk_common::dpb_picture_resource(
            &self.core.dpb_images,
            layered,
            self.core.coded,
            slot_index,
        );
        let output_resource = vk_common::picture_resource(self.core.coded, &output_slot);
        // `vkCmdDecodeVideoKHR` requires pSetupReferenceSlot whenever `maxDpbSlots > 0`,
        // even for a picture the bitstream does not mark as a reference (the slot then
        // serves only reconstruction), and always wants the reconstructed picture's
        // reference info chained. The slot is activated only when reference setup is
        // requested (is_reference).
        let setup_reference = build_setup_reference_info(
            info.poc,
            info.is_reference && self.poc_dpb.is_long_term_pinned(info.poc),
            !info.is_reference,
        );
        let setup_dpb_slot_info =
            vk::VideoDecodeH265DpbSlotInfoKHR::default().std_reference_info(&setup_reference);
        let setup_slot = vk::VideoReferenceSlotInfoKHR {
            slot_index: slot_index as i32,
            p_picture_resource: ptr::from_ref(&dpb_resource),
            p_next: ptr::from_ref(&setup_dpb_slot_info).cast_mut().cast(),
            ..Default::default()
        };
        // Bind the reconstructed picture's resource in the coding scope as an inactive
        // reference (slotIndex -1) unless already active (see the H.264 session); the
        // decode activates the DPB slot inside the scope.
        fill_begin_reference_slots(
            begin_reference_slots,
            reference_slots.as_slice(),
            setup_slot,
        );
        let output_image = lease.image();
        let mut h265_picture = vk::VideoDecodeH265PictureInfoKHR::default()
            .std_picture_info(&std_picture)
            .slice_segment_offsets(&slice_offsets);
        let mut decode_info = vk::VideoDecodeInfoKHR::default()
            .src_buffer(self.core.ring[ring_slot].bitstream_buffer)
            .src_buffer_offset(0)
            .src_buffer_range(padded as u64)
            .reference_slots(reference_slots.as_slice())
            .push_next(&mut h265_picture);
        decode_info.dst_picture_resource = output_resource;
        decode_info.p_setup_reference_slot = ptr::from_ref(&setup_slot);
        // Per-decode barrier images (FFmpeg `libavcodec/vulkan_decode.c:529-627`
        // in master): the setup DPB image, every reference DPB image, and the
        // distinct output image. Duplicates (the layered image, a slot that is
        // both setup and reference) are dropped inside `submit_decode`.
        let (setup_image, setup_layers) =
            vk_common::dpb_image_and_layers(&self.core.dpb_images, layered, slot_index);
        barrier_images.push((setup_image, true, setup_layers));
        for reference in &references {
            let (image, layers) =
                vk_common::dpb_image_and_layers(&self.core.dpb_images, layered, reference.slot);
            barrier_images.push((image, true, layers));
        }
        barrier_images.push((output_slot.image, false, 1));
        vk_common::submit_decode_parts(vk_common::SubmitDecodeParts {
            ctx: vk_common::QueueSubmitCtx {
                device: &self.core.device,
                queue_lock: self.core.queue_lock,
                fence: self.core.fence,
                fence_in_flight: &self.core.fence_in_flight,
            },
            target: vk_common::DecodeSubmitTarget {
                ring_slot: &self.core.ring[ring_slot],
                queue: self.core.queue,
                video_queue: &self.core.video_queue,
                decode_queue: &self.core.decode_queue,
                video_session: self.core.video_session,
                session_parameters: self.core.session_parameters,
                semaphore: self.core.semaphore,
                next_signalled: self.core.signalled + 1,
            },
            decode_info: &decode_info,
            reference_slots: begin_reference_slots.as_slice(),
            barrier_images: barrier_images.as_slice(),
            seen,
            image_barriers,
        })?;
        let value = self.core.signalled + 1;
        self.core.signalled = value;
        // Acknowledged, not completed (see the H.264 session): confirmed at a
        // later submit entry by the ring fence.
        self.core.tracker.record_submit(value, ring_slot);
        if output_disposition(info) == OutputDisposition::DecodeOnly {
            // Decoded and submitted above (it may serve as a reference),
            // but the bitstream marks it not-for-output: count it, park the
            // lease until the timeline counter passes `value` (its slot
            // returns to the pool then, as the old post-wait drop did), and
            // hand back no picture.
            self.not_for_output += 1;
            eprintln!(
                "nightjar vk_decode_hevc: POC {} decoded with pic_output_flag \
                 clear (not-for-output #{})",
                info.poc, self.not_for_output
            );
            self.pending_returns.push_back((value, lease));
            return Ok(None);
        }
        Ok(Some(DecodedPicture {
            slot: slot_index,
            output_image,
            semaphore_value: value,
            lease,
        }))
    }

    /// Non-blocking health poll (submit entry): probes every outstanding ring
    /// fence, advances the confirmed count over the signalled prefix, and
    /// drains parked DecodeOnly leases the timeline counter has passed.
    fn poll_ring(&mut self) -> Result<u64> {
        let confirmed = self.core.poll_ring()?;
        drain_pending_returns_inner(
            &self.core.device,
            self.core.semaphore,
            &mut self.pending_returns,
        )?;
        Ok(confirmed)
    }

    /// How many decodes the GPU has confirmed complete, after a non-blocking
    /// poll. Pipeline stall accounting keys off this, not submit returns.
    pub fn confirmed_decoded(&mut self) -> Result<u64> {
        self.poll_ring()
    }

    /// Submit-entry gate for one decode (see the H.264 session's): poll, then
    /// bounded-wait only at ring wrap. Returns the slot to record into.
    fn begin_decode_submit(&mut self) -> Result<usize> {
        let core = &mut self.core;
        let pending = &mut self.pending_returns;
        let device = &core.device;
        let semaphore = core.semaphore;
        vk_common::begin_decode_submit(
            device,
            &core.ring,
            &mut core.tracker,
            &mut core.submit_scratch.statuses,
            || drain_pending_returns_inner(device, semaphore, pending),
        )
    }

    /// Bounded-wait every outstanding ring fence, then drain parked leases
    /// (the verification readback runs synchronously; see the H.264 session).
    fn drain_ring(&mut self) -> Result<()> {
        self.core.drain_ring()?;
        drain_pending_returns_inner(
            &self.core.device,
            self.core.semaphore,
            &mut self.pending_returns,
        )
    }

    /// Waits until the timeline semaphore reaches `value`.
    #[cfg(test)]
    fn wait_timeline(&self, value: u64) -> Result<()> {
        self.core.wait_timeline(value)?;
        Ok(())
    }

    /// Verification-only readback: copies plane 0 of `image` (a just-decoded output) into a
    /// host-visible linear image and returns its display rows tightly packed.
    pub fn copy_plane0_to_host(&mut self, image: vk::Image) -> Result<Vec<u8>> {
        self.copy_plane_to_host(image, 0)
    }

    /// The same for either plane of a 4:2:0 picture.
    pub fn copy_plane_to_host(&mut self, image: vk::Image, plane: usize) -> Result<Vec<u8>> {
        self.drain_ring()?;
        Ok(self.core.copy_plane_to_host(image, plane)?)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let is_lost_hevc = |e: &VkHevcDecodeError| {
            matches!(e, VkHevcDecodeError::Vulkan(vk::Result::ERROR_DEVICE_LOST))
        };
        let extra_ok = vk_common::wait_allows_destroy(
            &drain_pending_returns_inner(
                &self.core.device,
                self.core.semaphore,
                &mut self.pending_returns,
            ),
            is_lost_hevc,
        );
        self.core.quiesce_and_destroy(extra_ok);
    }
}

#[cfg(test)]
#[path = "vk_decode_hevc_tests.rs"]
mod tests;
