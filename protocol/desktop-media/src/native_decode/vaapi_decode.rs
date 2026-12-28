//! Native VA-API decode session for Linux (`docs/designs/30-native-desktop-decoders.md`
//! Phase 4, the VA-API counterpart of the V4L2 session in `v4l2_decode`): a stateful
//! libva session opened on a `/dev/dri/renderD*` node for H.264, HEVC and AV1 ([`av1`]),
//! 8-bit 4:2:0 NV12. Pictures are submitted one at a time (begin picture, picture/IQ/slice
//! parameter + slice data buffers, render, end picture) and the decoded surface is leased
//! to the presenter, which imports it as FFmpeg's surfaces are: exported once per surface
//! as a DMA-BUF (`crate::dmabuf::Export`).
//!
//! Hand-FFI exactly like `dmabuf::linux` loads libva for the FFmpeg path: `libva.so.2`
//! is dlopen'ed at runtime through the existing `libloading` dependency — no link-time
//! libva dependency and no new crate (`vaGetDisplayDRM` alone comes from
//! `libva-drm.so.2`, with core libva as the merged-build fallback). The
//! `#[repr(C)]` structs below are checked in
//! from the libva headers (`va/va.h`, `va/va_dec_hevc.h`, `va/va_drmcommon.h` at
//! intel/libva master, fetched for this module) with their sizes asserted in tests.
//! The ignored GPU tests here and in `stream::pipeline::vaapi_submit_tests` require
//! a Linux host with a VA-API render node.
//!
//! Session semantics the pipeline rung (`stream::pipeline::vaapi_direct`) relies on:
//! one access unit's pictures come back from their own calls (no queue/FIFO attribution
//! like V4L2's), `OutputLease::finish` waits until one is decoded, a lease keeps its
//! surface out of the pool until it drops, and the pool is sized for the references, the
//! decode target and the pictures the caller says are held outside the decoder. The driver
//! owns picture references through the picture-parameter buffers: every decode names the
//! current DPB contents (our surface pool's occupied reference slots) and the active
//! reference lists, in VA-API's stateless shape. A picture that predicts from a reference
//! the pool does not hold is refused as [`VaapiDecodeError::MissingReference`] before
//! anything changes, never decoded from another picture. Changed [`VaSessionParams`] take a
//! new session.
//!
//! Refusals are typed and visible, never silent: no libva/display, profile or VLD
//! entrypoint missing, RT_FORMAT NV12 unsupported, surface memory not exportable as
//! DRM-PRIME-2, picture over the config's max size, 10-bit or interlaced or
//! separate-colour-plane streams, AV1 film grain, HEVC entry-point subsets past the
//! driver subsets capacity, and weighted-prediction edge cases the pure builders
//! document.
#![cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "the session is Linux-only; builders and struct layouts test on every host"
    )
)]

use std::fmt;

use super::dpb::{Dpb, MAX_DPB_SLOTS, RefFrame};
use super::hevc::{
    active_references, hevc_default_scaling_lists, long_term_lsb_lt, long_term_poc, long_term_used,
    needed_references,
};
use super::types::{
    Av1SeqParams, Codec, CodecParams, HevcParams, HevcPictureInfo, HevcSliceHeader, PictureInfo,
    SliceKind,
};

mod av1;
#[cfg(target_os = "linux")]
mod readback;
#[cfg(target_os = "linux")]
pub(crate) use readback::read_nv12;

// ---- VA constants (va/va.h unless noted; values verified against the headers) ----

/// `VAProfileH264Baseline` (deprecated enum value, still queried by drivers).
pub const VA_PROFILE_H264_BASELINE: i32 = 5;
/// `VAProfileH264Main`.
pub const VA_PROFILE_H264_MAIN: i32 = 6;
/// `VAProfileH264High`.
pub const VA_PROFILE_H264_HIGH: i32 = 7;
/// `VAProfileH264ConstrainedBaseline`.
pub const VA_PROFILE_H264_CONSTRAINED_BASELINE: i32 = 13;
/// `VAProfileHEVCMain`.
pub const VA_PROFILE_HEVC_MAIN: i32 = 17;
/// `VAProfileHEVCMain10` (mapped for completeness; 10-bit refuses at open this wave).
pub const VA_PROFILE_HEVC_MAIN10: i32 = 18;
/// `VAProfileAV1Profile0`.
pub const VA_PROFILE_AV1_PROFILE0: i32 = 32;
/// `VAProfileH264High10`.
pub const VA_PROFILE_H264_HIGH10: i32 = 36;
/// `VAProfileH264High422`.
pub const VA_PROFILE_H264_HIGH422: i32 = 40;
/// `VAProfileH264High444Predictive`.
pub const VA_PROFILE_H264_HIGH444_PREDICTIVE: i32 = 41;
/// `VAEntrypointVLD` (the decode entrypoint every profile query asks for).
pub const VA_ENTRYPOINT_VLD: i32 = 1;
/// `VA_RT_FORMAT_YUV420` (8-bit 4:2:0 scalar value in config attributes).
pub const VA_RT_FORMAT_YUV420: u32 = 0x0000_0001;
/// `VAConfigAttribRTFormat`.
pub const VA_CONFIG_ATTRIB_RT_FORMAT: u32 = 0;
/// `VAConfigAttribMaxPictureWidth`.
pub const VA_CONFIG_ATTRIB_MAX_PICTURE_WIDTH: u32 = 18;
/// `VAConfigAttribMaxPictureHeight`.
pub const VA_CONFIG_ATTRIB_MAX_PICTURE_HEIGHT: u32 = 19;
/// `VAPictureParameterBufferType`.
pub const VA_PICTURE_PARAMETER_BUFFER_TYPE: u32 = 0;
/// `VAIQMatrixBufferType`.
pub const VA_IQ_MATRIX_BUFFER_TYPE: u32 = 1;
/// `VASliceParameterBufferType`.
pub const VA_SLICE_PARAMETER_BUFFER_TYPE: u32 = 4;
/// `VASliceDataBufferType`.
pub const VA_SLICE_DATA_BUFFER_TYPE: u32 = 5;
/// `VASubsetsParameterBufferType` (va.h): the HEVC subsets buffer carrying every
/// slice segment's `entry_point_offset_minus1` values concatenated in slice
/// order (each entry a `u32`); per-slice counts and start positions are the slice
/// parameter fields.
pub const VA_SUBSETS_PARAMETER_BUFFER_TYPE: u32 = 57;
/// Capacity, in entries, of Intel media-driver's
/// `CODEC_HEVC_SUBSET_PARAMS::entry_point_offset_minus1[]`
/// (`CODEC_HEVC_MAX_ENTRY_POINT_OFFSETS` in `codec_def_decode_hevc.h`): a picture
/// whose segments signal more entry points than this cannot be represented to the
/// iHD driver and refuses visibly instead of truncating.
pub const HEVC_SUBSET_MAX_ENTRY_POINTS: usize = 440;
/// `VA_INVALID_ID` / `VA_INVALID_SURFACE`.
pub const VA_INVALID_SURFACE: u32 = 0xffff_ffff;
/// `VA_SURFACE_ATTRIB_MEM_TYPE_VA`.
pub const VA_SURFACE_ATTRIB_MEM_TYPE_VA: u32 = 0x0000_0001;
/// `VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2` (va_drmcommon.h) — the exportable type the
/// presenter needs, matching `dmabuf::linux`'s export flags.
pub const VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2: u32 = 0x4000_0000;
/// `VASurfaceAttribMemoryType` (surface-attribute enum value 6 in va.h).
pub const VA_SURFACE_ATTRIB_MEMORY_TYPE: u32 = 6;
/// `VASurfaceAttribPixelFormat` (surface-attribute enum value 1 in va.h): the
/// fourcc a `vaCreateSurfaces` call allocates the surface in.
pub const VA_SURFACE_ATTRIB_PIXEL_FORMAT: u32 = 1;
/// `VA_FOURCC_NV12` (va.h): the two-plane 8-bit 4:2:0 fourcc every surface this
/// session creates carries in its `VASurfaceAttribPixelFormat` attribute.
pub const VA_FOURCC_NV12: u32 = 0x3231_564e;
/// `VA_SURFACE_ATTRIB_SETTABLE` (va.h surface-attribute flag): the capability
/// word `vaQuerySurfaceAttributes` reports for attributes settable through
/// `vaCreateSurfaces`. Create inputs carry `flags = 0` (see
/// [`surface_create_attribs`]); this constant names the reported capability.
pub const VA_SURFACE_ATTRIB_SETTABLE: u32 = 0x0000_0002;
/// `VAGenericValueTypeInteger`.
pub const VA_GENERIC_VALUE_TYPE_INTEGER: u32 = 1;
/// `VA_PROGRESSIVE` (vaCreateContext flag for progressive pictures).
pub const VA_PROGRESSIVE: i32 = 0x1;
/// `VA_SLICE_DATA_FLAG_ALL` (the whole slice is in its data buffer).
pub const VA_SLICE_DATA_FLAG_ALL: u32 = 0x00;
/// `VA_PICTURE_H264_INVALID`.
pub const VA_PICTURE_H264_INVALID: u32 = 0x0000_0001;
/// `VA_PICTURE_H264_TOP_FIELD`.
pub const VA_PICTURE_H264_TOP_FIELD: u32 = 0x0000_0002;
/// `VA_PICTURE_H264_BOTTOM_FIELD`.
pub const VA_PICTURE_H264_BOTTOM_FIELD: u32 = 0x0000_0004;
/// `VA_PICTURE_H264_SHORT_TERM_REFERENCE`.
pub const VA_PICTURE_H264_SHORT_TERM_REFERENCE: u32 = 0x0000_0008;
/// `VA_PICTURE_H264_LONG_TERM_REFERENCE`.
pub const VA_PICTURE_H264_LONG_TERM_REFERENCE: u32 = 0x0000_0010;
/// `VA_PICTURE_HEVC_INVALID`.
pub const VA_PICTURE_HEVC_INVALID: u32 = 0x0000_0001;
/// `VA_PICTURE_HEVC_FIELD_PIC`.
pub const VA_PICTURE_HEVC_FIELD_PIC: u32 = 0x0000_0002;
/// `VA_PICTURE_HEVC_BOTTOM_FIELD`.
pub const VA_PICTURE_HEVC_BOTTOM_FIELD: u32 = 0x0000_0004;
/// `VA_PICTURE_HEVC_LONG_TERM_REFERENCE`.
pub const VA_PICTURE_HEVC_LONG_TERM_REFERENCE: u32 = 0x0000_0008;
/// `VA_PICTURE_HEVC_RPS_ST_CURR_BEFORE`.
pub const VA_PICTURE_HEVC_RPS_ST_CURR_BEFORE: u32 = 0x0000_0010;
/// `VA_PICTURE_HEVC_RPS_ST_CURR_AFTER`.
pub const VA_PICTURE_HEVC_RPS_ST_CURR_AFTER: u32 = 0x0000_0020;
/// `VA_PICTURE_HEVC_RPS_ST_CURR_LT` — long-term reference used by the current picture.
pub const VA_PICTURE_HEVC_RPS_ST_CURR_LT: u32 = 0x0000_0040;

/// `VAProfile` for an H.264 SPS `profile_idc` (constrained baseline keeps its own
/// VA profile, as in the V4L2 control mapping): 66 → baseline/constrained, 77 Main,
/// 88 → Main (no VA Extended profile; the rung's streams are High/Main in practice —
/// refused below rather than mislabelled), 100 High, 110 High10, 122 High422,
/// 244 High444 Predictive. `None` for anything else.
pub fn h264_va_profile(profile_idc: u32, constrained_baseline: bool) -> Option<i32> {
    Some(match profile_idc {
        66 if constrained_baseline => VA_PROFILE_H264_CONSTRAINED_BASELINE,
        66 => VA_PROFILE_H264_BASELINE,
        77 => VA_PROFILE_H264_MAIN,
        100 => VA_PROFILE_H264_HIGH,
        110 => VA_PROFILE_H264_HIGH10,
        122 => VA_PROFILE_H264_HIGH422,
        244 => VA_PROFILE_H264_HIGH444_PREDICTIVE,
        _ => return None,
    })
}

/// `VAProfile` for an HEVC `general_profile_idc`: 1 Main, 2 Main10.
pub fn hevc_va_profile(profile_idc: u8) -> Option<i32> {
    Some(match profile_idc {
        1 => VA_PROFILE_HEVC_MAIN,
        2 => VA_PROFILE_HEVC_MAIN10,
        _ => return None,
    })
}

/// Why a VA-API session could not be opened or a picture could not be decoded.
/// Mirrors `V4l2DecodeError`'s shape: typed and visible, never a silent fallback.
#[derive(Debug)]
pub enum VaapiDecodeError {
    /// No libva, display, profile/entrypoint, RT format or exportable surface memory
    /// offers this session; the message names what was probed and what was missing.
    Unsupported(String),
    /// A libva call returned a non-success `VAStatus` (status, operation).
    Va(i32, &'static str),
    /// Session parameters or a picture this module refuses (codec, bit depth, chroma,
    /// interlace, size, entry-point subsets over capacity, a builder field that
    /// does not fit).
    BadParams(&'static str),
    /// Every surface is leased to a shown picture or is a live reference: decoding this
    /// access unit would overwrite one of them. The caller drops a lease (the presenter
    /// replaces the held picture) and the next access unit retries; counted, not hidden.
    PipelineFull,
    /// The picture predicts from a picture the session does not hold (HEVC picture order
    /// count, or AV1 reference slot): lost on the way, or from before the session opened.
    /// Nothing changed; only a key frame or a picture built on held ones decodes.
    MissingReference(i32),
    /// A size computation overflowed or a value does not fit the VA struct field.
    Overflow,
}

impl fmt::Display for VaapiDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(why) => write!(f, "unsupported: {why}"),
            Self::Va(status, op) => write!(f, "{op} failed (VAStatus {status:#x})"),
            Self::BadParams(why) => f.write_str(why),
            Self::PipelineFull => write!(f, "every surface is leased or referenced"),
            Self::MissingReference(reference) => {
                write!(f, "reference picture {reference} is missing")
            }
            Self::Overflow => write!(f, "value does not fit the VA-API struct field"),
        }
    }
}

impl std::error::Error for VaapiDecodeError {}

type Result<T> = std::result::Result<T, VaapiDecodeError>;

fn unsupported<T>(why: impl Into<String>) -> Result<T> {
    Err(VaapiDecodeError::Unsupported(why.into()))
}

fn bad_params<T>(why: &'static str) -> Result<T> {
    Err(VaapiDecodeError::BadParams(why))
}

// ---- checked-in VA structs (repr(C), layouts from the fetched headers) ----

/// `VAConfigAttrib` (va.h): attribute type + 32-bit value (an RT-format mask or a max
/// dimension, per `type`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaConfigAttrib {
    pub attrib_type: u32,
    pub value: u32,
}

/// `VAGenericValue` (va.h): a type word followed by the value union. The union
/// holds pointer/function members, so on 64-bit targets it is 8-byte aligned:
/// four padding bytes sit between `value_type` and `i`, and `i` occupies the
/// union's low word (`reserved` is its high word). On 32-bit targets the union
/// is 4 bytes: no padding, no high word. (The previous layout put `i` at
/// offset 4 — that padding word — so every `vaQuerySurfaceAttributes` mem-type
/// mask read back as 0 on iHD, NUC-verified.)
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaGenericValue {
    pub value_type: u32,
    #[cfg(target_pointer_width = "64")]
    pub padding: u32,
    pub i: i32,
    #[cfg(target_pointer_width = "64")]
    pub reserved: u32,
}

impl VaGenericValue {
    /// The integer generic value (`VAGenericValueTypeInteger`) this module sets
    /// and reads: mem-type masks travel in its `i` member.
    pub fn integer(i: i32) -> Self {
        Self {
            value_type: VA_GENERIC_VALUE_TYPE_INTEGER,
            i,
            ..Default::default()
        }
    }
}

/// `VASurfaceAttrib` (va.h): type, flags, generic value.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaSurfaceAttrib {
    pub attrib_type: u32,
    pub flags: u32,
    pub value: VaGenericValue,
}

/// The supported surface memory-type mask from `vaQuerySurfaceAttributes`
/// results: the OR of every `VASurfaceAttribMemoryType` entry's integer value
/// (drivers return one such entry; OR-ing also tolerates repeats). Pure so the
/// parsing tests on any host with synthetic attrib arrays.
pub fn surface_mem_type_mask(attribs: &[VaSurfaceAttrib]) -> u32 {
    attribs
        .iter()
        .filter(|attrib| attrib.attrib_type == VA_SURFACE_ATTRIB_MEMORY_TYPE)
        .fold(0u32, |mask, attrib| mask | attrib.value.i as u32)
}

/// The exportable surface memory type a queried mask prefers: DRM-PRIME-2 (the
/// type `crate::dmabuf` exports leases as) when offered, else the native VA
/// type, else `None` (no usable surface memory — the session refuses). Pure.
pub fn pick_surface_mem_type(mask: u32) -> Option<u32> {
    if mask & VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2 != 0 {
        Some(VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2)
    } else if mask & VA_SURFACE_ATTRIB_MEM_TYPE_VA != 0 {
        Some(VA_SURFACE_ATTRIB_MEM_TYPE_VA)
    } else {
        None
    }
}

/// Whether `vendor` (the `vaQueryVendorString` answer) names a driver that
/// cannot take a `VASurfaceAttribMemoryType` attribute in `vaCreateSurfaces`:
/// FFmpeg's `AV_VAAPI_DRIVER_QUIRK_ATTRIB_MEMTYPE` case (hwcontext_vaapi.c:
/// "Intel iHD" matched on "ubit", and its frames allocation then omits the
/// mem-type attrib — the driver defaults to a native VA allocation, which it
/// can still export as DRM-PRIME-2). Pure so the match tests on any host.
pub fn surface_mem_type_attrib_unsupported_by(vendor: &str) -> bool {
    let vendor = vendor.to_ascii_lowercase();
    vendor.contains("ubit") || vendor.contains("ihd")
}

/// The attribute list one `vaCreateSurfaces` batch carries, following FFmpeg's
/// frames allocation (`vaapi_frames_init` in hwcontext_vaapi.c, fed by
/// `vaapi_decode_find_best_format` in vaapi_decode.c): always a
/// `VASurfaceAttribPixelFormat` naming the NV12 fourcc (the RT-format argument
/// alone does not pin the allocated format on every driver — iHD is documented
/// in FFmpeg as ignoring it), plus a native-VA mem-type attrib unless the
/// driver carries the iHD `ATTRIB_MEMTYPE` quirk, in which case FFmpeg omits
/// only the mem-type attrib and still sets the pixel format. Pure so the list
/// tests on any host.
///
/// The `flags` word is 0 on create inputs, not `VA_SURFACE_ATTRIB_SETTABLE`:
/// the SETTABLE/GETTABLE bits are the capability words `vaQuerySurfaceAttributes`
/// *reports*, and the NUC iHD run reached `vaCreateContext` 0x2 with surfaces
/// created from SETTABLE-flagged attribs while a plain C reproducer carrying
/// the byte-identical attrib with `flags = 0` opened the same context fine —
/// that word was the one remaining byte-level divergence from the proven
/// array, so create attribs now match it exactly (pinned word-by-word in
/// `va_create_attribs_carry_the_proven_c_words`).
pub fn surface_create_attribs(mem_type_attrib_unsupported: bool) -> Vec<VaSurfaceAttrib> {
    let mut attribs = vec![VaSurfaceAttrib {
        attrib_type: VA_SURFACE_ATTRIB_PIXEL_FORMAT,
        flags: 0,
        value: VaGenericValue::integer(VA_FOURCC_NV12 as i32),
    }];
    if !mem_type_attrib_unsupported {
        attribs.push(VaSurfaceAttrib {
            attrib_type: VA_SURFACE_ATTRIB_MEMORY_TYPE,
            flags: 0,
            value: VaGenericValue::integer(VA_SURFACE_ATTRIB_MEM_TYPE_VA as i32),
        });
    }
    attribs
}

/// The attribute list one `vaCreateConfig` call carries: the single
/// `VAConfigAttribRTFormat` a `vaGetConfigAttributes` answer offered, masked
/// to the one format this session allocates (`VA_RT_FORMAT_YUV420`, the NV12
/// render target). Passing the queried mask (rather than `NULL, 0`) pins the
/// config to an NV12-capable atom on drivers that select decode configs by
/// RT format; iHD instead selects by slice-mode/encryption/processing and
/// ignores the RT-format entry (media_libva_caps.cpp `CreateDecConfig`), so
/// the entry is inert there but required-correct everywhere else. The caller
/// refuses a mask without `VA_RT_FORMAT_YUV420` before reaching this. Pure
/// so the list tests on any host.
pub fn config_create_attribs(rt_format_mask: u32) -> Vec<VaConfigAttrib> {
    vec![VaConfigAttrib {
        attrib_type: VA_CONFIG_ATTRIB_RT_FORMAT,
        value: rt_format_mask & VA_RT_FORMAT_YUV420,
    }]
}

/// `VAPictureH264` (va.h). `VA_PADDING_LOW` is 4.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaPictureH264 {
    pub picture_id: u32,
    pub frame_idx: u32,
    pub flags: u32,
    pub top_field_order_cnt: i32,
    pub bottom_field_order_cnt: i32,
    pub va_reserved: [u32; 4],
}

/// `VAPictureParameterBufferH264` (va.h). The two bitfield unions are kept as their
/// raw words; the builders pack them in header order (LSB-first, the x86_64/aarch64
/// C layout): `seq_fields` — chroma_format_idc:2, residual_colour_transform_flag:1,
/// gaps_in_frame_num_value_allowed_flag:1, frame_mbs_only_flag:1,
/// mb_adaptive_frame_field_flag:1, direct_8x8_inference_flag:1, MinLumaBiPredSize8x8:1,
/// log2_max_frame_num_minus4:4, pic_order_cnt_type:2,
/// log2_max_pic_order_cnt_lsb_minus4:4, delta_pic_order_always_zero_flag:1;
/// `pic_fields` — entropy_coding_mode_flag:1, weighted_pred_flag:1,
/// weighted_bipred_idc:2, transform_8x8_mode_flag:1, field_pic_flag:1,
/// constrained_intra_pred_flag:1, pic_order_present_flag:1,
/// deblocking_filter_control_present_flag:1, redundant_pic_cnt_present_flag:1,
/// reference_pic_flag:1.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaPictureParamsH264 {
    pub curr_pic: VaPictureH264,
    pub reference_frames: [VaPictureH264; 16],
    pub picture_width_in_mbs_minus1: u16,
    pub picture_height_in_mbs_minus1: u16,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub num_ref_frames: u8,
    pub seq_fields: u32,
    pub num_slice_groups_minus1: u8,
    pub slice_group_map_type: u8,
    pub slice_group_change_rate_minus1: u16,
    pub pic_init_qp_minus26: i8,
    pub pic_init_qs_minus26: i8,
    pub chroma_qp_index_offset: i8,
    pub second_chroma_qp_index_offset: i8,
    pub pic_fields: u32,
    pub frame_num: u16,
    pub va_reserved: [u32; 8],
}

/// `VAIQMatrixBufferH264` (va.h). Manual `Default`: `[u8; 64]` arrays have no
/// derived `Default` past the std array-size limit.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaIqMatrixH264 {
    pub scaling_list_4x4: [[u8; 16]; 6],
    pub scaling_list_8x8: [[u8; 64]; 2],
    pub va_reserved: [u32; 4],
}

impl Default for VaIqMatrixH264 {
    fn default() -> Self {
        Self {
            scaling_list_4x4: [[0; 16]; 6],
            scaling_list_8x8: [[0; 64]; 2],
            va_reserved: [0; 4],
        }
    }
}

/// `VASliceParameterBufferH264` (va.h).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaSliceParamsH264 {
    pub slice_data_size: u32,
    pub slice_data_offset: u32,
    pub slice_data_flag: u32,
    pub slice_data_bit_offset: u16,
    pub first_mb_in_slice: u16,
    pub slice_type: u8,
    pub direct_spatial_mv_pred_flag: u8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub cabac_init_idc: u8,
    pub slice_qp_delta: i8,
    pub disable_deblocking_filter_idc: u8,
    pub slice_alpha_c0_offset_div2: i8,
    pub slice_beta_offset_div2: i8,
    pub ref_pic_list0: [VaPictureH264; 32],
    pub ref_pic_list1: [VaPictureH264; 32],
    pub luma_log2_weight_denom: u8,
    pub chroma_log2_weight_denom: u8,
    pub luma_weight_l0_flag: u8,
    pub luma_weight_l0: [i16; 32],
    pub luma_offset_l0: [i16; 32],
    pub chroma_weight_l0_flag: u8,
    pub chroma_weight_l0: [[i16; 2]; 32],
    pub chroma_offset_l0: [[i16; 2]; 32],
    pub luma_weight_l1_flag: u8,
    pub luma_weight_l1: [i16; 32],
    pub luma_offset_l1: [i16; 32],
    pub chroma_weight_l1_flag: u8,
    pub chroma_weight_l1: [[i16; 2]; 32],
    pub chroma_offset_l1: [[i16; 2]; 32],
    pub va_reserved: [u32; 4],
}

/// `VAPictureHEVC` (va.h).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaPictureHevc {
    pub picture_id: u32,
    pub pic_order_cnt: i32,
    pub flags: u32,
    pub va_reserved: [u32; 4],
}

/// `VAPictureParameterBufferHEVC` (va_dec_hevc.h). Bitfield words kept raw, packed by
/// the builder in header order: `pic_fields` — chroma_format_idc:2,
/// separate_colour_plane_flag:1, pcm_enabled_flag:1, scaling_list_enabled_flag:1,
/// transform_skip_enabled_flag:1, amp_enabled_flag:1,
/// strong_intra_smoothing_enabled_flag:1, sign_data_hiding_enabled_flag:1,
/// constrained_intra_pred_flag:1, cu_qp_delta_enabled_flag:1, weighted_pred_flag:1,
/// weighted_bipred_flag:1, transquant_bypass_enabled_flag:1, tiles_enabled_flag:1,
/// entropy_coding_sync_enabled_flag:1, pps_loop_filter_across_slices_enabled_flag:1,
/// loop_filter_across_tiles_enabled_flag:1, pcm_loop_filter_disabled_flag:1,
/// NoPicReorderingFlag:1, NoBiPredFlag:1, ReservedBits:11; `slice_parsing_fields` —
/// lists_modification_present_flag:1, long_term_ref_pics_present_flag:1,
/// sps_temporal_mvp_enabled_flag:1, cabac_init_present_flag:1,
/// output_flag_present_flag:1, dependent_slice_segments_enabled_flag:1,
/// pps_slice_chroma_qp_offsets_present_flag:1, sample_adaptive_offset_enabled_flag:1,
/// deblocking_filter_override_enabled_flag:1, pps_disable_deblocking_filter_flag:1,
/// slice_segment_header_extension_present_flag:1, RapPicFlag:1, IdrPicFlag:1,
/// IntraPicFlag:1, ReservedBits:18.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaPictureParamsHevc {
    pub curr_pic: VaPictureHevc,
    pub reference_frames: [VaPictureHevc; 15],
    pub pic_width_in_luma_samples: u16,
    pub pic_height_in_luma_samples: u16,
    pub pic_fields: u32,
    pub sps_max_dec_pic_buffering_minus1: u8,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub pcm_sample_bit_depth_luma_minus1: u8,
    pub pcm_sample_bit_depth_chroma_minus1: u8,
    pub log2_min_luma_coding_block_size_minus3: u8,
    pub log2_diff_max_min_luma_coding_block_size: u8,
    pub log2_min_transform_block_size_minus2: u8,
    pub log2_diff_max_min_transform_block_size: u8,
    pub log2_min_pcm_luma_coding_block_size_minus3: u8,
    pub log2_diff_max_min_pcm_luma_coding_block_size: u8,
    pub max_transform_hierarchy_depth_intra: u8,
    pub max_transform_hierarchy_depth_inter: u8,
    pub init_qp_minus26: i8,
    pub diff_cu_qp_delta_depth: u8,
    pub pps_cb_qp_offset: i8,
    pub pps_cr_qp_offset: i8,
    pub log2_parallel_merge_level_minus2: u8,
    pub num_tile_columns_minus1: u8,
    pub num_tile_rows_minus1: u8,
    pub column_width_minus1: [u16; 19],
    pub row_height_minus1: [u16; 21],
    pub slice_parsing_fields: u32,
    pub log2_max_pic_order_cnt_lsb_minus4: u8,
    pub num_short_term_ref_pic_sets: u8,
    pub num_long_term_ref_pic_sps: u8,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub pps_beta_offset_div2: i8,
    pub pps_tc_offset_div2: i8,
    pub num_extra_slice_header_bits: u8,
    pub st_rps_bits: u32,
    pub va_reserved: [u32; 8],
}

/// `VASliceParameterBufferHEVC` (va_dec_hevc.h, long format). `long_slice_flags` is the
/// header's `LongSliceFlags` union word, packed in header order: LastSliceOfPic:1,
/// dependent_slice_segment_flag:1, slice_type:2, color_plane_id:2, slice_sao_luma_flag:1,
/// slice_sao_chroma_flag:1, mvd_l1_zero_flag:1, cabac_init_flag:1,
/// slice_temporal_mvp_enabled_flag:1, slice_deblocking_filter_disabled_flag:1,
/// collocated_from_l0_flag:1, slice_loop_filter_across_slices_enabled_flag:1,
/// reserved:18.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaSliceParamsHevc {
    pub slice_data_size: u32,
    pub slice_data_offset: u32,
    pub slice_data_flag: u32,
    pub slice_data_byte_offset: u32,
    pub slice_segment_address: u32,
    pub ref_pic_list: [[u8; 15]; 2],
    pub long_slice_flags: u32,
    pub collocated_ref_idx: u8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub slice_qp_delta: i8,
    pub slice_cb_qp_offset: i8,
    pub slice_cr_qp_offset: i8,
    pub slice_beta_offset_div2: i8,
    pub slice_tc_offset_div2: i8,
    pub luma_log2_weight_denom: u8,
    pub delta_chroma_log2_weight_denom: i8,
    pub delta_luma_weight_l0: [i8; 15],
    pub luma_offset_l0: [i8; 15],
    pub delta_chroma_weight_l0: [[i8; 2]; 15],
    pub chroma_offset_l0: [[i8; 2]; 15],
    pub delta_luma_weight_l1: [i8; 15],
    pub luma_offset_l1: [i8; 15],
    pub delta_chroma_weight_l1: [[i8; 2]; 15],
    pub chroma_offset_l1: [[i8; 2]; 15],
    pub five_minus_max_num_merge_cand: u8,
    pub num_entry_point_offsets: u16,
    pub entry_offset_to_subset_array: u16,
    pub slice_data_num_emu_prevn_bytes: u16,
    pub va_reserved: [u32; 2],
}

/// `VAIQMatrixBufferHEVC` (va_dec_hevc.h). Manual `Default` as `VaIqMatrixH264`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaIqMatrixHevc {
    pub scaling_list_4x4: [[u8; 16]; 6],
    pub scaling_list_8x8: [[u8; 64]; 6],
    pub scaling_list_16x16: [[u8; 64]; 6],
    pub scaling_list_32x32: [[u8; 64]; 2],
    pub scaling_list_dc_16x16: [u8; 6],
    pub scaling_list_dc_32x32: [u8; 2],
    pub va_reserved: [u32; 4],
}

impl Default for VaIqMatrixHevc {
    fn default() -> Self {
        Self {
            scaling_list_4x4: [[0; 16]; 6],
            scaling_list_8x8: [[0; 64]; 6],
            scaling_list_16x16: [[0; 64]; 6],
            scaling_list_32x32: [[0; 64]; 2],
            scaling_list_dc_16x16: [0; 6],
            scaling_list_dc_32x32: [0; 2],
            va_reserved: [0; 4],
        }
    }
}

// ---- pure picture-entry helpers ----

/// One H.264 DPB entry the builders consume: a pool surface plus its identity
/// (`frame_idx` is the frame number or long-term index), field POCs and reference
/// flags as the session computed them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaRefH264 {
    pub surface: u32,
    pub frame_idx: u32,
    pub flags: u32,
    pub top_poc: i32,
    pub bottom_poc: i32,
}

/// The `VAPictureH264` for one entry.
pub fn h264_picture_entry(reference: VaRefH264) -> VaPictureH264 {
    VaPictureH264 {
        picture_id: reference.surface,
        frame_idx: reference.frame_idx,
        flags: reference.flags,
        top_field_order_cnt: reference.top_poc,
        bottom_field_order_cnt: reference.bottom_poc,
        va_reserved: [0; 4],
    }
}

/// The invalid `VAPictureH264` filler (no surface, `VA_PICTURE_H264_INVALID`).
pub fn invalid_h264_picture() -> VaPictureH264 {
    VaPictureH264 {
        picture_id: VA_INVALID_SURFACE,
        frame_idx: VA_INVALID_SURFACE,
        flags: VA_PICTURE_H264_INVALID,
        ..Default::default()
    }
}

/// One HEVC DPB entry: a pool surface, its POC and the current-picture flags
/// (`RPS_ST_CURR_BEFORE`/`AFTER`/`LT_CURR`) the session computed from this picture's
/// reference picture set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaRefHevc {
    pub surface: u32,
    pub poc: i32,
    pub flags: u32,
}

/// The `VAPictureHEVC` for one entry.
pub fn hevc_picture_entry(reference: VaRefHevc) -> VaPictureHevc {
    VaPictureHevc {
        picture_id: reference.surface,
        pic_order_cnt: reference.poc,
        flags: reference.flags,
        va_reserved: [0; 4],
    }
}

/// The invalid `VAPictureHEVC` filler (no surface, `VA_PICTURE_HEVC_INVALID`).
pub fn invalid_hevc_picture() -> VaPictureHevc {
    VaPictureHevc {
        picture_id: VA_INVALID_SURFACE,
        flags: VA_PICTURE_HEVC_INVALID,
        ..Default::default()
    }
}

/// Resolve a long-term entry once for both the VA picture and its slice lists.
/// An explicit MSB cycle distinguishes the retained IDR from later pictures
/// whose low bits repeat. Without a cycle, only a unique live match is valid.
fn hevc_long_term_reference(
    info: &HevcPictureInfo,
    index: usize,
    occupied: &[PoolEntry],
) -> Result<Option<i32>> {
    if info.delta_poc_msb_present_flag.get(index) == Some(&true) {
        return long_term_poc(info, index)
            .map(Some)
            .ok_or(VaapiDecodeError::Overflow);
    }
    let lsb = long_term_lsb_lt(info, index);
    let mut candidates = occupied
        .iter()
        .filter(|entry| entry.is_reference && entry.poc_lsb as i32 == lsb);
    let matched = candidates.next();
    if candidates.next().is_some() {
        return bad_params("ambiguous HEVC long-term reference without a POC cycle");
    }
    Ok(matched.map(|entry| entry.poc))
}

/// The pictures `info` may predict from, in the order of [`active_references`]: the POC of
/// each (its low bits where nothing else is known) and whether `occupied` has it. Only a
/// picture some slice predicts from must not have been lost.
fn hevc_used_references(
    info: &HevcPictureInfo,
    occupied: &[PoolEntry],
    long_term: &[Option<i32>],
) -> Result<smallvec::SmallVec<[(i32, bool); 16]>> {
    let mut used = smallvec::SmallVec::new();
    if info.is_idr {
        return Ok(used);
    }
    let held = |poc: i32| {
        occupied
            .iter()
            .any(|entry| entry.is_reference && entry.poc == poc)
    };
    let st = &info.short_term_ref_pic_set;
    for (deltas, flags) in [
        (&st.delta_poc_s0, &st.used_by_curr_pic_s0),
        (&st.delta_poc_s1, &st.used_by_curr_pic_s1),
    ] {
        for (&delta, _) in deltas.iter().zip(flags).filter(|&(_, &used)| used) {
            let poc = info
                .poc
                .checked_add(delta)
                .ok_or(VaapiDecodeError::Overflow)?;
            used.push((poc, held(poc)));
        }
    }
    for (index, poc) in long_term.iter().enumerate() {
        if long_term_used(info, index) {
            used.push(match *poc {
                Some(poc) => (poc, held(poc)),
                None => (long_term_lsb_lt(info, index), false),
            });
        }
    }
    let needed = needed_references(info);
    for (position, &(poc, held)) in used.iter().enumerate() {
        if !held && needed >> position & 1 == 1 {
            return Err(VaapiDecodeError::MissingReference(poc));
        }
    }
    Ok(used)
}

/// None retires a picture. A picture retained for future use still needs its
/// surface even when the current slice does not reference it.
fn hevc_curr_flags(info: &HevcPictureInfo, poc: i32, long_term: &[Option<i32>]) -> Option<u32> {
    if let Some(index) = long_term.iter().position(|p| *p == Some(poc)) {
        let mut flags = VA_PICTURE_HEVC_LONG_TERM_REFERENCE;
        if long_term_used(info, index) {
            flags |= VA_PICTURE_HEVC_RPS_ST_CURR_LT;
        }
        return Some(flags);
    }
    let delta = poc.checked_sub(info.poc)?;
    let st = &info.short_term_ref_pic_set;
    for (deltas, used, flag) in [
        (
            &st.delta_poc_s0,
            &st.used_by_curr_pic_s0,
            VA_PICTURE_HEVC_RPS_ST_CURR_BEFORE,
        ),
        (
            &st.delta_poc_s1,
            &st.used_by_curr_pic_s1,
            VA_PICTURE_HEVC_RPS_ST_CURR_AFTER,
        ),
    ] {
        if let Some(index) = deltas.iter().position(|d| *d == delta) {
            return Some(if used.get(index) == Some(&true) {
                flag
            } else {
                0
            });
        }
    }
    None
}

// ---- session parameters (pure normalisation, mirroring v4l2's) ----

/// The parameters one VA-API session opens with, normalised so open never reaches
/// into codec-specific shapes: the H.264 constructor translates `CodecParams`, the
/// HEVC one `HevcParams`, the AV1 one `Av1SeqParams`. 8-bit 4:2:0 progressive (frame)
/// pictures only — every other shape refuses visibly (`BadParams`), never a guessed VA
/// profile. A stream whose parameters no longer equal the open session's needs a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaSessionParams {
    pub codec: Codec,
    /// The `VAProfile` this session creates its config with.
    pub profile: i32,
    /// The size of the session's surfaces.
    pub coded_width: u32,
    pub coded_height: u32,
    pub max_num_ref_frames: u32,
    /// H.264 `log2_max_frame_num_minus4` (0 for the others, which do not use it).
    pub log2_max_frame_num_minus4: u8,
}

impl fmt::Display for VaSessionParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}x{}, VA profile {}, {} references",
            self.coded_width, self.coded_height, self.profile, self.max_num_ref_frames
        )
    }
}

#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "the session is Linux-only; its parameter translation tests everywhere"
    )
)]
impl VaSessionParams {
    /// The surfaces a session needs while `held` pictures are outside the decoder, waiting to
    /// be shown or on the screen: those, the references and the picture being decoded.
    fn surface_count(self, held: usize) -> usize {
        (self.max_num_ref_frames as usize).clamp(2, MAX_DPB_SLOTS) + 1 + held
    }

    /// From H.264 parser parameters (`PictureInfo::params`).
    pub fn h264(params: &CodecParams) -> Result<Self> {
        if params.codec != Codec::H264 {
            return bad_params("H.264 parameters for an H.264 VA-API session");
        }
        if params.chroma_format_idc != 1 {
            return bad_params("only 4:2:0 H.264 opens a VA-API session");
        }
        let h264 = params.h264.as_ref().ok_or(VaapiDecodeError::BadParams(
            "H.264 parameters carry no H.264 detail",
        ))?;
        if h264.separate_colour_plane_flag {
            return bad_params("separate-colour-plane H.264 opens no VA-API session");
        }
        if !h264.frame_mbs_only_flag {
            return bad_params("field/interlaced H.264 opens no VA-API session (frames only)");
        }
        if params.bit_depth_luma != 8 || params.bit_depth_chroma != 8 {
            return bad_params("only 8-bit H.264 opens a VA-API session");
        }
        if params.coded_width == 0 || params.coded_height == 0 {
            return bad_params("coded size is zero");
        }
        let profile = h264_va_profile(params.profile_idc, h264.constraint_set1_flag).ok_or(
            VaapiDecodeError::BadParams("no VA-API profile for this H.264 profile_idc"),
        )?;
        Ok(Self {
            codec: Codec::H264,
            profile,
            coded_width: params.coded_width,
            coded_height: params.coded_height,
            max_num_ref_frames: params.max_num_ref_frames,
            log2_max_frame_num_minus4: h264.log2_max_frame_num_minus4,
        })
    }

    /// From HEVC parser parameters (`HevcPictureInfo::params`).
    pub fn hevc(params: &HevcParams) -> Result<Self> {
        if params.chroma_format_idc != 1 || params.separate_colour_plane_flag {
            return bad_params("only 4:2:0 HEVC opens a VA-API session");
        }
        if params.bit_depth_luma_minus8 != 0 || params.bit_depth_chroma_minus8 != 0 {
            return bad_params("only 8-bit HEVC opens a VA-API session");
        }
        if params.vui.as_ref().is_some_and(|vui| vui.field_seq_flag) {
            return bad_params("field-sequence HEVC opens no VA-API session (frames only)");
        }
        if params.coded_width == 0 || params.coded_height == 0 {
            return bad_params("coded size is zero");
        }
        let profile = hevc_va_profile(params.profile_tier_level.general_profile_idc).ok_or(
            VaapiDecodeError::BadParams("no VA-API profile for this HEVC profile"),
        )?;
        Ok(Self {
            codec: Codec::Hevc,
            profile,
            coded_width: params.coded_width,
            coded_height: params.coded_height,
            max_num_ref_frames: u32::from(
                params
                    .max_dec_pic_buffering_minus1
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or_default()
                    .saturating_add(1),
            ),
            log2_max_frame_num_minus4: 0,
        })
    }

    /// From AV1 sequence parameters (`Av1PictureInfo::params`). The surfaces take the
    /// sequence's largest frame, since a driver refuses a frame larger than its surface.
    pub fn av1(params: &Av1SeqParams) -> Result<Self> {
        if params.seq_profile != 0 || params.mono_chrome {
            return bad_params("only 4:2:0 AV1 opens a VA-API session");
        }
        if params.bit_depth != 8 {
            return bad_params("only 8-bit AV1 opens a VA-API session");
        }
        if params.max_frame_width == 0 || params.max_frame_height == 0 {
            return bad_params("coded size is zero");
        }
        Ok(Self {
            codec: Codec::Av1,
            profile: VA_PROFILE_AV1_PROFILE0,
            coded_width: params.max_frame_width,
            coded_height: params.max_frame_height,
            max_num_ref_frames: av1::REFERENCE_SLOTS as u32,
            log2_max_frame_num_minus4: 0,
        })
    }
}

// ---- pure surface pool ----

/// One occupied pool slot's identity, stamped when its picture decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolEntry {
    pub slot: usize,
    pub poc: i32,
    pub poc_lsb: u32,
    pub frame_num: u32,
    pub bottom_poc: i32,
    pub is_reference: bool,
    pub pinned: bool,
}

#[derive(Clone, Copy, Debug)]
struct PoolSlot {
    entry: Option<PoolEntry>,
    lease_count: u32,
}

/// Surface-pool accounting, pure so the reuse rules test on any host. A surface may
/// be (re)allocated only when it is not leased to a shown picture, not pinned
/// (long-term), and its current occupant POC is not among the protected references
/// the next picture names. The session wraps this in its state mutex and mirrors
/// every stamp with the VA-API decode that fills the surface.
#[derive(Clone, Debug)]
pub struct SurfacePool {
    slots: Vec<PoolSlot>,
}

impl SurfacePool {
    pub fn new(count: usize) -> Self {
        Self {
            slots: vec![
                PoolSlot {
                    entry: None,
                    lease_count: 0
                };
                count
            ],
        }
    }

    pub fn slots(&self) -> usize {
        self.slots.len()
    }

    /// Whether a picture outside the decoder still holds the surface of `slot`.
    fn is_leased(&self, slot: usize) -> bool {
        self.slots
            .get(slot)
            .is_some_and(|state| state.lease_count != 0)
    }

    /// Picks the surface slot the next decoded picture goes into: the first empty,
    /// unleased slot, else the lowest-POC occupied slot that is unleased, unpinned
    /// and not in `protected_pocs`. `None` (every surface leased or referenced) is
    /// the session's visible `PipelineFull`.
    pub fn alloc(&self, protected_pocs: &[i32]) -> Option<usize> {
        if let Some(index) = self
            .slots
            .iter()
            .position(|slot| slot.entry.is_none() && slot.lease_count == 0)
        {
            return Some(index);
        }
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let entry = slot.entry?;
                (slot.lease_count == 0 && !entry.pinned && !protected_pocs.contains(&entry.poc))
                    .then_some((entry.poc, index))
            })
            .min()
            .map(|(_, index)| index)
    }

    /// Stamps a decoded picture into `slot` (its previous occupant is gone).
    pub fn stamp(&mut self, entry: PoolEntry) {
        if let Some(slot) = self.slots.get_mut(entry.slot) {
            slot.entry = Some(entry);
        }
    }

    /// Registers one more live lease on `slot`; returns the count.
    pub fn acquire_lease(&mut self, slot: usize) -> u32 {
        match self.slots.get_mut(slot) {
            Some(state) => {
                state.lease_count = state.lease_count.saturating_add(1);
                state.lease_count
            }
            None => 0,
        }
    }

    /// Drops one lease on `slot` (saturating); the surface becomes allocatable again
    /// once its count reaches 0 (and it is no longer a protected reference).
    pub fn release_lease(&mut self, slot: usize) {
        if let Some(state) = self.slots.get_mut(slot) {
            state.lease_count = state.lease_count.saturating_sub(1);
        }
    }

    /// Forgets every reference, for a picture that starts over. A leased surface stays
    /// unallocatable until its lease drops.
    fn clear_occupants(&mut self) {
        for slot in &mut self.slots {
            slot.entry = None;
        }
    }

    /// Occupied slots in slot order (the DPB contents for the next picture's
    /// parameter buffer, after the caller's reference filtering).
    pub fn occupied(&self) -> Vec<PoolEntry> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                slot.entry.map(|entry| PoolEntry {
                    slot: index,
                    ..entry
                })
            })
            .collect()
    }
}

/// Raster positions of a square block's entries in the order the codec scans them: HEVC goes
/// up each diagonal, H.264's zigzag down every other one.
const fn scan_order<const N: usize>(side: usize, zigzag: bool) -> [u8; N] {
    let mut order = [0; N];
    let (mut at, mut diagonal) = (0, 0);
    while at < N {
        let mut step = 0;
        while step <= diagonal {
            let (x, y) = if zigzag && diagonal % 2 == 1 {
                (diagonal - step, step)
            } else {
                (step, diagonal - step)
            };
            if x < side && y < side {
                order[at] = (y * side + x) as u8;
                at += 1;
            }
            step += 1;
        }
        diagonal += 1;
    }
    order
}

const ZIGZAG_4X4: [u8; 16] = scan_order(4, true);
const ZIGZAG_8X8: [u8; 64] = scan_order(8, true);
const DIAGONAL_4X4: [u8; 16] = scan_order(4, false);
const DIAGONAL_8X8: [u8; 64] = scan_order(8, false);

/// A scaling list as VA-API takes it. The stream, Vulkan and DXVA have it in scan order.
fn raster<const N: usize>(list: &[u8; N], scan: &[u8; N]) -> [u8; N] {
    let mut raster = [0; N];
    for (&weight, &position) in list.iter().zip(scan) {
        raster[usize::from(position)] = weight;
    }
    raster
}

// ---- pure H.264 builders ----

/// Logical DPB slots can be reused as soon as marking retires a picture, while
/// a presenter may still hold its physical surface. Keep their identities separate.
struct H264Dpb {
    dpb: Dpb,
    /// Surface ID and bottom-field POC offset, indexed by logical DPB slot.
    targets: Vec<(u32, i32)>,
}

struct H264Picture {
    target: usize,
    curr: VaRefH264,
    refs: smallvec::SmallVec<[VaRefH264; 16]>,
    list0: smallvec::SmallVec<[VaRefH264; 16]>,
    list1: smallvec::SmallVec<[VaRefH264; 16]>,
}

impl H264Dpb {
    fn new(params: &VaSessionParams) -> Self {
        let dpb = Dpb::with_decode_slot(
            params.max_num_ref_frames,
            1u32 << (u32::from(params.log2_max_frame_num_minus4) + 4),
        );
        Self {
            targets: vec![(VA_INVALID_SURFACE, 0); dpb.capacity()],
            dpb,
        }
    }

    fn reference(&self, frame: RefFrame) -> VaRefH264 {
        let (surface, delta) = self.targets[frame.slot];
        VaRefH264 {
            surface,
            frame_idx: frame.long_term_frame_idx.unwrap_or(frame.frame_num),
            flags: if frame.long_term_frame_idx.is_some() {
                VA_PICTURE_H264_LONG_TERM_REFERENCE
            } else {
                VA_PICTURE_H264_SHORT_TERM_REFERENCE
            },
            top_poc: frame.poc,
            bottom_poc: frame.poc.saturating_add(delta),
        }
    }

    fn prepare(
        &mut self,
        pool: &SurfacePool,
        surfaces: &[u32],
        info: &PictureInfo,
    ) -> Result<H264Picture> {
        // Snapshot the pre-marking DPB. An IDR uses no prior pictures, including
        // when the new sequence restarts its POC and frame numbers at zero.
        let (refs, list0, list1) = if info.is_idr {
            (
                smallvec::SmallVec::<[VaRefH264; 16]>::new(),
                smallvec::SmallVec::new(),
                smallvec::SmallVec::new(),
            )
        } else {
            let lists = self.dpb.ref_lists_for(info);
            (
                self.dpb.references().map(|r| self.reference(r)).collect(),
                lists.l0.into_iter().map(|r| self.reference(r)).collect(),
                lists.l1.into_iter().map(|r| self.reference(r)).collect(),
            )
        };
        if !info.is_idr && refs.len() >= self.dpb.capacity() {
            return Err(VaapiDecodeError::Unsupported(
                "H.264 DPB has no free decode slot without evicting an active reference".into(),
            ));
        }
        let target = pool
            .slots
            .iter()
            .zip(surfaces)
            .position(|(slot, surface)| {
                slot.lease_count == 0 && !refs.iter().any(|r| r.surface == *surface)
            })
            .ok_or(VaapiDecodeError::PipelineFull)?;
        let index = self.dpb.apply_picture(info).map_err(|error| {
            VaapiDecodeError::Unsupported(format!("H.264 DPB refused the picture: {error}"))
        })?;
        self.targets[index] = (surfaces[target], info.delta_poc_bottom);
        let curr_lt_idx = info
            .is_reference
            .then(|| self.dpb.slot_long_term_frame_idx(index))
            .flatten();
        let curr = VaRefH264 {
            surface: surfaces[target],
            frame_idx: curr_lt_idx.unwrap_or(info.frame_num),
            flags: if !info.is_reference {
                0
            } else if curr_lt_idx.is_some() {
                VA_PICTURE_H264_LONG_TERM_REFERENCE
            } else {
                VA_PICTURE_H264_SHORT_TERM_REFERENCE
            },
            top_poc: info.poc,
            bottom_poc: info.poc.saturating_add(info.delta_poc_bottom),
        };
        Ok(H264Picture {
            target,
            curr,
            refs,
            list0,
            list1,
        })
    }
}

fn set_bits(word: &mut u32, shift: u32, width: u32, value: u32) {
    let mask = ((1u32 << width) - 1) << shift;
    *word = (*word & !mask) | ((value << shift) & mask);
}

/// Pure `VAPictureParameterBufferH264` builder: `curr` is the surface this picture
/// decodes into (its flags already carry the short/long-term reference marking),
/// `refs` every other DPB reference occupant (slot order). Field pictures are
/// refused by `VaSessionParams::h264` at open; the `field_pic_flag` bit mirrors the
/// first slice's signalled value regardless. `frame_height_in_mbs_minus1` follows
/// the D3D12 builder's derivation (`(2 - frame_mbs_only) * map_units - 1`).
pub fn build_h264_picture_params(
    info: &PictureInfo,
    curr: VaRefH264,
    refs: &[VaRefH264],
) -> Result<VaPictureParamsH264> {
    let h264 = info
        .params
        .h264
        .as_ref()
        .ok_or(VaapiDecodeError::BadParams(
            "picture carries no H.264 detail",
        ))?;
    if refs.len() > 16 {
        return bad_params(
            "more than 16 references cannot be expressed in VAPictureParameterBufferH264",
        );
    }
    let frame_height_in_mbs_minus1 = ((2 - u32::from(h264.frame_mbs_only_flag))
        .checked_mul(
            h264.pic_height_in_map_units_minus1
                .checked_add(1)
                .ok_or(VaapiDecodeError::Overflow)?,
        )
        .and_then(|mbs| mbs.checked_sub(1))
        .and_then(|v| u16::try_from(v).ok()))
    .ok_or(VaapiDecodeError::Overflow)?;
    let mut seq_fields = 0u32;
    set_bits(
        &mut seq_fields,
        0,
        2,
        u32::from(info.params.chroma_format_idc),
    );
    set_bits(
        &mut seq_fields,
        2,
        1,
        u32::from(h264.separate_colour_plane_flag),
    );
    set_bits(
        &mut seq_fields,
        3,
        1,
        u32::from(h264.gaps_in_frame_num_value_allowed_flag),
    );
    set_bits(&mut seq_fields, 4, 1, u32::from(h264.frame_mbs_only_flag));
    set_bits(
        &mut seq_fields,
        5,
        1,
        u32::from(h264.mb_adaptive_frame_field_flag),
    );
    set_bits(
        &mut seq_fields,
        6,
        1,
        u32::from(h264.direct_8x8_inference_flag),
    );
    // MinLumaBiPredSize8x8: level-derived (level >= 3.1), as in the D3D12 builder.
    set_bits(
        &mut seq_fields,
        7,
        1,
        u32::from(info.params.level_idc >= 31),
    );
    set_bits(
        &mut seq_fields,
        8,
        4,
        u32::from(h264.log2_max_frame_num_minus4),
    );
    set_bits(&mut seq_fields, 12, 2, u32::from(h264.pic_order_cnt_type));
    set_bits(
        &mut seq_fields,
        14,
        4,
        u32::from(h264.log2_max_pic_order_cnt_lsb_minus4),
    );
    set_bits(
        &mut seq_fields,
        18,
        1,
        u32::from(h264.delta_pic_order_always_zero_flag),
    );
    let field_pic = info
        .slices
        .first()
        .is_some_and(|slice| slice.field_pic_flag);
    let mut pic_fields = 0u32;
    set_bits(
        &mut pic_fields,
        0,
        1,
        u32::from(h264.entropy_coding_mode_flag),
    );
    set_bits(&mut pic_fields, 1, 1, u32::from(h264.weighted_pred_flag));
    set_bits(&mut pic_fields, 2, 2, u32::from(h264.weighted_bipred_idc));
    set_bits(
        &mut pic_fields,
        4,
        1,
        u32::from(h264.transform_8x8_mode_flag),
    );
    set_bits(&mut pic_fields, 5, 1, u32::from(field_pic));
    set_bits(
        &mut pic_fields,
        6,
        1,
        u32::from(h264.constrained_intra_pred_flag),
    );
    set_bits(
        &mut pic_fields,
        7,
        1,
        u32::from(h264.bottom_field_pic_order_in_frame_present_flag),
    );
    set_bits(
        &mut pic_fields,
        8,
        1,
        u32::from(h264.deblocking_filter_control_present_flag),
    );
    set_bits(
        &mut pic_fields,
        9,
        1,
        u32::from(h264.redundant_pic_cnt_present_flag),
    );
    set_bits(&mut pic_fields, 10, 1, u32::from(info.is_reference));
    let mut params = VaPictureParamsH264 {
        curr_pic: h264_picture_entry(curr),
        picture_width_in_mbs_minus1: u16::try_from(h264.pic_width_in_mbs_minus1)
            .map_err(|_| VaapiDecodeError::Overflow)?,
        picture_height_in_mbs_minus1: frame_height_in_mbs_minus1,
        bit_depth_luma_minus8: info.params.bit_depth_luma.saturating_sub(8),
        bit_depth_chroma_minus8: info.params.bit_depth_chroma.saturating_sub(8),
        // FMO slice groups are not mirrored by Phase 1 (assumed absent, as the
        // D3D12 builder documents): zeros.
        num_ref_frames: info.params.max_num_ref_frames.min(16) as u8,
        seq_fields,
        pic_init_qp_minus26: h264.pic_init_qp_minus26,
        pic_init_qs_minus26: h264.pic_init_qs_minus26,
        chroma_qp_index_offset: h264.chroma_qp_index_offset,
        second_chroma_qp_index_offset: h264.second_chroma_qp_index_offset,
        pic_fields,
        frame_num: u16::try_from(info.frame_num).map_err(|_| VaapiDecodeError::Overflow)?,
        ..Default::default()
    };
    for (index, reference) in refs.iter().enumerate() {
        params.reference_frames[index] = h264_picture_entry(*reference);
    }
    for entry in &mut params.reference_frames[refs.len()..] {
        *entry = invalid_h264_picture();
    }
    Ok(params)
}

/// Pure `VAIQMatrixBufferH264` builder from `info`'s resolved PPS scaling lists
/// (VA carries only the first two 8x8 lists, as the D3D12 qmatrix builder does;
/// the parser's resolved defaults travel when the PPS signals none).
pub fn build_h264_iq_matrix(info: &PictureInfo) -> Result<VaIqMatrixH264> {
    let h264 = info
        .params
        .h264
        .as_ref()
        .ok_or(VaapiDecodeError::BadParams(
            "picture carries no H.264 detail",
        ))?;
    Ok(VaIqMatrixH264 {
        scaling_list_4x4: h264
            .pps_scaling_lists_4x4
            .each_ref()
            .map(|list| raster(list, &ZIGZAG_4X4)),
        scaling_list_8x8: [0, 1]
            .map(|index| raster(&h264.pps_scaling_lists_8x8[index], &ZIGZAG_8X8)),
        ..Default::default()
    })
}

/// The raw H.264 `slice_type` syntax value for a normalised `SliceKind`
/// (Table 7-6: 0 P, 1 B, 2 I, 3 SP, 4 SI; the all-slices 5..=9 spellings carry the
/// same meaning to the driver).
pub fn h264_slice_type_raw(kind: SliceKind) -> u8 {
    match kind {
        SliceKind::P => 0,
        SliceKind::B => 1,
        SliceKind::I => 2,
        SliceKind::Sp => 3,
        SliceKind::Si => 4,
    }
}

/// Pure `VASliceParameterBufferH264` builder for slice `slice_index` of `info`:
/// `list0`/`list1` are the active reference lists in order (the session resolves
/// them from the DPB; entries past the active counts and past each list's end are
/// the invalid filler). The slice has a data buffer of its own ([`slice_data`]).
/// `slice_data_bit_offset` is the parser's `header_bit_size` verbatim: cros-codecs
/// counts it from the whole NAL size against a reader started after the header byte,
/// so it already includes the 8-bit NAL header — adding the header again (the NUC
/// decode error) starts the driver's slice-data parse 8 bits late. Weighted
/// prediction tables copy verbatim from the slice's parsed table (present-vector
/// flags set from its presence — cros-codecs does not expose the per-entry
/// implicit-weight flags, a documented gap for weighted-prediction streams).
pub fn build_h264_slice_params(
    info: &PictureInfo,
    slice_index: usize,
    list0: &[VaRefH264],
    list1: &[VaRefH264],
) -> Result<VaSliceParamsH264> {
    let slice = info
        .slices
        .get(slice_index)
        .ok_or(VaapiDecodeError::BadParams(
            "slice index outside the picture",
        ))?;
    let intra = matches!(info.slice_type, SliceKind::I | SliceKind::Si);
    let mut params = VaSliceParamsH264 {
        slice_data_size: u32::try_from(slice.nal_range.len())
            .map_err(|_| VaapiDecodeError::Overflow)?,
        slice_data_offset: 0,
        slice_data_flag: VA_SLICE_DATA_FLAG_ALL,
        slice_data_bit_offset: u16::try_from(slice.header_bit_size)
            .map_err(|_| VaapiDecodeError::Overflow)?,
        first_mb_in_slice: u16::try_from(slice.first_mb_in_slice)
            .map_err(|_| VaapiDecodeError::Overflow)?,
        slice_type: h264_slice_type_raw(info.slice_type),
        direct_spatial_mv_pred_flag: u8::from(slice.direct_spatial_mv_pred_flag),
        num_ref_idx_l0_active_minus1: if intra {
            0
        } else {
            info.num_ref_idx_l0_active.saturating_sub(1)
        },
        num_ref_idx_l1_active_minus1: if intra || info.slice_type != SliceKind::B {
            0
        } else {
            info.num_ref_idx_l1_active.saturating_sub(1)
        },
        cabac_init_idc: slice.cabac_init_idc,
        slice_qp_delta: slice.slice_qp_delta,
        disable_deblocking_filter_idc: slice.disable_deblocking_filter_idc,
        slice_alpha_c0_offset_div2: slice.slice_alpha_c0_offset_div2,
        slice_beta_offset_div2: slice.slice_beta_offset_div2,
        ..Default::default()
    };
    for (index, reference) in list0.iter().take(32).enumerate() {
        params.ref_pic_list0[index] = h264_picture_entry(*reference);
    }
    for entry in &mut params.ref_pic_list0[list0.len().min(32)..] {
        *entry = invalid_h264_picture();
    }
    for (index, reference) in list1.iter().take(32).enumerate() {
        params.ref_pic_list1[index] = h264_picture_entry(*reference);
    }
    for entry in &mut params.ref_pic_list1[list1.len().min(32)..] {
        *entry = invalid_h264_picture();
    }
    if let Some(table) = &slice.pred_weight_table {
        params.luma_log2_weight_denom = table.luma_log2_weight_denom;
        params.chroma_log2_weight_denom = table.chroma_log2_weight_denom;
        params.luma_weight_l0_flag = 1;
        params.luma_weight_l0 = table.luma_weight_l0;
        params.luma_offset_l0 = table.luma_offset_l0.map(i16::from);
        params.chroma_weight_l0_flag = 1;
        params.chroma_weight_l0 = table.chroma_weight_l0;
        params.chroma_offset_l0 = table
            .chroma_offset_l0
            .map(|pair| [i16::from(pair[0]), i16::from(pair[1])]);
        if info.slice_type == SliceKind::B {
            params.luma_weight_l1_flag = 1;
            params.luma_weight_l1 = table.luma_weight_l1;
            params.luma_offset_l1 = table.luma_offset_l1;
            params.chroma_weight_l1_flag = 1;
            params.chroma_weight_l1 = table.chroma_weight_l1;
            params.chroma_offset_l1 = table
                .chroma_offset_l1
                .map(|pair| [i16::from(pair[0]), i16::from(pair[1])]);
        }
    }
    Ok(params)
}

/// What a slice's data buffer holds: the slice from its NAL header on, without the start code,
/// as FFmpeg hands it over. Mesa reads the order of an HEVC picture's long-term references from
/// the slice header at the start of the buffer, and with a start code in front it does not.
pub fn slice_data(au: &[u8], nal_range: std::ops::Range<usize>) -> Result<&[u8]> {
    au.get(nal_range).ok_or(VaapiDecodeError::BadParams(
        "slice range outside the access unit",
    ))
}

// ---- pure HEVC builders ----

/// Pure `VAPictureParameterBufferHEVC` builder: `curr_surface` is the surface this
/// picture decodes into, `refs` the DPB occupants with their current-picture flags
/// already computed. Tile column/row widths copy the PPS
/// arrays (refused past the VA array widths); `st_rps_bits` is the slice-signalled
/// RPS bit length when the picture signals its own set, else 0.
pub fn build_hevc_picture_params(
    info: &HevcPictureInfo,
    curr_surface: u32,
    refs: &[VaRefHevc],
) -> Result<VaPictureParamsHevc> {
    let params = &info.params;
    if refs.len() > 15 {
        return bad_params(
            "more than 15 references cannot be expressed in VAPictureParameterBufferHEVC",
        );
    }
    if params.column_width_minus1.len() > 19 || params.row_height_minus1.len() > 21 {
        return bad_params("tile grid wider than the VA-API picture parameter arrays");
    }
    let mut pic_fields = 0u32;
    set_bits(&mut pic_fields, 0, 2, u32::from(params.chroma_format_idc));
    set_bits(
        &mut pic_fields,
        2,
        1,
        u32::from(params.separate_colour_plane_flag),
    );
    set_bits(&mut pic_fields, 3, 1, u32::from(params.pcm_enabled_flag));
    set_bits(
        &mut pic_fields,
        4,
        1,
        u32::from(params.scaling_list_enabled_flag),
    );
    set_bits(
        &mut pic_fields,
        5,
        1,
        u32::from(params.transform_skip_enabled_flag),
    );
    set_bits(&mut pic_fields, 6, 1, u32::from(params.amp_enabled_flag));
    set_bits(
        &mut pic_fields,
        7,
        1,
        u32::from(params.strong_intra_smoothing_enabled_flag),
    );
    set_bits(
        &mut pic_fields,
        8,
        1,
        u32::from(params.sign_data_hiding_enabled_flag),
    );
    set_bits(
        &mut pic_fields,
        9,
        1,
        u32::from(params.constrained_intra_pred_flag),
    );
    set_bits(
        &mut pic_fields,
        10,
        1,
        u32::from(params.cu_qp_delta_enabled_flag),
    );
    set_bits(&mut pic_fields, 11, 1, u32::from(params.weighted_pred_flag));
    set_bits(
        &mut pic_fields,
        12,
        1,
        u32::from(params.weighted_bipred_flag),
    );
    set_bits(
        &mut pic_fields,
        13,
        1,
        u32::from(params.transquant_bypass_enabled_flag),
    );
    set_bits(&mut pic_fields, 14, 1, u32::from(params.tiles_enabled_flag));
    set_bits(
        &mut pic_fields,
        15,
        1,
        u32::from(params.entropy_coding_sync_enabled_flag),
    );
    set_bits(
        &mut pic_fields,
        16,
        1,
        u32::from(params.loop_filter_across_slices_enabled_flag),
    );
    set_bits(
        &mut pic_fields,
        17,
        1,
        u32::from(params.loop_filter_across_tiles_enabled_flag),
    );
    set_bits(
        &mut pic_fields,
        18,
        1,
        u32::from(params.pcm_loop_filter_disabled_flag),
    );
    // NoPicReorderingFlag / NoBiPredFlag (bits 19/20) stay clear: this session
    // submits in decode order with reordering handled by the presented queue, and
    // B pictures are admitted.
    let mut slice_parsing_fields = 0u32;
    set_bits(
        &mut slice_parsing_fields,
        0,
        1,
        u32::from(params.lists_modification_present_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        1,
        1,
        u32::from(params.long_term_ref_pics_present_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        2,
        1,
        u32::from(params.temporal_mvp_enabled_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        3,
        1,
        u32::from(params.cabac_init_present_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        4,
        1,
        u32::from(params.output_flag_present_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        5,
        1,
        u32::from(params.dependent_slice_segments_enabled_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        6,
        1,
        u32::from(params.slice_chroma_qp_offsets_present_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        7,
        1,
        u32::from(params.sample_adaptive_offset_enabled_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        8,
        1,
        u32::from(params.deblocking_filter_override_enabled_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        9,
        1,
        u32::from(params.deblocking_filter_disabled_flag),
    );
    set_bits(
        &mut slice_parsing_fields,
        10,
        1,
        u32::from(params.slice_segment_header_extension_present_flag),
    );
    set_bits(&mut slice_parsing_fields, 11, 1, u32::from(info.is_irap));
    set_bits(&mut slice_parsing_fields, 12, 1, u32::from(info.is_idr));
    // `IntraPicFlag` as FFmpeg sets it: a picture of I slices that keeps references has it clear.
    set_bits(&mut slice_parsing_fields, 13, 1, u32::from(info.is_irap));
    let mut out = VaPictureParamsHevc {
        curr_pic: VaPictureHevc {
            picture_id: curr_surface,
            pic_order_cnt: info.poc,
            flags: 0,
            va_reserved: [0; 4],
        },
        pic_width_in_luma_samples: u16::try_from(params.coded_width)
            .map_err(|_| VaapiDecodeError::Overflow)?,
        pic_height_in_luma_samples: u16::try_from(params.coded_height)
            .map_err(|_| VaapiDecodeError::Overflow)?,
        pic_fields,
        // The whole stream's bound, not this picture's sub-layer's.
        sps_max_dec_pic_buffering_minus1: params.max_dec_pic_buffering_minus1
            [usize::from(params.max_sub_layers_minus1.min(6))],
        bit_depth_luma_minus8: params.bit_depth_luma_minus8,
        bit_depth_chroma_minus8: params.bit_depth_chroma_minus8,
        pcm_sample_bit_depth_luma_minus1: params.pcm_sample_bit_depth_luma_minus1,
        pcm_sample_bit_depth_chroma_minus1: params.pcm_sample_bit_depth_chroma_minus1,
        log2_min_luma_coding_block_size_minus3: params.log2_min_luma_coding_block_size_minus3,
        log2_diff_max_min_luma_coding_block_size: params.log2_diff_max_min_luma_coding_block_size,
        log2_min_transform_block_size_minus2: params.log2_min_luma_transform_block_size_minus2,
        log2_diff_max_min_transform_block_size: params.log2_diff_max_min_luma_transform_block_size,
        log2_min_pcm_luma_coding_block_size_minus3: params
            .log2_min_pcm_luma_coding_block_size_minus3,
        log2_diff_max_min_pcm_luma_coding_block_size: params
            .log2_diff_max_min_pcm_luma_coding_block_size,
        max_transform_hierarchy_depth_intra: params.max_transform_hierarchy_depth_intra,
        max_transform_hierarchy_depth_inter: params.max_transform_hierarchy_depth_inter,
        init_qp_minus26: params.init_qp_minus26,
        diff_cu_qp_delta_depth: params.diff_cu_qp_delta_depth,
        pps_cb_qp_offset: params.cb_qp_offset,
        pps_cr_qp_offset: params.cr_qp_offset,
        log2_parallel_merge_level_minus2: params.log2_parallel_merge_level_minus2,
        num_tile_columns_minus1: params.num_tile_columns_minus1,
        num_tile_rows_minus1: params.num_tile_rows_minus1,
        slice_parsing_fields,
        log2_max_pic_order_cnt_lsb_minus4: params.log2_max_pic_order_cnt_lsb_minus4,
        num_short_term_ref_pic_sets: params.num_short_term_ref_pic_sets,
        num_long_term_ref_pic_sps: params.num_long_term_ref_pics_sps,
        num_ref_idx_l0_default_active_minus1: params.num_ref_idx_l0_default_active_minus1,
        num_ref_idx_l1_default_active_minus1: params.num_ref_idx_l1_default_active_minus1,
        pps_beta_offset_div2: params.beta_offset_div2,
        pps_tc_offset_div2: params.tc_offset_div2,
        num_extra_slice_header_bits: params.num_extra_slice_header_bits,
        st_rps_bits: info.slice_rps_bit_length.unwrap_or(0),
        ..Default::default()
    };
    for (index, width) in params.column_width_minus1.iter().enumerate() {
        out.column_width_minus1[index] =
            u16::try_from(*width).map_err(|_| VaapiDecodeError::Overflow)?;
    }
    for (index, height) in params.row_height_minus1.iter().enumerate() {
        out.row_height_minus1[index] =
            u16::try_from(*height).map_err(|_| VaapiDecodeError::Overflow)?;
    }
    for (index, reference) in refs.iter().enumerate() {
        out.reference_frames[index] = hevc_picture_entry(*reference);
    }
    for entry in &mut out.reference_frames[refs.len()..] {
        *entry = invalid_hevc_picture();
    }
    Ok(out)
}

/// Pure `VAIQMatrixBufferHEVC` builder: PPS scaling lists when the PPS signals
/// them, else SPS lists when the SPS signals them, else HEVC Table 7-5/7-6 default
/// scaling lists (the parser leaves `ScalingLists::default()` all-zero when neither
/// parameter set carries `scaling_list_data()`). DC entries carry `dc_coef_minus8 + 8`.
pub fn build_hevc_iq_matrix(info: &HevcPictureInfo) -> Result<VaIqMatrixHevc> {
    let params = &info.params;
    let default_lists;
    let lists = if params.pps_scaling_list_data_present_flag {
        &params.pps_scaling_lists
    } else if params.scaling_list_data_present_flag {
        &params.scaling_lists
    } else {
        default_lists = hevc_default_scaling_lists();
        &default_lists
    };
    let dc16: [u8; 6] = lists
        .scaling_list_dc_coef_minus8_16x16
        .map(|dc| u8::try_from(i32::from(dc) + 8).unwrap_or(0));
    let dc32_all: [u8; 6] = lists
        .scaling_list_dc_coef_minus8_32x32
        .map(|dc| u8::try_from(i32::from(dc) + 8).unwrap_or(0));
    // The parser keeps six 32x32 slots, but cros-codecs steps matrixId by 3 for
    // the 32x32 size: the two signalled lists (and their DC coefficients) live
    // in slots 0 and 3, slot 1 is never written — reading [1] handed the driver
    // a zero chroma 32x32 list (FFmpeg's `sl[3][i * 3]`, and the Vulkan/D3D12
    // builders in this tree, take slots 0 and 3 for the same reason).
    let dc32: [u8; 2] = [dc32_all[0], dc32_all[3]];
    Ok(VaIqMatrixHevc {
        scaling_list_4x4: lists
            .scaling_list_4x4
            .each_ref()
            .map(|list| raster(list, &DIAGONAL_4X4)),
        scaling_list_8x8: lists
            .scaling_list_8x8
            .each_ref()
            .map(|list| raster(list, &DIAGONAL_8X8)),
        scaling_list_16x16: lists
            .scaling_list_16x16
            .each_ref()
            .map(|list| raster(list, &DIAGONAL_8X8)),
        scaling_list_32x32: [0, 3]
            .map(|index| raster(&lists.scaling_list_32x32[index], &DIAGONAL_8X8)),
        scaling_list_dc_16x16: dc16,
        scaling_list_dc_32x32: dc32,
        ..Default::default()
    })
}

/// The raw HEVC `slice_type` syntax value (0 B, 1 P, 2 I).
pub fn hevc_slice_type_raw(kind: SliceKind) -> u32 {
    match kind {
        SliceKind::B => 0,
        SliceKind::P => 1,
        SliceKind::I => 2,
        SliceKind::Sp | SliceKind::Si => 2,
    }
}

/// Refuses a picture whose total entry-point count exceeds the driver subsets
/// capacity (see [`HEVC_SUBSET_MAX_ENTRY_POINTS`]), with the capacity named.
fn check_hevc_subset_capacity(total: usize) -> Result<()> {
    if total > HEVC_SUBSET_MAX_ENTRY_POINTS {
        return bad_params(
            "HEVC entry-point offsets exceed the VA-API subsets capacity (440 entries)",
        );
    }
    Ok(())
}

/// The index of slice segment `slice_index`'s first entry point inside the
/// picture's subsets array: the summed entry-point counts of every preceding
/// segment (the VA-API concatenation order).
fn hevc_subset_start(info: &HevcPictureInfo, slice_index: usize) -> Result<usize> {
    let mut total = 0usize;
    for slice in info.slices.iter().take(slice_index) {
        total = total
            .checked_add(slice.entry_point_offset_minus1.len())
            .ok_or(VaapiDecodeError::Overflow)?;
    }
    Ok(total)
}

/// Pure `VASubsetsParameterBufferType` payload builder: every slice segment's
/// signalled `entry_point_offset_minus1` values concatenated in slice order, as
/// the libva header specifies (per-slice counts and start positions ride the
/// slice parameters' `num_entry_point_offsets` /
/// `entry_offset_to_subset_array` fields). The raw minus-1 values are the
/// driver's form — iHD derives each subset's byte length as value + 1 — not the
/// parser's cumulative `entry_point_offsets`. A total past
/// [`HEVC_SUBSET_MAX_ENTRY_POINTS`] refuses visibly.
pub fn build_hevc_subsets_buffer(info: &HevcPictureInfo) -> Result<Vec<u32>> {
    let mut subsets = Vec::new();
    for slice in &info.slices {
        subsets.extend_from_slice(&slice.entry_point_offset_minus1);
        check_hevc_subset_capacity(subsets.len())?;
    }
    Ok(subsets)
}

/// `ChromaOffsetL0`/`L1` of an 8-bit picture (H.265 equation 7-56). The slice signals the
/// difference from what the weight alone would make of mid-grey.
fn hevc_chroma_offsets(
    log2_weight_denom: u8,
    delta_weights: &[[i8; 2]; 15],
    delta_offsets: &[[i16; 2]; 15],
) -> [[i8; 2]; 15] {
    let denom = u32::from(log2_weight_denom.min(7));
    std::array::from_fn(|entry| {
        std::array::from_fn(|plane| {
            let weight = (1 << denom) + i32::from(delta_weights[entry][plane]);
            let offset = 128 + i32::from(delta_offsets[entry][plane]) - ((128 * weight) >> denom);
            offset.clamp(-128, 127) as i8
        })
    })
}

/// A slice's `RefPicList`: indices into `ReferenceFrames`, 0xFF past the end of each list.
/// `used` holds the index of each picture [`active_references`] counts.
fn hevc_slice_lists(
    info: &HevcPictureInfo,
    header: &HevcSliceHeader,
    used: &[u8],
) -> [[u8; 15]; 2] {
    let mut lists = [[0xff; 15]; 2];
    for (list, positions) in lists.iter_mut().zip(active_references(info, header)) {
        for (entry, position) in list.iter_mut().zip(positions) {
            *entry = used.get(usize::from(position)).copied().unwrap_or(0xff);
        }
    }
    lists
}

/// Pure `VASliceParameterBufferHEVC` (long format) builder for slice segment
/// `slice_index` of `info`: `used` is what [`hevc_slice_lists`] takes. The segment has a
/// data buffer of its own ([`slice_data`]).
/// `slice_data_byte_offset` is the HEVC header's definition: bytes from the NAL
/// unit header to `slice_data()`, counted after emulation-prevention removal.
/// The parser's `header_bit_size` already is that count in bits: cros-codecs
/// derives it from the whole NAL size against a reader started after the 2-byte
/// NAL header (so the header is included), and its own tests subtract 16 to
/// recover the header-only bits; byte_alignment() pads it to a whole byte, so
/// dividing by 8 is exact — adding the header again (the NUC decode error)
/// started the driver's CABAC parse 2 bytes into the slice data.
/// `slice_data_num_emu_prevn_bytes` carries the header's emulation-prevention
/// count separately. Entry-point subsets therefore start at this offset in the
/// slice data buffer, exactly as FFmpeg's `sh->data_offset` positions its first
/// subset.
/// Entry-point counts and subset-array start positions come from the slices'
/// mirrored `entry_point_offset_minus1` values (see
/// [`build_hevc_subsets_buffer`]); a count (or running total) past the driver
/// capacity refuses visibly.
pub fn build_hevc_slice_params(
    info: &HevcPictureInfo,
    slice_index: usize,
    used: &[u8],
) -> Result<VaSliceParamsHevc> {
    let slice = info
        .slices
        .get(slice_index)
        .ok_or(VaapiDecodeError::BadParams(
            "slice index outside the picture",
        ))?;
    let subset_start = hevc_subset_start(info, slice_index)?;
    let entry_point_count = slice.entry_point_offset_minus1.len();
    check_hevc_subset_capacity(
        subset_start
            .checked_add(entry_point_count)
            .ok_or(VaapiDecodeError::Overflow)?,
    )?;
    let header = &*slice.header;
    let last = slice_index + 1 == info.slices.len();
    let mut flags = 0u32;
    set_bits(&mut flags, 0, 1, u32::from(last));
    set_bits(
        &mut flags,
        1,
        1,
        u32::from(slice.dependent_slice_segment_flag),
    );
    set_bits(&mut flags, 2, 2, hevc_slice_type_raw(header.slice_type));
    set_bits(&mut flags, 4, 2, u32::from(info.colour_plane_id));
    set_bits(&mut flags, 6, 1, u32::from(header.sao_luma_flag));
    set_bits(&mut flags, 7, 1, u32::from(header.sao_chroma_flag));
    set_bits(&mut flags, 8, 1, u32::from(header.mvd_l1_zero_flag));
    set_bits(&mut flags, 9, 1, u32::from(header.cabac_init_flag));
    set_bits(&mut flags, 10, 1, u32::from(info.temporal_mvp_enabled_flag));
    set_bits(
        &mut flags,
        11,
        1,
        u32::from(header.deblocking_filter_disabled_flag),
    );
    set_bits(&mut flags, 12, 1, u32::from(header.collocated_from_l0_flag));
    set_bits(
        &mut flags,
        13,
        1,
        u32::from(header.loop_filter_across_slices_enabled_flag),
    );
    let mut params = VaSliceParamsHevc {
        slice_data_size: u32::try_from(slice.nal_range.len())
            .map_err(|_| VaapiDecodeError::Overflow)?,
        slice_data_offset: 0,
        slice_data_flag: VA_SLICE_DATA_FLAG_ALL,
        slice_data_byte_offset: u32::try_from(slice.header_bit_size.div_ceil(8))
            .map_err(|_| VaapiDecodeError::Overflow)?,
        slice_segment_address: slice.segment_address,
        ref_pic_list: hevc_slice_lists(info, header, used),
        long_slice_flags: flags,
        collocated_ref_idx: if info.temporal_mvp_enabled_flag {
            header.collocated_ref_idx
        } else {
            0xff
        },
        num_ref_idx_l0_active_minus1: header.num_ref_idx_l0_active_minus1,
        num_ref_idx_l1_active_minus1: header.num_ref_idx_l1_active_minus1,
        slice_qp_delta: header.slice_qp_delta,
        slice_cb_qp_offset: header.slice_cb_qp_offset,
        slice_cr_qp_offset: header.slice_cr_qp_offset,
        slice_beta_offset_div2: header.beta_offset_div2,
        slice_tc_offset_div2: header.tc_offset_div2,
        five_minus_max_num_merge_cand: header.five_minus_max_num_merge_cand,
        num_entry_point_offsets: u16::try_from(entry_point_count)
            .map_err(|_| VaapiDecodeError::Overflow)?,
        entry_offset_to_subset_array: u16::try_from(subset_start)
            .map_err(|_| VaapiDecodeError::Overflow)?,
        slice_data_num_emu_prevn_bytes: u16::try_from(slice.header_emulation_prevention_bytes)
            .map_err(|_| VaapiDecodeError::Overflow)?,
        ..Default::default()
    };
    if let Some(table) = &header.pred_weight_table {
        params.luma_log2_weight_denom = table.luma_log2_weight_denom;
        params.delta_chroma_log2_weight_denom = table.delta_chroma_log2_weight_denom;
        params.delta_luma_weight_l0 = table.delta_luma_weight_l0;
        params.luma_offset_l0 = table.luma_offset_l0;
        params.delta_chroma_weight_l0 = table.delta_chroma_weight_l0;
        params.chroma_offset_l0 = hevc_chroma_offsets(
            table.chroma_log2_weight_denom,
            &table.delta_chroma_weight_l0,
            &table.delta_chroma_offset_l0,
        );
        params.delta_luma_weight_l1 = table.delta_luma_weight_l1;
        params.luma_offset_l1 = table.luma_offset_l1;
        params.delta_chroma_weight_l1 = table.delta_chroma_weight_l1;
        params.chroma_offset_l1 = hevc_chroma_offsets(
            table.chroma_log2_weight_denom,
            &table.delta_chroma_weight_l1,
            &table.delta_chroma_offset_l1,
        );
    }
    Ok(params)
}

struct HevcPicture {
    target: usize,
    /// `ReferenceFrames`, in order.
    refs: Vec<VaRefHevc>,
    /// The index in `refs` of each picture [`active_references`] counts, 0xFF for a lost one.
    used: smallvec::SmallVec<[u8; 16]>,
}

impl SurfacePool {
    fn prepare_hevc(&mut self, surfaces: &[u32], info: &HevcPictureInfo) -> Result<HevcPicture> {
        if info.is_idr {
            // Retire the prior sequence without releasing any live leases.
            self.clear_occupants();
        }
        let mut refs = Vec::new();
        let mut protected = Vec::new();
        let occupied = self.occupied();
        let mut resolved = [None; MAX_DPB_SLOTS];
        let count = usize::from(info.num_long_term_sps) + usize::from(info.num_long_term_pics);
        let Some(long_term) = resolved.get_mut(..count) else {
            return bad_params("too many HEVC long-term references");
        };
        for (index, poc) in long_term.iter_mut().enumerate() {
            *poc = hevc_long_term_reference(info, index, &occupied)?;
        }
        let used = hevc_used_references(info, &occupied, long_term)?;
        // Use exactly the same reference set and ordering for allocation,
        // picture parameters and the slice indices into those parameters.
        for entry in occupied.into_iter().filter(|e| e.is_reference) {
            let Some(flags) = hevc_curr_flags(info, entry.poc, long_term) else {
                continue;
            };
            protected.push(entry.poc);
            refs.push(VaRefHevc {
                surface: surfaces[entry.slot],
                poc: entry.poc,
                flags,
            });
        }
        let slot = self
            .alloc(&protected)
            .ok_or(VaapiDecodeError::PipelineFull)?;
        // An expired picture must never match a later LSB-only entry. A lease
        // still protects its physical surface until the presenter lets go.
        for state in &mut self.slots {
            if state
                .entry
                .is_some_and(|e| !e.is_reference || !protected.contains(&e.poc))
            {
                state.entry = None;
            }
        }
        let index = |&(poc, held): &(i32, bool)| {
            let index = protected.iter().position(|&listed| held && listed == poc);
            index.map_or(0xff, |index| index as u8)
        };
        let used = used.iter().map(index).collect();
        self.stamp(PoolEntry {
            slot,
            poc: info.poc,
            poc_lsb: info.pic_order_cnt_lsb,
            frame_num: info.pic_order_cnt_lsb,
            bottom_poc: info.poc,
            // Until a reference picture set leaves it out. A sub-layer non-reference picture
            // may still be read by higher sub-layers.
            is_reference: true,
            pinned: false,
        });
        Ok(HevcPicture {
            target: slot,
            refs,
            used,
        })
    }
}

// ---- Linux session (dlopen'ed libva) ----

/// Core libva: home of every entry point the session resolves except display
/// creation — `vaInitialize`/`vaTerminate`, the profile/entrypoint/config
/// queries, and the surface/context/buffer/picture calls (`va.h`).
const VA_CORE_LIBRARY: &str = "libva.so.2";
/// `vaGetDisplayDRM`'s home on split libva packaging (Debian libva 2.22
/// exports it here, not from core `libva.so.2`; resolving it there fails with
/// "undefined symbol: vaGetDisplayDRM" — the NUC probe's failure). X11/Wayland
/// display creation (`vaGetDisplay` in libva-x11, `vaGetDisplayWayland` in
/// libva-wayland) is never resolved here.
const VA_DRM_LIBRARY: &str = "libva-drm.so.2";

#[cfg(target_os = "linux")]
mod linux {
    use super::super::types::Av1PictureInfo;
    use super::super::vk_decode_av1::Av1SlotMirror;
    use super::*;
    use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

    pub(super) type GetDisplayDrm = unsafe extern "C" fn(c_int) -> *mut c_void;
    pub(super) type Initialize = unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int;
    pub(super) type Terminate = unsafe extern "C" fn(*mut c_void) -> c_int;
    pub(super) type QueryVendorString = unsafe extern "C" fn(*mut c_void) -> *const c_char;
    pub(super) type QueryConfigProfiles =
        unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int;
    pub(super) type QueryConfigEntrypoints =
        unsafe extern "C" fn(*mut c_void, c_int, *mut c_int, *mut c_int) -> c_int;
    pub(super) type GetConfigAttributes =
        unsafe extern "C" fn(*mut c_void, c_int, c_int, *mut VaConfigAttrib, c_int) -> c_int;
    pub(super) type QuerySurfaceAttributes =
        unsafe extern "C" fn(*mut c_void, u32, *mut VaSurfaceAttrib, *mut c_uint) -> c_int;
    pub(super) type CreateConfig = unsafe extern "C" fn(
        *mut c_void,
        c_int,
        c_int,
        *mut VaConfigAttrib,
        c_int,
        *mut u32,
    ) -> c_int;
    pub(super) type DestroyConfig = unsafe extern "C" fn(*mut c_void, u32) -> c_int;
    pub(super) type CreateSurfaces = unsafe extern "C" fn(
        *mut c_void,
        c_uint,
        c_uint,
        c_uint,
        *mut u32,
        c_uint,
        *mut VaSurfaceAttrib,
        c_uint,
    ) -> c_int;
    pub(super) type DestroySurfaces = unsafe extern "C" fn(*mut c_void, *mut u32, c_int) -> c_int;
    pub(super) type CreateContext = unsafe extern "C" fn(
        *mut c_void,
        u32,
        c_int,
        c_int,
        c_int,
        *mut u32,
        c_int,
        *mut u32,
    ) -> c_int;
    pub(super) type DestroyContext = unsafe extern "C" fn(*mut c_void, u32) -> c_int;
    pub(super) type CreateBuffer =
        unsafe extern "C" fn(*mut c_void, u32, u32, c_uint, c_uint, *mut c_void, *mut u32) -> c_int;
    pub(super) type DestroyBuffer = unsafe extern "C" fn(*mut c_void, u32) -> c_int;
    pub(super) type BeginPicture = unsafe extern "C" fn(*mut c_void, u32, u32) -> c_int;
    pub(super) type RenderPicture =
        unsafe extern "C" fn(*mut c_void, u32, *mut u32, c_int) -> c_int;
    pub(super) type EndPicture = unsafe extern "C" fn(*mut c_void, u32) -> c_int;

    /// Copy-able VA entry-point dispatch table so tests can substitute a mock
    /// without loading `libva.so.2`.
    #[derive(Clone, Copy)]
    pub(super) struct VaVtable {
        pub(super) get_display_drm: GetDisplayDrm,
        pub(super) initialize: Initialize,
        pub(super) terminate: Terminate,
        pub(super) query_vendor_string: QueryVendorString,
        pub(super) query_config_profiles: QueryConfigProfiles,
        pub(super) query_config_entrypoints: QueryConfigEntrypoints,
        pub(super) get_config_attributes: GetConfigAttributes,
        pub(super) query_surface_attributes: QuerySurfaceAttributes,
        pub(super) create_config: CreateConfig,
        pub(super) destroy_config: DestroyConfig,
        pub(super) create_surfaces: CreateSurfaces,
        pub(super) destroy_surfaces: DestroySurfaces,
        pub(super) create_context: CreateContext,
        pub(super) destroy_context: DestroyContext,
        pub(super) create_buffer: CreateBuffer,
        pub(super) destroy_buffer: DestroyBuffer,
        pub(super) begin_picture: BeginPicture,
        pub(super) render_picture: RenderPicture,
        pub(super) end_picture: EndPicture,
    }

    /// libva's entry points this session calls: the core symbols from
    /// `libva.so.2` (the same library `dmabuf::linux` loads for the FFmpeg
    /// path) and `vaGetDisplayDRM` from `libva-drm.so.2` with a core fallback
    /// for merged builds. Both libraries stay loaded in this struct for the
    /// rest of the process (it lives in the `OnceLock` below, mirroring
    /// `dmabuf::linux::Libva`'s `_library`), so no function pointer or display
    /// made through them can ever be unmapped under a live session.
    struct LibvaFns {
        vtable: VaVtable,
        _library: libloading::Library,
        /// `libva-drm.so.2` when it loaded (the usual split packaging);
        /// `None` on merged builds where core libva exported
        /// `vaGetDisplayDRM` instead. Kept loaded for the process lifetime,
        /// like `_library` above.
        _drm_library: Option<libloading::Library>,
    }

    /// Resolves `vaGetDisplayDRM`: from `libva-drm.so.2` when it loaded, else
    /// (absent library, or a DRM library lacking the symbol) from core
    /// `libva.so.2` for merged builds. The error names every library/symbol
    /// that failed, so the probe's per-node refusal line says which home was
    /// missing instead of a bare "undefined symbol".
    pub(super) fn resolve_get_display_drm(
        core: &libloading::Library,
        drm: Option<&libloading::Library>,
        drm_load_error: Option<&str>,
    ) -> std::result::Result<GetDisplayDrm, String> {
        let mut failures: Vec<String> = Vec::new();
        if let Some(drm) = drm {
            // SAFETY: libva's exported `vaGetDisplayDRM`, with its va.h signature.
            match unsafe { drm.get::<GetDisplayDrm>(b"vaGetDisplayDRM\0") } {
                Ok(function) => return Ok(*function),
                Err(error) => failures.push(format!("{VA_DRM_LIBRARY}: vaGetDisplayDRM: {error}")),
            }
        } else if let Some(error) = drm_load_error {
            failures.push(error.to_owned());
        }
        // SAFETY: libva's exported `vaGetDisplayDRM`, with its va.h signature.
        match unsafe { core.get::<GetDisplayDrm>(b"vaGetDisplayDRM\0") } {
            Ok(function) => Ok(*function),
            Err(error) => {
                failures.push(format!("{VA_CORE_LIBRARY}: vaGetDisplayDRM: {error}"));
                Err(failures.join("; "))
            }
        }
    }

    fn libva_fns() -> Result<&'static VaVtable> {
        static FNS: OnceLock<std::result::Result<LibvaFns, String>> = OnceLock::new();
        FNS.get_or_init(|| unsafe {
            // SAFETY: libva's exported functions, with their va.h signatures.
            let library = libloading::Library::new(VA_CORE_LIBRARY)
                .map_err(|e| format!("cannot load {VA_CORE_LIBRARY}: {e}"))?;
            // `vaGetDisplayDRM` lives in libva-drm on split packaging, not in
            // core (the NUC probe's "undefined symbol" failure); its absence
            // is not fatal — merged builds export it from core (see
            // `resolve_get_display_drm`), and a both-homes-missing error
            // still names this load failure.
            let (drm_library, drm_load_error) = match libloading::Library::new(VA_DRM_LIBRARY) {
                Ok(library) => (Some(library), None),
                Err(error) => (None, Some(format!("cannot load {VA_DRM_LIBRARY}: {error}"))),
            };
            let get_display_drm =
                resolve_get_display_drm(&library, drm_library.as_ref(), drm_load_error.as_deref())?;
            macro_rules! sym {
                ($name:literal, $ty:ty) => {
                    *library.get::<$ty>($name).map_err(|e| {
                        format!(
                            "{VA_CORE_LIBRARY}: {}: {e}",
                            core::str::from_utf8(&$name[..$name.len() - 1]).unwrap_or("?")
                        )
                    })?
                };
            }
            Ok(LibvaFns {
                vtable: VaVtable {
                    get_display_drm,
                    initialize: sym!(b"vaInitialize\0", Initialize),
                    terminate: sym!(b"vaTerminate\0", Terminate),
                    query_vendor_string: sym!(b"vaQueryVendorString\0", QueryVendorString),
                    query_config_profiles: sym!(b"vaQueryConfigProfiles\0", QueryConfigProfiles),
                    query_config_entrypoints: sym!(
                        b"vaQueryConfigEntrypoints\0",
                        QueryConfigEntrypoints
                    ),
                    get_config_attributes: sym!(b"vaGetConfigAttributes\0", GetConfigAttributes),
                    query_surface_attributes: sym!(
                        b"vaQuerySurfaceAttributes\0",
                        QuerySurfaceAttributes
                    ),
                    create_config: sym!(b"vaCreateConfig\0", CreateConfig),
                    destroy_config: sym!(b"vaDestroyConfig\0", DestroyConfig),
                    create_surfaces: sym!(b"vaCreateSurfaces\0", CreateSurfaces),
                    destroy_surfaces: sym!(b"vaDestroySurfaces\0", DestroySurfaces),
                    create_context: sym!(b"vaCreateContext\0", CreateContext),
                    destroy_context: sym!(b"vaDestroyContext\0", DestroyContext),
                    create_buffer: sym!(b"vaCreateBuffer\0", CreateBuffer),
                    destroy_buffer: sym!(b"vaDestroyBuffer\0", DestroyBuffer),
                    begin_picture: sym!(b"vaBeginPicture\0", BeginPicture),
                    render_picture: sym!(b"vaRenderPicture\0", RenderPicture),
                    end_picture: sym!(b"vaEndPicture\0", EndPicture),
                },
                _library: library,
                _drm_library: drm_library,
            })
        })
        .as_ref()
        .map(|loaded| &loaded.vtable)
        .map_err(|e| VaapiDecodeError::Unsupported(e.clone()))
    }

    fn check(status: c_int, op: &'static str) -> Result<()> {
        if status == 0 {
            Ok(())
        } else {
            Err(VaapiDecodeError::Va(status, op))
        }
    }

    /// Monotonic session generation (stamped on every lease, as in `v4l2_decode`).
    static SESSION_GENERATION: AtomicU64 = AtomicU64::new(0);

    fn next_session_generation() -> u64 {
        SESSION_GENERATION.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Render-node paths in `/dev/dri`, lowest first: FFmpeg's VAAPI opens the first
    /// one by default. Enumeration is by
    /// directory entry, not a guessed minor range: DRM render minors start at 128
    /// (`renderD128` is the first node), so a `0..64` scan finds nothing on a real
    /// host (the NUC probe returned an empty list with `renderD128` present).
    pub(crate) fn render_node_paths() -> Vec<String> {
        render_node_paths_in(std::path::Path::new("/dev/dri"))
    }

    /// [`render_node_paths`] over `dir` (the testable form): its `renderD*` entries
    /// (per [`crate::dmabuf::render_node_minor`], as `crate::dmabuf` lists them),
    /// lowest minor first.
    pub(super) fn render_node_paths_in(dir: &std::path::Path) -> Vec<String> {
        let mut nodes: Vec<(u32, String)> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| {
                        let entry = entry.ok()?;
                        let minor =
                            crate::dmabuf::render_node_minor(&entry.file_name().to_string_lossy())?;
                        Some((minor, entry.path().to_string_lossy().into_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        nodes.sort_unstable();
        nodes.into_iter().map(|(_, path)| path).collect()
    }

    /// Opens render node `path` read+write (`O_RDWR`, as the proven plain-C reproducer does)
    /// and `O_CLOEXEC`, so the fd never leaks into a child. A read-only fd passes display
    /// creation, queries and surface creation, and then fails the GEM allocations inside
    /// `vaCreateContext` with `VA_STATUS_ERROR_ALLOCATION_FAILED` on iHD.
    pub(super) fn open_render_node(path: &str) -> Result<std::fs::File> {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_CLOEXEC)
            .open(path)
            .map_err(|error| {
                VaapiDecodeError::Unsupported(format!(
                    "cannot open {path} read-write (VA-API sessions need a writable render node): {error}"
                ))
            })
    }

    /// Creates the decode context for `params` on `surfaces`, passing the pool as render
    /// targets:
    /// FFmpeg's `ff_vaapi_decode_init` passes its frames pool's stored surface
    /// list (`ctx->hwfc->surface_ids`, `ctx->hwfc->nb_surfaces`,
    /// vaapi_decode.c `vaCreateContext`) — the list today's call dropped for
    /// `NULL`/0 after the NUC iHD open returned
    /// `VA_STATUS_ERROR_ALLOCATION_FAILED` (0x2) in both shapes (pool passed
    /// with unattributed surfaces, then no targets with no surfaces yet).
    /// iHD registers the targets only after `CodecHalInit`
    /// (`DdiDecode_CreateContext` consumes profile/mode from the config plus
    /// the coded size first), so this restores FFmpeg's exact call shape; the
    /// diagnostic line prints every argument so a rerun shows them.
    fn create_context_on(
        fns: &VaVtable,
        display: *mut c_void,
        config: u32,
        surfaces: &[u32],
        params: &VaSessionParams,
    ) -> Result<u32> {
        let mut context = 0u32;
        // SAFETY: `config`/`surfaces` belong to the live display, sized for
        // `params`; the targets pointer is null exactly when the count is 0.
        let (targets, num_targets) = if surfaces.is_empty() {
            (std::ptr::null_mut(), 0)
        } else {
            (surfaces.as_ptr() as *mut u32, surfaces.len() as c_int)
        };
        let status = unsafe {
            (fns.create_context)(
                display,
                config,
                params.coded_width as c_int,
                params.coded_height as c_int,
                VA_PROGRESSIVE,
                targets,
                num_targets,
                &mut context,
            )
        };
        eprintln!(
            "nightjar: VA-API vaCreateContext config {config:#x} coded {}x{} flags {VA_PROGRESSIVE:#x} render_targets {} (first {:#x}) surfaces {} -> status {status:#x} context {context:#x}",
            params.coded_width,
            params.coded_height,
            surfaces.len(),
            surfaces.first().copied().unwrap_or(0),
            surfaces.len(),
        );
        check(status, "vaCreateContext")?;
        Ok(context)
    }

    struct State {
        pool: SurfacePool,
        references: References,
    }

    /// How a codec's references are tracked.
    enum References {
        /// Reference-list derivation and marking.
        H264(H264Dpb),
        /// Through the pool's POC stamps, above.
        Hevc,
        /// Which pool slot each AV1 reference slot names.
        Av1(Av1SlotMirror),
    }

    impl References {
        fn new(params: &VaSessionParams, surfaces: usize) -> Self {
            match params.codec {
                Codec::H264 => Self::H264(H264Dpb::new(params)),
                Codec::Hevc => Self::Hevc,
                Codec::Av1 => Self::Av1(Av1SlotMirror::new(surfaces)),
            }
        }
    }

    /// One buffer of a picture: `count` elements of `size` bytes from `data`, which libva
    /// copies while it creates the buffer.
    struct BufferSpec {
        kind: u32,
        data: *mut c_void,
        size: usize,
        count: usize,
    }

    impl BufferSpec {
        /// `elements`, each one an element of the buffer.
        fn array<T>(kind: u32, elements: &[T]) -> Self {
            Self {
                kind,
                data: elements.as_ptr() as *mut c_void,
                size: std::mem::size_of::<T>(),
                count: elements.len(),
            }
        }

        /// `contents` as the buffer's only element.
        fn whole<T>(kind: u32, contents: &[T]) -> Self {
            Self {
                kind,
                data: contents.as_ptr() as *mut c_void,
                size: std::mem::size_of_val(contents),
                count: 1,
            }
        }

        fn one<T>(kind: u32, value: &T) -> Self {
            Self::array(kind, std::slice::from_ref(value))
        }
    }

    type BufferSpecs = smallvec::SmallVec<[BufferSpec; 8]>;

    struct Inner {
        /// Kept open for the display's lifetime (vaGetDisplayDRM borrows the fd's
        /// device; closing it under a live display is the driver's problem to avoid).
        _file: Option<std::fs::File>,
        path: String,
        generation: u64,
        params: VaSessionParams,
        fns: &'static VaVtable,
        display: usize,
        config: u32,
        /// Used by [`Session`] alone, one picture at a time.
        context: u32,
        surfaces: Vec<u32>,
        /// Leases go back to the pool on the presenter's thread.
        state: Mutex<State>,
    }

    impl Inner {
        fn display(&self) -> *mut c_void {
            self.display as *mut c_void
        }

        fn state(&self) -> MutexGuard<'_, State> {
            self.state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        /// Creates every buffer in `specs` on this
        /// session's context, destroying the partial set on any failure (the local
        /// buffers die with the call, never leak into the driver).
        fn create_all(&self, specs: &[BufferSpec]) -> Result<smallvec::SmallVec<[u32; 8]>> {
            let mut created = smallvec::SmallVec::with_capacity(specs.len());
            for spec in specs {
                match self.create_buffer(spec) {
                    Ok(buffer) => created.push(buffer),
                    Err(error) => {
                        for buffer in &created {
                            // SAFETY: buffers just created above on this context.
                            unsafe { (self.fns.destroy_buffer)(self.display(), *buffer) };
                        }
                        return Err(error);
                    }
                }
            }
            Ok(created)
        }

        fn create_buffer(&self, spec: &BufferSpec) -> Result<u32> {
            let size = c_uint::try_from(spec.size).map_err(|_| VaapiDecodeError::Overflow)?;
            let count = c_uint::try_from(spec.count).map_err(|_| VaapiDecodeError::Overflow)?;
            let mut buffer = 0u32;
            // SAFETY: `data` points at `count` elements of `size` bytes that the caller keeps
            // alive for the call, in which libva copies them.
            check(
                unsafe {
                    (self.fns.create_buffer)(
                        self.display(),
                        self.context,
                        spec.kind,
                        size,
                        count,
                        spec.data,
                        &mut buffer,
                    )
                },
                "vaCreateBuffer",
            )?;
            Ok(buffer)
        }
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            // SAFETY: this inner created the context/config/surfaces on its display and
            // outlived every lease (leases hold the Arc). Statuses are best-effort: the
            // display is going away either way.
            unsafe {
                (self.fns.destroy_context)(self.display(), self.context);
                (self.fns.destroy_surfaces)(
                    self.display(),
                    self.surfaces.as_mut_ptr(),
                    self.surfaces.len() as c_int,
                );
                (self.fns.destroy_config)(self.display(), self.config);
                (self.fns.terminate)(self.display());
            }
        }
    }

    /// One leased decoded surface: the presenter's handle until it drops, which
    /// returns the surface to the pool (never destroys it per frame — the pool owns
    /// the surfaces for the session's life).
    pub struct OutputLease {
        inner: Arc<Inner>,
        slot: usize,
        export: crate::dmabuf::Export,
    }

    // SAFETY: the export's display is the one `inner` keeps alive, which libva serves from any
    // thread, and its file descriptors belong to the export alone.
    unsafe impl Send for OutputLease {}

    impl OutputLease {
        fn new(inner: &Arc<Inner>, slot: usize) -> Self {
            inner.state().pool.acquire_lease(slot);
            // SAFETY: the surface is `inner`'s, and `inner` holds its display and surfaces
            // until the last lease is gone.
            let export = unsafe {
                crate::dmabuf::Export::of_native_surface(
                    inner.display(),
                    inner.surfaces[slot],
                    inner.generation,
                    inner.params.coded_width,
                    inner.params.coded_height,
                )
            };
            Self {
                inner: Arc::clone(inner),
                slot,
                export,
            }
        }

        pub fn generation(&self) -> u64 {
            self.inner.generation
        }

        pub fn coded_size(&self) -> (u32, u32) {
            (
                self.inner.params.coded_width,
                self.inner.params.coded_height,
            )
        }

        pub fn surface(&self) -> u32 {
            self.export.surface()
        }

        pub(super) fn display(&self) -> *mut c_void {
            self.inner.display()
        }

        /// What the presenter imports the surface from.
        pub fn export(&self) -> &crate::dmabuf::Export {
            &self.export
        }

        /// Waits until the picture is decoded, and tells a picture the GPU could not decode
        /// (`ExportError::DecodeError`) from one that cannot go to the presenter.
        pub fn finish(&self) -> std::result::Result<(), crate::dmabuf::ExportError> {
            self.export.finish().map(|_| ())
        }

        /// A second lease on the same surface (the presenter's retained picture):
        /// increments the pool lease count so the surface cannot be reallocated
        /// until both leases drop.
        pub fn clone_ref(&self) -> Self {
            Self::new(&self.inner, self.slot)
        }
    }

    impl fmt::Debug for OutputLease {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("VaapiOutputLease")
                .field("surface", &self.surface())
                .field("generation", &self.generation())
                .finish()
        }
    }

    impl Drop for OutputLease {
        fn drop(&mut self) {
            self.inner.state().pool.release_lease(self.slot);
        }
    }

    /// RAII guard for resources created during `Session::open_on_display`; destroys
    /// them in reverse creation order if any later step returns early with an error.
    struct OpenGuard {
        fns: &'static VaVtable,
        display: *mut c_void,
        config: u32,
        surfaces: Vec<u32>,
        context: u32,
        armed: bool,
    }

    impl OpenGuard {
        fn new(fns: &'static VaVtable, display: *mut c_void) -> Self {
            Self {
                fns,
                display,
                config: 0,
                surfaces: Vec::new(),
                context: 0,
                armed: true,
            }
        }

        fn disarm(mut self) -> (u32, Vec<u32>, u32) {
            self.armed = false;
            (
                self.config,
                std::mem::take(&mut self.surfaces),
                self.context,
            )
        }
    }

    impl Drop for OpenGuard {
        fn drop(&mut self) {
            if !self.armed {
                return;
            }
            // SAFETY: only handles recorded after their creation call succeeded are
            // stored here; `display` remains open until `open` terminates it.
            unsafe {
                if self.context != 0 {
                    (self.fns.destroy_context)(self.display, self.context);
                }
                if !self.surfaces.is_empty() {
                    (self.fns.destroy_surfaces)(
                        self.display,
                        self.surfaces.as_mut_ptr(),
                        self.surfaces.len() as c_int,
                    );
                }
                if self.config != 0 {
                    (self.fns.destroy_config)(self.display, self.config);
                }
            }
        }
    }

    /// RAII bracket ensuring a successful `vaBeginPicture` always closes with
    /// `vaEndPicture` even when `vaRenderPicture` returns an error.
    struct PictureGuard {
        fns: &'static VaVtable,
        display: *mut c_void,
        context: u32,
        active: bool,
    }

    impl PictureGuard {
        fn disarm(mut self) {
            self.active = false;
        }
    }

    impl Drop for PictureGuard {
        fn drop(&mut self) {
            if self.active {
                // SAFETY: `vaBeginPicture` succeeded on this context and `vaEndPicture`
                // has not been invoked yet; close the bracket before destroying buffers.
                unsafe {
                    (self.fns.end_picture)(self.display, self.context);
                }
            }
        }
    }

    /// A stateful VA-API decode session, whose leases can drop on the presenter thread while
    /// the decode thread submits.
    pub struct Session {
        inner: Arc<Inner>,
    }

    impl Session {
        /// Opens render node `node`, or the lowest one for none, which is FFmpeg's default
        /// device, for `params` while `held` pictures may be outside the decoder.
        pub fn open_node(node: Option<u32>, params: VaSessionParams, held: usize) -> Result<Self> {
            let path = match node {
                Some(minor) => format!("/dev/dri/renderD{minor}"),
                None => render_node_paths().into_iter().next().ok_or_else(|| {
                    VaapiDecodeError::Unsupported("no render node in /dev/dri".to_owned())
                })?,
            };
            Self::open(&path, params, held)
        }

        /// Opens `path` for `params`: display + initialize, profile/entrypoint/
        /// RT-format/max-size checks, config, context, exportable surfaces. Every
        /// failure refuses visibly with what was missing.
        fn open(path: &str, params: VaSessionParams, held: usize) -> Result<Self> {
            let fns = libva_fns()?;
            let file = open_render_node(path)?;
            use std::os::unix::io::AsRawFd;
            // SAFETY: `file` is kept in the session for its whole life (see Inner).
            let display = unsafe { (fns.get_display_drm)(file.as_raw_fd()) };
            if display.is_null() {
                return unsupported(format!("vaGetDisplayDRM({path}) returned no display"));
            }
            Self::open_with_vtable(fns, display, file, path, params, held)
        }

        pub(super) fn open_with_vtable(
            fns: &'static VaVtable,
            display: *mut c_void,
            file: std::fs::File,
            path: &str,
            params: VaSessionParams,
            held: usize,
        ) -> Result<Self> {
            let mut file = Some(file);
            let opened = Self::open_on_display(fns, display, &mut file, path, params, held);
            if opened.is_err() {
                // SAFETY: `display` was never handed out on the error path, and `file`, whose
                // descriptor the driver may use until here, is still open.
                unsafe { (fns.terminate)(display) };
            }
            opened.map(|inner| Self { inner })
        }

        fn open_on_display(
            fns: &'static VaVtable,
            display: *mut c_void,
            file: &mut Option<std::fs::File>,
            path: &str,
            params: VaSessionParams,
            held: usize,
        ) -> Result<Arc<Inner>> {
            let (mut major, mut minor) = (0, 0);
            // SAFETY: `display` is a live VADisplay from vaGetDisplayDRM.
            check(
                unsafe { (fns.initialize)(display, &mut major, &mut minor) },
                "vaInitialize",
            )?;
            // Vendor string for the refusal lines.
            let vendor = {
                // SAFETY: libva's static vendor string or null.
                let text = unsafe { (fns.query_vendor_string)(display) };
                if text.is_null() {
                    String::new()
                } else {
                    // SAFETY: NUL-terminated static string.
                    unsafe { CStr::from_ptr(text) }
                        .to_string_lossy()
                        .into_owned()
                }
            };
            let mut profiles = [0i32; 64];
            let mut num_profiles: c_int = 0;
            // SAFETY: buffers sized for the query.
            check(
                unsafe {
                    (fns.query_config_profiles)(display, profiles.as_mut_ptr(), &mut num_profiles)
                },
                "vaQueryConfigProfiles",
            )?;
            let profiles = &profiles[..(num_profiles.max(0) as usize).min(profiles.len())];
            if !profiles.contains(&params.profile) {
                return unsupported(format!(
                    "VA-API on {path} ({vendor}) offers no profile {} for {:?} (has {profiles:?})",
                    params.profile, params.codec
                ));
            }
            let mut entrypoints = [0i32; 16];
            let mut num_entrypoints: c_int = 0;
            // SAFETY: `params.profile` is in the queried list; buffers sized.
            check(
                unsafe {
                    (fns.query_config_entrypoints)(
                        display,
                        params.profile,
                        entrypoints.as_mut_ptr(),
                        &mut num_entrypoints,
                    )
                },
                "vaQueryConfigEntrypoints",
            )?;
            let entrypoints =
                &entrypoints[..(num_entrypoints.max(0) as usize).min(entrypoints.len())];
            if !entrypoints.contains(&VA_ENTRYPOINT_VLD) {
                return unsupported(format!(
                    "VA-API on {path} ({vendor}) offers no VLD entrypoint for profile {} (has {entrypoints:?})",
                    params.profile
                ));
            }
            let mut attribs = [
                VaConfigAttrib {
                    attrib_type: VA_CONFIG_ATTRIB_RT_FORMAT,
                    value: 0,
                },
                VaConfigAttrib {
                    attrib_type: VA_CONFIG_ATTRIB_MAX_PICTURE_WIDTH,
                    value: 0,
                },
                VaConfigAttrib {
                    attrib_type: VA_CONFIG_ATTRIB_MAX_PICTURE_HEIGHT,
                    value: 0,
                },
            ];
            // SAFETY: `attribs` is the caller-owned array vaGetConfigAttributes fills.
            check(
                unsafe {
                    (fns.get_config_attributes)(
                        display,
                        params.profile,
                        VA_ENTRYPOINT_VLD,
                        attribs.as_mut_ptr(),
                        attribs.len() as c_int,
                    )
                },
                "vaGetConfigAttributes",
            )?;
            let rt_format = attribs[0].value;
            if rt_format & VA_RT_FORMAT_YUV420 == 0 {
                return unsupported(format!(
                    "VA-API on {path} ({vendor}) offers no NV12 (VA_RT_FORMAT_YUV420) render target (mask {rt_format:#x})"
                ));
            }
            let (max_w, max_h) = (attribs[1].value, attribs[2].value);
            if max_w != 0 && params.coded_width > max_w {
                return unsupported(format!(
                    "coded width {} exceeds VA-API max picture width {max_w} on {path}",
                    params.coded_width
                ));
            }
            if max_h != 0 && params.coded_height > max_h {
                return unsupported(format!(
                    "coded height {} exceeds VA-API max picture height {max_h} on {path}",
                    params.coded_height
                ));
            }
            let mut guard = OpenGuard::new(fns, display);
            let mut config = 0u32;
            // SAFETY: `config_attribs` is live for the call; `config` receives
            // the id. The attribs carry the `vaGetConfigAttributes`-offered
            // RT-format mask masked to YUV420 (see `config_create_attribs`):
            // FFmpeg passes `NULL, 0` (`vaapi_decode_make_config`,
            // vaapi_decode.c), which is inert-equal on iHD but leaves other
            // drivers free to pick a non-NV12 decode atom; naming NV12 pins it
            // everywhere. The max-size offers were already checked above.
            let mut config_attribs = config_create_attribs(rt_format);
            let num_config_attribs = config_attribs.len() as c_int;
            check(
                unsafe {
                    (fns.create_config)(
                        display,
                        params.profile,
                        VA_ENTRYPOINT_VLD,
                        config_attribs.as_mut_ptr(),
                        num_config_attribs,
                        &mut config,
                    )
                },
                "vaCreateConfig",
            )?;
            guard.config = config;
            // Surface memory: ask what the just-created config supports (the
            // FFmpeg hwcontext sequence: config first, then attrib query — a
            // bare display/profile query is not enough), and require an
            // exportable type, preferring DRM-PRIME-2. The refusal names the
            // raw query result (attrib count + mem-type mask) for diagnosis.
            {
                let mut surface_attribs = [VaSurfaceAttrib::default(); 64];
                let mut num = surface_attribs.len() as c_uint;
                // SAFETY: `config` is live; the array is sized for the query.
                check(
                    unsafe {
                        (fns.query_surface_attributes)(
                            display,
                            config,
                            surface_attribs.as_mut_ptr(),
                            &mut num,
                        )
                    },
                    "vaQuerySurfaceAttributes",
                )?;
                let count = (num as usize).min(surface_attribs.len());
                let supported = surface_mem_type_mask(&surface_attribs[..count]);
                if pick_surface_mem_type(supported).is_none() {
                    return unsupported(format!(
                        "VA-API on {path} ({vendor}) offers no exportable surface memory (attribs {count}, mem-type mask {supported:#x})"
                    ));
                }
            }
            let count = params.surface_count(held);
            let mut surfaces = vec![0u32; count];
            // Surfaces before the context, passed as its render targets:
            // FFmpeg initializes its frames pool (allocating surfaces) before
            // `ff_vaapi_decode_init`'s `vaCreateContext`, which receives that
            // pool's surface list. Allocation (not import): the surfaces are
            // driver-allocated decode targets, so — as in FFmpeg's hwcontext
            // frames allocation — the mem-type attrib (when the driver takes
            // it) names the native VA type; DRM-PRIME-2 is the *export* type
            // the lease path applies later, and naming it here without an
            // external-buffer descriptor asks iHD for an import instead. iHD
            // takes no mem-type attrib at all (FFmpeg's ATTRIB_MEMTYPE quirk)
            // and defaults to the same VA allocation — but every driver gets
            // the NV12 pixel-format attrib (see `surface_create_attribs`).
            let mut surface_attribs =
                surface_create_attribs(surface_mem_type_attrib_unsupported_by(&vendor));
            let num_attribs = surface_attribs.len() as c_uint;
            // SAFETY: `config`'s display; `surfaces` sized for the request;
            // `surface_attribs` is live for the call and never empty.
            // Surfaces are recorded in `guard` only on success so a failed call
            // never feeds uncreated zero IDs to `vaDestroySurfaces`.
            check(
                unsafe {
                    (fns.create_surfaces)(
                        display,
                        VA_RT_FORMAT_YUV420,
                        params.coded_width,
                        params.coded_height,
                        surfaces.as_mut_ptr(),
                        count as c_uint,
                        surface_attribs.as_mut_ptr(),
                        num_attribs,
                    )
                },
                "vaCreateSurfaces",
            )?;
            guard.surfaces = surfaces;
            let context = create_context_on(fns, display, config, &guard.surfaces, &params)?;
            guard.context = context;
            let (config, surfaces, context) = guard.disarm();
            Ok(Arc::new(Inner {
                _file: file.take(),
                path: path.to_owned(),
                generation: next_session_generation(),
                params,
                fns,
                display: display as usize,
                config,
                context,
                surfaces,
                state: Mutex::new(State {
                    pool: SurfacePool::new(count),
                    references: References::new(&params, count),
                }),
            }))
        }

        pub fn generation(&self) -> u64 {
            self.inner.generation
        }

        pub fn path(&self) -> &str {
            &self.inner.path
        }

        pub fn coded_size(&self) -> (u32, u32) {
            (
                self.inner.params.coded_width,
                self.inner.params.coded_height,
            )
        }

        pub fn params(&self) -> &VaSessionParams {
            &self.inner.params
        }

        /// Submits one picture's buffers with pool slot `slot` as its target and leases it.
        fn decode_into(&mut self, slot: usize, specs: &[BufferSpec]) -> Result<OutputLease> {
            let mut buffers = self.inner.create_all(specs)?;
            let rendered = self.render_buffers(self.inner.surfaces[slot], &mut buffers);
            self.destroy_buffers(&buffers);
            rendered?;
            Ok(OutputLease::new(&self.inner, slot))
        }

        fn render_buffers(&self, target: u32, buffers: &mut [u32]) -> Result<()> {
            let inner = &self.inner;
            let context = inner.context;
            let Ok(count) = c_int::try_from(buffers.len()) else {
                return bad_params("too many VA-API picture buffers");
            };
            // SAFETY: context/target are this session's. The just-created IDs stay
            // live, in picture/IQ/slice order, until after vaEndPicture.
            unsafe {
                check(
                    (inner.fns.begin_picture)(inner.display(), context, target),
                    "vaBeginPicture",
                )?;
                let pic_guard = PictureGuard {
                    fns: inner.fns,
                    display: inner.display(),
                    context,
                    active: true,
                };
                check(
                    (inner.fns.render_picture)(
                        inner.display(),
                        context,
                        buffers.as_mut_ptr(),
                        count,
                    ),
                    "vaRenderPicture",
                )?;
                pic_guard.disarm();
                check(
                    (inner.fns.end_picture)(inner.display(), context),
                    "vaEndPicture",
                )
            }
        }

        fn destroy_buffers(&self, buffers: &[u32]) {
            for buffer in buffers {
                // SAFETY: buffers this call just created on this session's context.
                unsafe {
                    (self.inner.fns.destroy_buffer)(self.inner.display(), *buffer);
                }
            }
        }

        /// Decodes one H.264 access unit (`info` from the Phase 1 parser) into a
        /// pool surface and leases it.
        pub fn decode_h264(&mut self, au: &[u8], info: &PictureInfo) -> Result<OutputLease> {
            if info.slices_differ {
                return Err(VaapiDecodeError::Unsupported(
                    "an H.264 picture whose slices have different references".into(),
                ));
            }
            let H264Picture {
                target,
                curr,
                refs,
                list0,
                list1,
            } = {
                let State { pool, references } = &mut *self.inner.state();
                let References::H264(dpb) = references else {
                    return bad_params("H.264 decode on a non-H.264 session");
                };
                dpb.prepare(pool, &self.inner.surfaces, info)?
            };
            let pic = build_h264_picture_params(info, curr, &refs)?;
            let iq = build_h264_iq_matrix(info)?;
            let mut slices: Vec<(VaSliceParamsH264, &[u8])> = Vec::with_capacity(info.slices.len());
            for (index, slice) in info.slices.iter().enumerate() {
                slices.push((
                    build_h264_slice_params(info, index, &list0, &list1)?,
                    slice_data(au, slice.nal_range.clone())?,
                ));
            }
            let mut specs = BufferSpecs::with_capacity(2 + slices.len() * 2);
            specs.push(BufferSpec::one(VA_PICTURE_PARAMETER_BUFFER_TYPE, &pic));
            specs.push(BufferSpec::one(VA_IQ_MATRIX_BUFFER_TYPE, &iq));
            for (slice_params, data) in &slices {
                specs.push(BufferSpec::one(
                    VA_SLICE_PARAMETER_BUFFER_TYPE,
                    slice_params,
                ));
                specs.push(BufferSpec::whole(VA_SLICE_DATA_BUFFER_TYPE, data));
            }
            self.decode_into(target, &specs)
        }

        /// Decodes one HEVC access unit (`info` from the Phase 1 parser), also one the stream
        /// does not output (`pic_output_flag`), which later pictures predict from.
        /// Entry-point subsets (tiles/WPP rows inside a slice segment) ride the
        /// `VASubsetsParameterBufferType` buffer from `build_hevc_subsets_buffer`;
        /// a count past the driver capacity refuses visibly there, before any
        /// buffer is created.
        pub fn decode_hevc(&mut self, au: &[u8], info: &HevcPictureInfo) -> Result<OutputLease> {
            let HevcPicture { target, refs, used } = self
                .inner
                .state()
                .pool
                .prepare_hevc(&self.inner.surfaces, info)?;
            let pic = build_hevc_picture_params(info, self.inner.surfaces[target], &refs)?;
            // Built (and capacity-checked) before any buffer is created; the
            // `u32` entries are the driver's native-endian subset words.
            let subsets = build_hevc_subsets_buffer(info)?;
            let iq = if info.params.scaling_list_enabled_flag {
                Some(build_hevc_iq_matrix(info)?)
            } else {
                None
            };
            let mut slices: Vec<(VaSliceParamsHevc, &[u8])> = Vec::with_capacity(info.slices.len());
            for (index, slice) in info.slices.iter().enumerate() {
                slices.push((
                    build_hevc_slice_params(info, index, &used)?,
                    slice_data(au, slice.nal_range.clone())?,
                ));
            }
            let mut specs = BufferSpecs::with_capacity(3 + slices.len() * 2);
            specs.push(BufferSpec::one(VA_PICTURE_PARAMETER_BUFFER_TYPE, &pic));
            if let Some(iq) = &iq {
                specs.push(BufferSpec::one(VA_IQ_MATRIX_BUFFER_TYPE, iq));
            }
            if !subsets.is_empty() {
                specs.push(BufferSpec::whole(
                    VA_SUBSETS_PARAMETER_BUFFER_TYPE,
                    &subsets,
                ));
            }
            for (slice_params, data) in &slices {
                specs.push(BufferSpec::one(
                    VA_SLICE_PARAMETER_BUFFER_TYPE,
                    slice_params,
                ));
                specs.push(BufferSpec::whole(VA_SLICE_DATA_BUFFER_TYPE, data));
            }
            self.decode_into(target, &specs)
        }

        /// Decodes one AV1 picture of an access unit, also a hidden one. A
        /// `show_existing_frame` decodes nothing and leases that picture's surface.
        pub fn decode_av1(&mut self, au: &[u8], info: &Av1PictureInfo) -> Result<OutputLease> {
            if info.frame.show_existing_frame {
                let target = {
                    let References::Av1(slots) = &mut self.inner.state().references else {
                        return bad_params("AV1 decode on a non-AV1 session");
                    };
                    av1::show_existing(slots, &info.frame)?
                };
                return Ok(OutputLease::new(&self.inner, target));
            }
            let av1::Picture { target, map } = {
                let State { pool, references } = &mut *self.inner.state();
                let References::Av1(slots) = references else {
                    return bad_params("AV1 decode on a non-AV1 session");
                };
                av1::prepare(pool, slots, &self.inner.surfaces, &info.frame)?
            };
            let pic = av1::build_picture_params(info, self.inner.surfaces[target], map)?;
            let mut groups = smallvec::SmallVec::<[(av1::Tiles, &[u8]); 1]>::new();
            for group in &info.tile_groups {
                let data = au
                    .get(group.obu_range.clone())
                    .ok_or(VaapiDecodeError::BadParams(
                        "tile group outside the access unit",
                    ))?;
                groups.push((av1::build_tile_params(group)?, data));
            }
            let mut specs = BufferSpecs::with_capacity(1 + groups.len() * 2);
            specs.push(BufferSpec::one(VA_PICTURE_PARAMETER_BUFFER_TYPE, &pic));
            for (tiles, data) in &groups {
                specs.push(BufferSpec::array(VA_SLICE_PARAMETER_BUFFER_TYPE, tiles));
                specs.push(BufferSpec::whole(VA_SLICE_DATA_BUFFER_TYPE, data));
            }
            let lease = self.decode_into(target, &specs)?;
            if let References::Av1(slots) = &mut self.inner.state().references {
                slots.apply_refresh(&info.frame, target);
            }
            Ok(lease)
        }
    }

    impl fmt::Debug for Session {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("VaapiSession")
                .field("path", &self.inner.path)
                .field("generation", &self.inner.generation)
                .field("codec", &self.inner.params.codec)
                .finish()
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::{OutputLease, Session};
#[cfg(target_os = "linux")]
pub(crate) use linux::render_node_paths;

#[cfg(test)]
#[path = "vaapi_decode_tests.rs"]
mod tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "vaapi_decode_linux_tests.rs"]
mod linux_gpu_tests;
