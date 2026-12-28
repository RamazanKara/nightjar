//! Phase 3 of the native FFmpeg-free desktop decoders (`docs/designs/30-native-desktop-decoders.md`):
//! a native Windows D3D12 Video Decode (`ID3D12VideoDecodeCommandList::DecodeFrame`) H.264 session
//! fed by Phase 1's parser/DPB, mirroring `vk_decode`'s shape. Compile-checked only in this wave:
//! the `#[ignore]`d GPU test at the bottom must NOT be run on this host (its AMD Windows driver
//! crashes on new decode paths; D3D11VA via FFmpeg stays the only proven-safe path here).
//!
//! Windows-crate audit (windows 0.62.2, the version pinned in `Cargo.toml`): the D3D12 video
//! interfaces and `D3D12_VIDEO_DECODE_*` structs live in `windows::Win32::Media::MediaFoundation`
//! (gated on `Win32_Graphics_Direct3D12`, some fields also on `Win32_Graphics_Dxgi_Common`), not in
//! `Win32_Graphics_Direct3D12` — hence the two features added to `Cargo.toml` next to the already
//! enabled `Win32_Graphics_Dxgi_Common`. The crate carries *no* `DXVA_PicParams_H264` /
//! `DXVA_PicParams_HEVC` types at all (verified by grepping the vendored 0.62.2 sources), so the
//! packed DXVA mirrors below are defined locally from the SDK `dxva.h` layout
//! (`#[repr(C, packed(1))]`, matching its `#pragma pack(1)`). The sessions cover H.264
//! (8-bit NV12), HEVC Main/Main10 and AV1 Profile 0 (NV12 at 8 bits, P010 at 10 bits),
//! plus packed 4:4:4 for HEVC Main/Main10-444 and AV1 Profile 1 (AYUV at 8 bits, Y410
//! at 10 bits — there is no planar-444 DXGI texture format); 12-bit and 10-bit H.264
//! refuse visibly at open (see [`decode_output_format`]).
//!
//! Presenter bridge: the D3D11 presenter path consumes
//! `media::Frame::from_shared(d3d11::SharedFrame, …)`, and `SharedFrame` is D3D11VA-specific — it
//! leases a slot of the FFmpeg `DecodeBridge` (decode/render D3D11 device pair, `AVFrame` export,
//! bridge fences). A D3D12 decoded resource is therefore not wrapped in it: pool resources here
//! are created `D3D12_HEAP_FLAG_SHARED`, and the wired pipeline rung
//! (`stream::pipeline::d3d12_direct`) hands the presenter an [`OutputLease`] behind
//! `media::Picture::D3d12Video`; the presenter waits the lease's fence ([`OutputLease::wait`]),
//! opens [`OutputLease::shared_handle`] as an `ID3D11Texture2D` on the presenter device (same
//! adapter) and copies slice 0 into its video texture, feeding the same copied-D3D11VA
//! downstream (the held-direct branch stays `SharedFrame`/`media::Frame`-only). Every
//! picture — reference or not — decodes into its DPB slot and is then copied into a
//! distinct leased transient output (see [`OutputLease`]), so DPB eviction can never
//! overwrite a picture the presenter still shows: the copy runs only after the decode
//! fence completes, and the slot is reusable the moment that copy has been submitted.
//! The copy cannot ride the video-decode command list (the windows crate's
//! `ID3D12VideoDecodeCommandList` vtable offers `DecodeFrame`/`ResourceBarrier` but no
//! texture copy), so it runs on a separate direct list. Each queue signals its own
//! fence. Copies wait for decode and the next decode waits for copies of its output
//! or reference surfaces. Independent slots can overlap a stalled presenter.
//! The bitstream staging buffer is a ring of three (one per in-flight decode): a
//! buffer is overwritten only after a bounded CPU wait for *its* fence at reuse
//! (every third submit), and submit entry polls both fences non-blockingly
//! to advance the confirmed-decode count pipeline stall accounting keys off.
//! The presenter's D3D11 copy out of the transient is ordered the same way in the
//! other direction: the presenter opens this session's shared fences as
//! `ID3D11Fence`s (`ID3D11Device5::OpenSharedFence`), waits the copy fence on its
//! context (`ID3D11DeviceContext4::Wait`) before copying, and signals a per-transient
//! shared fence (`Context4::Signal`) after the copy; the session queues a
//! `copy_queue.Wait` on that same shared fence object before reusing the transient
//! (it is the `ID3D12Fence` the lease exports a handle for), so the D3D12 copy-in
//! can never overwrite a texture the D3D11 copy is still reading.

#[cfg(any(windows, test))]
use std::collections::VecDeque;
use std::fmt;
#[cfg(any(windows, test))]
use std::sync::Arc;
#[cfg(any(windows, test))]
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

#[cfg(any(windows, test))]
use super::dpb::Dpb;
use super::dpb::{DpbError, RefFrame, RefList};
use super::hevc::{hevc_default_scaling_lists, long_term_used};
#[cfg(any(windows, test))]
use super::types::Av1SeqParams;
use super::types::{
    Av1FilmGrainInfo, Av1FrameType, Av1GlobalMotionInfo, Av1PictureInfo, Codec, CodecParams,
    HevcParams, HevcPictureInfo, ParseError, PictureInfo, SliceKind,
};
use super::vk_decode_av1::Av1SlotMirror;
#[cfg(windows)]
use super::vk_decode_av1::{VkAv1DecodeError, plan_av1_setup};
#[cfg(any(windows, test))]
use super::vk_decode_hevc::HevcPocDpb;
use super::vk_decode_hevc::PocRef;
#[cfg(any(windows, test))]
use super::vk_decode_hevc::VkHevcDecodeError;

/// Why a D3D12VA session could not be opened or a picture could not be decoded. The `Windows`
/// variant stores the formatted `windows_core::Error` text, keeping this type usable from the
/// pure (non-Windows) builder surface too.
#[derive(Debug)]
pub enum D3d12DecodeError {
    /// The adapter/device does not offer this decode configuration; the message names what is
    /// missing (capability lines are part of the message, never a silent fall-through).
    Unsupported(String),
    /// A Windows/D3D12 call failed (message is the formatted OS error).
    Windows(String),
    /// The access unit did not parse (Phase 1 parser).
    Parse(ParseError),
    /// The software DPB could not place the picture.
    Dpb(DpbError),
    /// Session parameters this phase refuses (non-H.264, non-8-bit-4:2:0, field pictures).
    BadParams(&'static str),
    /// The picture's parameter identity differs from the session's open-time
    /// identity (H.264 sizing, an HEVC parameter-set redefinition, or an AV1
    /// sequence change): a fresh session would accept this picture. Kept
    /// distinct from [`Self::BadParams`] so the pipeline can classify a rebuild
    /// without matching on the message text; the Display text is the same
    /// refusal wording `BadParams` carried.
    ParameterChange(&'static str),
    /// Every transient output resource is leased to a shown picture: decoding this access unit
    /// would overwrite a picture still on screen, so the caller drops it. Nothing was marked
    /// — but the dropped access unit may have been a reference picture the DPB never saw
    /// (the parser's POC has advanced past it), so the session is poisoned: subsequent
    /// non-IDR pictures are refused with [`D3d12DecodeError::Poisoned`] until an IDR
    /// clears the DPB.
    PipelineFull,
    /// The session was poisoned by a `PipelineFull` drop and this non-IDR picture would
    /// decode against a DPB missing the dropped access unit. Fatal to the session (the
    /// pipeline falls back visibly); an IDR clears the poison instead.
    Poisoned,
    /// The DPB returned `Exhausted`: every occupant is a protected reference
    /// (listed, MMCO-named or long-term), so allocation cannot place the current
    /// picture without replacing one — and did not mutate the DPB trying. Fatal
    /// to the session (the pipeline falls back visibly); returned before any
    /// submission, never decoded against a wrong reference surface.
    ReferenceEvicted,
    /// A HEVC/AV1 picture references a picture the session's DPB no longer
    /// holds (packet loss: the referenced access unit was dropped). Fatal to
    /// the session (the pipeline falls back visibly); nothing was submitted.
    MissingReference,
    /// The fence did not reach the value within the bounded wait.
    Timeout,
    /// A size computation overflowed.
    Overflow,
}

impl fmt::Display for D3d12DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(why) => write!(f, "unsupported: {why}"),
            Self::Windows(why) => write!(f, "windows/d3d12 call failed: {why}"),
            Self::Parse(error) => write!(f, "access unit parse failed: {error}"),
            Self::Dpb(error) => write!(f, "DPB placement failed: {error}"),
            Self::BadParams(why) | Self::ParameterChange(why) => {
                write!(f, "session parameters refused: {why}")
            }
            Self::PipelineFull => write!(f, "every output resource is leased to a shown picture"),
            Self::Poisoned => write!(
                f,
                "session poisoned by a dropped access unit (PipelineFull): refusing \
                 non-IDR pictures until an IDR clears the DPB"
            ),
            Self::ReferenceEvicted => write!(
                f,
                "DPB allocation found no safe victim (every slot is a protected \
                 reference) (refusing to submit against a wrong reference)"
            ),
            Self::MissingReference => write!(
                f,
                "a referenced picture is missing from the DPB (the access unit \
                 carrying it was dropped)"
            ),
            Self::Timeout => write!(f, "fence wait timed out"),
            Self::Overflow => write!(f, "size computation overflowed"),
        }
    }
}

impl std::error::Error for D3d12DecodeError {}

impl From<ParseError> for D3d12DecodeError {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

impl From<DpbError> for D3d12DecodeError {
    fn from(error: DpbError) -> Self {
        Self::Dpb(error)
    }
}

type Result<T> = std::result::Result<T, D3d12DecodeError>;

#[cfg(windows)]
fn unsupported<T>(why: impl Into<String>) -> Result<T> {
    Err(D3d12DecodeError::Unsupported(why.into()))
}

/// One `DXVA_PicEntry_H264`: bits 0..6 the surface/slot index, bit 7 the associated flag
/// (long-term for reference entries; bottom-field for `CurrPic`, always 0 for the frame pictures
/// this phase accepts). Unused `RefFrameList` entries are the DXVA sentinel `0xFF` (index 127
/// with the associated bit set), not a bare `0x7F` — see [`build_h264_pic_params`].
pub fn h264_pic_entry(index: u32, associated: bool) -> u8 {
    ((index.min(0x7F) as u8) & 0x7F) | u8::from(associated) << 7
}

/// `DXVA_PicParams_H264` (SDK `dxva.h`, packed-1, 1040 bytes). Local mirror: the windows crate
/// does not ship this type. The `wBitFields` word holds the bitfield union (bit positions in
/// [`build_h264_pic_params`]).
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct PicParamsH264 {
    pub w_frame_width_in_mbs_minus1: u16,
    pub w_frame_height_in_mbs_minus1: u16,
    pub curr_pic: u8,
    pub num_ref_frames: u8,
    pub w_bit_fields: u16,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub reserved16_bits: u16,
    pub status_report_feedback_number: u32,
    pub ref_frame_list: [u8; 16],
    pub curr_field_order_cnt: [i32; 2],
    pub field_order_cnt_list: [[i32; 2]; 16],
    pub pic_init_qs_minus26: i8,
    pub chroma_qp_index_offset: i8,
    pub second_chroma_qp_index_offset: i8,
    pub continuation_flag: u8,
    pub pic_init_qp_minus26: i8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub reserved8_bits_a: u8,
    pub frame_num_list: [u16; 16],
    pub used_for_reference_flags: u32,
    pub non_existing_frame_flags: u16,
    pub frame_num: u16,
    pub log2_max_frame_num_minus4: u8,
    pub pic_order_cnt_type: u8,
    pub log2_max_pic_order_cnt_lsb_minus4: u8,
    pub delta_pic_order_always_zero_flag: u8,
    pub direct_8x8_inference_flag: u8,
    pub entropy_coding_mode_flag: u8,
    pub pic_order_present_flag: u8,
    pub num_slice_groups_minus1: u8,
    pub slice_group_map_type: u8,
    pub deblocking_filter_control_present_flag: u8,
    pub redundant_pic_cnt_present_flag: u8,
    pub reserved8_bits_b: u8,
    pub slice_group_change_rate_minus1: u16,
    pub slice_group_map: [u8; 810],
}

impl Default for PicParamsH264 {
    fn default() -> Self {
        // SAFETY: all-zero is the DXVA default for every field of this packed struct.
        unsafe { std::mem::zeroed() }
    }
}

/// `DXVA_Qmatrix_H264` (224 bytes): the resolved PPS 4x4 lists and the first two resolved 8x8
/// lists — all DXVA carries. Streams whose active 8x8 list is beyond the first two cannot be
/// expressed here (documented gap; the bundled streams do not use 8x8 transforms that way).
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct QmatrixH264 {
    pub scaling_lists_4x4: [[u8; 16]; 6],
    pub scaling_lists_8x8: [[u8; 64]; 2],
}

impl Default for QmatrixH264 {
    fn default() -> Self {
        // SAFETY: all-zero scaling lists are the DXVA "no lists" encoding.
        unsafe { std::mem::zeroed() }
    }
}

/// `DXVA_Slice_H264_Short` (10 bytes): where one slice's Annex-B bytes sit in the bitstream
/// buffer. The driver parses the slice header (including any ref-list modifications) from those
/// bytes; DXVA's short form carries no per-slice header fields of its own.
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct SliceH264Short {
    pub bs_nal_unit_data_location: u32,
    pub slice_bytes_in_buffer: u32,
    pub w_bad_slice_chopping: u16,
}

/// Appends one access unit's slices to a fresh buffer as Annex-B NAL units (fresh 3-byte start
/// codes, emulation-prevention bytes inside the copied ranges preserved, as in FFmpeg's
/// `d3d12va_h264.c`) and returns each slice's `(offset, length)` in that buffer, start code
/// included. DXVA/D3D12VA expects the bitstream buffer laid out exactly this way; the short
/// slice-control entries point at it.
/// `pack_h264_slices` output: the packed Annex-B bytes and each slice's
/// `(offset, length)` range inside them.
pub type PackedH264Slices = (Vec<u8>, Vec<(u32, u32)>);

/// Validate NAL ranges and write either the public packing offsets or DXVA's
/// typed short entries directly into the caller's storage. No intermediate
/// offsets vector is needed on the live decode path.
fn plan_slices<T: From<(u32, u32)>>(
    au: &[u8],
    ranges: impl ExactSizeIterator<Item = std::ops::Range<usize>>,
    prefix_len: usize,
    entries: &mut Vec<T>,
) -> Result<usize> {
    entries.clear();
    entries.reserve(ranges.len());
    let mut total = 0usize;
    for range in ranges {
        let nal = au.get(range).ok_or(D3d12DecodeError::Overflow)?;
        let start = u32::try_from(total).map_err(|_| D3d12DecodeError::Overflow)?;
        let nal_len = prefix_len
            .checked_add(nal.len())
            .ok_or(D3d12DecodeError::Overflow)?;
        let len = u32::try_from(nal_len).map_err(|_| D3d12DecodeError::Overflow)?;
        total = total
            .checked_add(nal_len)
            .ok_or(D3d12DecodeError::Overflow)?;
        entries.push((start, len).into());
    }
    Ok(total)
}

fn plan_h264_slices<T: From<(u32, u32)>>(
    au: &[u8],
    info: &PictureInfo,
    entries: &mut Vec<T>,
) -> Result<usize> {
    plan_slices(
        au,
        info.slices.iter().map(|s| s.nal_range.clone()),
        3,
        entries,
    )
}

fn write_h264_slices_into(au: &[u8], info: &PictureInfo, dst: &mut [u8]) -> usize {
    let mut offset = 0usize;
    for slice in &info.slices {
        let nal = &au[slice.nal_range.clone()];
        dst[offset..offset + 3].copy_from_slice(&[0, 0, 1]);
        offset += 3;
        dst[offset..offset + nal.len()].copy_from_slice(nal);
        offset += nal.len();
    }
    offset
}

pub fn pack_h264_slices(au: &[u8], info: &PictureInfo) -> Result<PackedH264Slices> {
    let mut ranges = Vec::new();
    let total = plan_h264_slices(au, info, &mut ranges)?;
    let mut packed = vec![0u8; total];
    write_h264_slices_into(au, info, &mut packed);
    Ok((packed, ranges))
}

/// Builds the `DXVA_Slice_H264_Short` array for `pack_h264_slices` output. `wBadSliceChopping`
/// stays 0: Phase-1 slice ranges are whole NAL units, never chopped.
pub fn build_h264_slice_control(ranges: &[(u32, u32)]) -> Vec<SliceH264Short> {
    ranges.iter().copied().map(SliceH264Short::from).collect()
}

impl From<(u32, u32)> for SliceH264Short {
    fn from((offset, len): (u32, u32)) -> Self {
        Self {
            bs_nal_unit_data_location: offset,
            slice_bytes_in_buffer: len,
            w_bad_slice_chopping: 0,
        }
    }
}

/// Pure `DXVA_PicParams_H264` builder: `info` is Phase 1's picture, `all_refs` every DPB
/// reference slot (the DPB contents before marking, not the active-count-truncated default
/// lists — a slice-header ref-list modification may select any DPB reference, so DXVA's single
/// combined `RefFrameList` must carry them all), `curr_slot` the DPB slot this picture decodes
/// into (its `CurrPic` index, excluded from the references), `dpb_capacity` the DPB slot count
/// the `CurrPic`/`RefFrameList` indices address as surfaces, and `bottom_poc_by_slot` each
/// slot's bottom-field POC (`None`/missing falls back to the top-field POC). The driver derives
/// L0/L1 from this list (applying any slice-header modifications it parses from the bitstream),
/// so `PictureInfo`'s explicit `ref_list_modification_*` entries are not translated (there is
/// no field for them). Fields Phase 1 does not mirror stay zero with documented meaning: slice
/// groups (`num_slice_groups_minus1`/`slice_group_map_type`/`SliceGroupMap` — PPS slice-group
/// data is not in `H264Params`; assumed absent, as in the bundled streams),
/// `non_existing_frame_flags` (DPB lists only existing pictures), and
/// `residual_colour_transform_flag` (mirrors `separate_colour_plane_flag`, the FFmpeg mapping).
pub fn build_h264_pic_params(
    info: &PictureInfo,
    all_refs: &[RefFrame],
    curr_slot: usize,
    dpb_capacity: usize,
    bottom_poc_by_slot: &[Option<i32>],
    feedback: u32,
) -> Result<PicParamsH264> {
    let h264 = info
        .params
        .h264
        .as_ref()
        .ok_or(D3d12DecodeError::BadParams(
            "picture carries no H.264 session parameters",
        ))?;
    // Deduplicated reference entries in the caller's order, current slot excluded.
    let mut refs = RefList::new();
    for reference in all_refs {
        if reference.slot != curr_slot && !refs.iter().any(|seen| seen.slot == reference.slot) {
            refs.push(*reference);
        }
    }
    if refs.len() > 16 {
        return Err(D3d12DecodeError::BadParams(
            "more than 16 references cannot be expressed in DXVA_PicParams_H264",
        ));
    }
    if refs.iter().any(|reference| reference.slot >= dpb_capacity) {
        return Err(D3d12DecodeError::BadParams(
            "reference slot outside the DPB capacity cannot be indexed in DXVA_PicParams_H264",
        ));
    }
    let frame_height_in_mbs_minus1 = ((2 - u32::from(h264.frame_mbs_only_flag))
        .checked_mul(
            h264.pic_height_in_map_units_minus1
                .checked_add(1)
                .ok_or(D3d12DecodeError::Overflow)?,
        )
        .and_then(|mbs| mbs.checked_sub(1))
        .and_then(|v| u16::try_from(v).ok()))
    .ok_or(D3d12DecodeError::Overflow)?;
    fn set_bit(bits: u16, bit: u32, value: bool) -> u16 {
        if value { bits | (1 << bit) } else { bits }
    }
    let mut bits: u16 = 0;
    bits = set_bit(bits, 1, h264.mb_adaptive_frame_field_flag); // MbaffFrameFlag
    bits = set_bit(bits, 2, h264.separate_colour_plane_flag); // residual_colour_transform_flag
    bits = set_bit(bits, 3, info.slice_type == SliceKind::Sp); // sp_for_switch_flag
    bits |= ((info.params.chroma_format_idc.min(3) as u16) & 0b11) << 4; // chroma_format_idc
    bits = set_bit(bits, 6, info.is_reference); // RefPicFlag
    bits = set_bit(bits, 7, h264.constrained_intra_pred_flag);
    bits = set_bit(bits, 8, h264.weighted_pred_flag);
    bits |= ((h264.weighted_bipred_idc.min(3) as u16) & 0b11) << 9; // weighted_bipred_idc
    bits = set_bit(bits, 11, true); // MbsConsecutiveFlag: frame pictures are consecutive
    bits = set_bit(bits, 12, h264.frame_mbs_only_flag);
    bits = set_bit(bits, 13, h264.transform_8x8_mode_flag);
    // MinLumaBipredSize8x8Flag: level-derived (level >= 3.1, level_idc >= 31), as the
    // reference implementations set it — not derived from weighted_bipred_idc.
    bits = set_bit(bits, 14, info.params.level_idc >= 31);
    // IntraPicFlag: every slice is intra, as FFmpeg clears it at the first other one.
    bits = set_bit(
        bits,
        15,
        info.slices
            .iter()
            .all(|slice| matches!(slice.slice_type, SliceKind::I | SliceKind::Si)),
    );
    // num_ref_frames is the SPS max_num_ref_frames (not the populated-entry count),
    // clamped to the DPB capacity the surfaces are indexed by. The reference-list
    // arrays are filled by the loop below; every other field is set here.
    let mut pp = PicParamsH264 {
        w_frame_width_in_mbs_minus1: u16::try_from(h264.pic_width_in_mbs_minus1)
            .map_err(|_| D3d12DecodeError::Overflow)?,
        w_frame_height_in_mbs_minus1: frame_height_in_mbs_minus1,
        curr_pic: h264_pic_entry(curr_slot as u32, false),
        num_ref_frames: (info.params.max_num_ref_frames as usize)
            .min(dpb_capacity)
            .min(16) as u8,
        w_bit_fields: bits,
        bit_depth_luma_minus8: info.params.bit_depth_luma.saturating_sub(8),
        bit_depth_chroma_minus8: info.params.bit_depth_chroma.saturating_sub(8),
        // Reserved16Bits = 3 signals that the Qmatrix scaling lists are present, in
        // the spec's zigzag order (the order the parser stores them in).
        reserved16_bits: 3,
        status_report_feedback_number: feedback,
        curr_field_order_cnt: [info.poc, info.poc.saturating_add(info.delta_poc_bottom)],
        pic_init_qs_minus26: h264.pic_init_qs_minus26,
        chroma_qp_index_offset: h264.chroma_qp_index_offset,
        second_chroma_qp_index_offset: h264.second_chroma_qp_index_offset,
        // ContinuationFlag must be set, or the driver ignores every field after it.
        continuation_flag: 1,
        pic_init_qp_minus26: h264.pic_init_qp_minus26,
        // The PPS defaults, as FFmpeg passes them: the driver reads each slice's own override
        // from its header, and a slice without one falls back to these.
        num_ref_idx_l0_active_minus1: h264.num_ref_idx_l0_default_active_minus1,
        num_ref_idx_l1_active_minus1: h264.num_ref_idx_l1_default_active_minus1,
        frame_num: u16::try_from(info.frame_num).map_err(|_| D3d12DecodeError::Overflow)?,
        log2_max_frame_num_minus4: h264.log2_max_frame_num_minus4,
        pic_order_cnt_type: h264.pic_order_cnt_type,
        log2_max_pic_order_cnt_lsb_minus4: h264.log2_max_pic_order_cnt_lsb_minus4,
        delta_pic_order_always_zero_flag: u8::from(h264.delta_pic_order_always_zero_flag),
        direct_8x8_inference_flag: u8::from(h264.direct_8x8_inference_flag),
        entropy_coding_mode_flag: u8::from(h264.entropy_coding_mode_flag),
        pic_order_present_flag: u8::from(h264.bottom_field_pic_order_in_frame_present_flag),
        deblocking_filter_control_present_flag: u8::from(
            h264.deblocking_filter_control_present_flag,
        ),
        redundant_pic_cnt_present_flag: u8::from(h264.redundant_pic_cnt_present_flag),
        ..Default::default()
    };
    for (entry, reference) in refs.iter().enumerate() {
        pp.ref_frame_list[entry] = h264_pic_entry(
            reference.slot as u32,
            reference.long_term_frame_idx.is_some(),
        );
        let bottom_poc = bottom_poc_by_slot
            .get(reference.slot)
            .copied()
            .flatten()
            .unwrap_or(reference.poc);
        pp.field_order_cnt_list[entry] = [reference.poc, bottom_poc];
        // Long-term entries carry their long_term_frame_idx in FrameNumList.
        let frame_num = reference.long_term_frame_idx.unwrap_or(reference.frame_num);
        pp.frame_num_list[entry] =
            u16::try_from(frame_num).map_err(|_| D3d12DecodeError::Overflow)?;
        // UsedForReferenceFlags carries two bits per entry; a frame reference is 3.
        pp.used_for_reference_flags |= 3u32 << (2 * entry as u32);
    }
    for entry in refs.len()..16 {
        pp.ref_frame_list[entry] = 0xFF;
    }
    Ok(pp)
}

/// Pure `DXVA_Qmatrix_H264` builder from `info`'s resolved PPS scaling lists (see the struct's
/// gap note on the two 8x8 slots).
pub fn build_h264_qmatrix(info: &PictureInfo) -> Result<QmatrixH264> {
    let h264 = info
        .params
        .h264
        .as_ref()
        .ok_or(D3d12DecodeError::BadParams(
            "picture carries no H.264 session parameters",
        ))?;
    Ok(QmatrixH264 {
        scaling_lists_4x4: h264.pps_scaling_lists_4x4,
        scaling_lists_8x8: [h264.pps_scaling_lists_8x8[0], h264.pps_scaling_lists_8x8[1]],
    })
}

/// One `DXVA_PicEntry_HEVC`: bits 0..6 the surface/slot index, bit 7 the associated
/// flag (long-term reference entries; always 0 for `CurrPic`). Unused `RefPicList`
/// entries are the DXVA sentinel `0xFF` — index 127 with the associated bit set.
pub fn hevc_pic_entry(index: u32, associated: bool) -> Result<u8> {
    if index > 0x7E {
        return Err(D3d12DecodeError::BadParams(
            "HEVC DPB slot index exceeds the DXVA PicEntry 7-bit index (max 0x7E; \
             0x7F/0xFF are the sentinel encodings)",
        ));
    }
    Ok(((index as u8) & 0x7F) | u8::from(associated) << 7)
}

/// `DXVA_PicParams_HEVC` (SDK `dxva.h` lines 1177-1279, packed-1, 232 bytes). Local
/// mirror: the pinned windows crate carries no DXVA picture-parameter types. The three
/// bitfield unions are kept as their raw words (`wFormatAndSequenceInfoFlags`,
/// `dwCodingParamToolFlags`, `dwCodingSettingPicturePropertyFlags`); bit positions are
/// built in [`build_hevc_pic_params`] exactly as the header declares them.
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct PicParamsHevc {
    pub pic_width_in_min_cbs_y: u16,
    pub pic_height_in_min_cbs_y: u16,
    pub w_format_and_sequence_info_flags: u16,
    pub curr_pic: u8,
    pub sps_max_dec_pic_buffering_minus1: u8,
    pub log2_min_luma_coding_block_size_minus3: u8,
    pub log2_diff_max_min_luma_coding_block_size: u8,
    pub log2_min_transform_block_size_minus2: u8,
    pub log2_diff_max_min_transform_block_size: u8,
    pub max_transform_hierarchy_depth_inter: u8,
    pub max_transform_hierarchy_depth_intra: u8,
    pub num_short_term_ref_pic_sets: u8,
    pub num_long_term_ref_pics_sps: u8,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub init_qp_minus26: i8,
    pub uc_num_delta_pocs_of_ref_rps_idx: u8,
    pub w_num_bits_for_short_term_rps_in_slice: u16,
    pub reserved_bits2: u16,
    pub dw_coding_param_tool_flags: u32,
    pub dw_coding_setting_picture_property_flags: u32,
    pub pps_cb_qp_offset: i8,
    pub pps_cr_qp_offset: i8,
    pub num_tile_columns_minus1: u8,
    pub num_tile_rows_minus1: u8,
    pub column_width_minus1: [u16; 19],
    pub row_height_minus1: [u16; 21],
    pub diff_cu_qp_delta_depth: u8,
    pub pps_beta_offset_div2: i8,
    pub pps_tc_offset_div2: i8,
    pub log2_parallel_merge_level_minus2: u8,
    pub curr_pic_order_cnt_val: i32,
    pub ref_pic_list: [u8; 15],
    pub reserved_bits5: u8,
    pub pic_order_cnt_val_list: [i32; 15],
    pub ref_pic_set_st_curr_before: [u8; 8],
    pub ref_pic_set_st_curr_after: [u8; 8],
    pub ref_pic_set_lt_curr: [u8; 8],
    pub reserved_bits6: u16,
    pub reserved_bits7: u16,
    pub status_report_feedback_number: u32,
}

impl Default for PicParamsHevc {
    fn default() -> Self {
        // SAFETY: all-zero is the DXVA default for every field of this packed struct.
        unsafe { std::mem::zeroed() }
    }
}

/// `DXVA_PicParams_HEVC_RangeExt` (SDK `dxva.h` since Windows 11 24H2, packed-1, 253 bytes): the
/// Main parameters with the range extension fields behind them, which the 4:4:4 profiles take.
/// `dwRangeExtensionFlags`, a `USHORT` despite its name, is kept as its raw word; the bit
/// positions are in [`build_hevc_range_ext`].
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct PicParamsHevcRangeExt {
    pub params: PicParamsHevc,
    pub dw_range_extension_flags: u16,
    pub diff_cu_chroma_qp_offset_depth: u8,
    pub log2_sao_offset_scale_luma: u8,
    pub log2_sao_offset_scale_chroma: u8,
    pub log2_max_transform_skip_block_size_minus2: u8,
    pub cb_qp_offset_list: [i8; 6],
    pub cr_qp_offset_list: [i8; 6],
    pub chroma_qp_offset_list_len_minus1: u8,
    pub reserved_bits9: u16,
}

/// `DXVA_Qmatrix_HEVC` (SDK `dxva.h` lines 1315-1325, packed-1, 1000 bytes): the
/// resolved HEVC scaling lists in the spec's diagonal scan order (the order the
/// parser stores and the bitstream codes them), the two 32x32 lists DXVA carries
/// (matrices 0 and 3), and the DC coefficients (`scaling_list_dc_coef_minus8 + 8`).
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct QmatrixHevc {
    pub uc_scaling_lists0: [[u8; 16]; 6],
    pub uc_scaling_lists1: [[u8; 64]; 6],
    pub uc_scaling_lists2: [[u8; 64]; 6],
    pub uc_scaling_lists3: [[u8; 64]; 2],
    pub uc_scaling_list_dc_coef_size_id2: [u8; 6],
    pub uc_scaling_list_dc_coef_size_id3: [u8; 2],
}

impl Default for QmatrixHevc {
    fn default() -> Self {
        // SAFETY: all-zero is the DXVA "no lists" encoding.
        unsafe { std::mem::zeroed() }
    }
}

/// `DXVA_Slice_HEVC_Short` (SDK `dxva.h` lines 1327-1332, packed-1, 10 bytes): where
/// one slice segment's Annex-B bytes sit in the bitstream buffer. The driver parses
/// the slice segment header from those bytes; DXVA's short form carries no per-slice
/// header fields of its own.
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct SliceHevcShort {
    pub bs_nal_unit_data_location: u32,
    pub slice_bytes_in_buffer: u32,
    pub w_bad_slice_chopping: u16,
}

/// `pack_hevc_slices` output: the packed Annex-B bytes and each slice segment's
/// `(offset, length)` range inside them.
pub type PackedHevcSlices = (Vec<u8>, Vec<(u32, u32)>);

fn plan_hevc_slices<T: From<(u32, u32)>>(
    au: &[u8],
    info: &HevcPictureInfo,
    entries: &mut Vec<T>,
) -> Result<usize> {
    plan_slices(
        au,
        info.slices.iter().map(|s| s.nal_range.clone()),
        3,
        entries,
    )
}

fn write_hevc_slices_into(au: &[u8], info: &HevcPictureInfo, dst: &mut [u8]) -> usize {
    let mut offset = 0usize;
    for slice in &info.slices {
        let nal = &au[slice.nal_range.clone()];
        dst[offset..offset + 3].copy_from_slice(&[0, 0, 1]);
        offset += 3;
        dst[offset..offset + nal.len()].copy_from_slice(nal);
        offset += nal.len();
    }
    offset
}

/// Packs one access unit as Annex-B NAL units (fresh 3-byte start codes,
/// emulation-prevention bytes preserved, as in DXVA2's `dxva2_hevc.c`) and
/// returns each slice's (offset, length) including its start code.
pub fn pack_hevc_slices(au: &[u8], info: &HevcPictureInfo) -> Result<PackedHevcSlices> {
    let mut ranges = Vec::new();
    let total = plan_hevc_slices(au, info, &mut ranges)?;
    let mut packed = vec![0u8; total];
    write_hevc_slices_into(au, info, &mut packed);
    Ok((packed, ranges))
}

/// Builds the `DXVA_Slice_HEVC_Short` array for [`pack_hevc_slices`] output.
/// `wBadSliceChopping` stays 0: Phase-1 slice ranges are whole NAL units, never chopped.
pub fn build_hevc_slice_control(ranges: &[(u32, u32)]) -> Vec<SliceHevcShort> {
    ranges.iter().copied().map(SliceHevcShort::from).collect()
}

impl From<(u32, u32)> for SliceHevcShort {
    fn from((offset, len): (u32, u32)) -> Self {
        Self {
            bs_nal_unit_data_location: offset,
            slice_bytes_in_buffer: len,
            w_bad_slice_chopping: 0,
        }
    }
}

/// Whether the HEVC decode arguments carry a `DXVA_Qmatrix_HEVC`: the SDK's D3D12VA path
/// passes the inverse-quantization matrix only when the SPS enables scaling lists
/// (`dwCodingParamToolFlags & 1`). Pure.
pub fn hevc_uses_qmatrix(params: &HevcParams) -> bool {
    params.scaling_list_enabled_flag
}

/// The SPS `sps_max_dec_pic_buffering_minus1` the highest sub-layer signals: HEVC
/// applies the highest signalled value to every lower sub-layer, which is what the
/// DXVA field carries (FFmpeg's `sps->temporal_layer[sps->max_sub_layers - 1]`).
/// Pure.
fn hevc_max_dec_pic_buffering_minus1(params: &HevcParams) -> u8 {
    params.max_dec_pic_buffering_minus1[usize::from(params.max_sub_layers_minus1.min(6))]
}

/// Pure `DXVA_PicParams_HEVC` builder: `info` is Phase 1's picture, `refs` its resolved
/// used-by-current references in signalled order (short-term negatives, short-term
/// positives, long-term — `HevcPocDpb::resolve`), `curr_slot` the DPB slot this picture
/// decodes into, `dpb_capacity` the pool the `CurrPic`/`RefPicList` surface indices
/// address, and `feedback` the status-report counter.
///
/// The RPS arrays carry *indices into `RefPicList`* (not surface indices), exactly as
/// the SDK defines them: `RefPicList` entries carry the surface slot and the long-term
/// associated flag, and `PicOrderCntValList` the matching POCs. For a short-term RPS
/// signalled in the slice header, `wNumBitsForShortTermRPSInSlice` carries the RPS bit
/// length and `ucNumDeltaPocsOfRefRpsIdx` the referenced set's delta count (0 for an
/// explicit set), exactly as FFmpeg's `dxva2_hevc.c` fills them — and only in that
/// case: SPS sets and IDR pictures keep both zero. A slice-signalled picture whose
/// parser info lacks either value refuses instead of guessing.
pub fn build_hevc_pic_params(
    info: &HevcPictureInfo,
    refs: &[PocRef],
    curr_slot: usize,
    dpb_capacity: usize,
    feedback: u32,
) -> Result<PicParamsHevc> {
    let params = &info.params;
    // A short-term RPS *inside the slice header* needs its bit length (so the
    // driver can find the end of the RPS to parse the rest of the slice
    // header) and, for an inter-predicted set, the referenced set's delta
    // count. The parser mirrors both (`slice_rps_bit_length` from cros's
    // measured `st_rps_bits`, `slice_rps_ref_delta_count` derived from the
    // referenced SPS set — 0 for an explicit set, as in FFmpeg); SPS sets
    // and IDR pictures (which carry no RPS syntax at all, the flag reading
    // false with nothing signalled) keep both DXVA fields zero, exactly as
    // FFmpeg's `dxva2_hevc.c` leaves them outside the slice-signalled case.
    // A slice-signalled picture missing either value — hand-built info, or
    // an inter-predicted set whose referenced set the parser could not
    // derive — refuses visibly instead of submitting unparsable bits.
    let (uc_num_delta_pocs_of_ref_rps_idx, w_num_bits_for_short_term_rps_in_slice) =
        if info.is_idr || info.short_term_ref_pic_set_sps_flag {
            (0, 0)
        } else {
            let bits = info.slice_rps_bit_length.filter(|&bits| bits > 0).ok_or(
                D3d12DecodeError::BadParams(
                    "HEVC short-term RPS signalled in the slice header lacks its \
                     RPS bit length (DXVA wNumBitsForShortTermRPSInSlice)",
                ),
            )?;
            let bits = u16::try_from(bits).map_err(|_| {
                D3d12DecodeError::BadParams(
                    "HEVC slice RPS bit length overflows DXVA \
                     wNumBitsForShortTermRPSInSlice (u16)",
                )
            })?;
            let ref_delta = info
                .slice_rps_ref_delta_count
                .ok_or(D3d12DecodeError::BadParams(
                    "HEVC short-term RPS signalled in the slice header lacks the \
                     referenced set's delta count (DXVA \
                     ucNumDeltaPocsOfRefRpsIdx): an inter-predicted set whose \
                     referenced SPS set could not be derived is not supported",
                ))?;
            let ref_delta = u8::try_from(ref_delta).map_err(|_| {
                D3d12DecodeError::BadParams(
                    "HEVC referenced-set delta count overflows DXVA \
                     ucNumDeltaPocsOfRefRpsIdx (u8)",
                )
            })?;
            (ref_delta, bits)
        };
    let set = &info.short_term_ref_pic_set;
    let before = set.used_by_curr_pic_s0.iter().filter(|&&used| used).count();
    let after = set.used_by_curr_pic_s1.iter().filter(|&&used| used).count();
    let long_term = usize::from(info.num_long_term_sps) + usize::from(info.num_long_term_pics);
    let long_term = (0..long_term)
        .filter(|&index| long_term_used(info, index))
        .count();
    if before > 8 || after > 8 || long_term > 8 || before + after + long_term > 15 {
        return Err(D3d12DecodeError::BadParams(
            "HEVC RPS exceeds the DXVA RefPicSet arrays (8 per side, 15 references)",
        ));
    }
    if curr_slot >= dpb_capacity {
        return Err(D3d12DecodeError::BadParams(
            "HEVC current slot outside the DPB capacity cannot be the DXVA CurrPic",
        ));
    }
    // None at all is a picture whose references are lost, none of them read.
    if !refs.is_empty() && refs.len() != before + after + long_term {
        return Err(D3d12DecodeError::BadParams(
            "HEVC resolved references do not match the picture's RPS used-by-current set",
        ));
    }
    if refs.iter().any(|reference| reference.slot >= dpb_capacity) {
        return Err(D3d12DecodeError::BadParams(
            "reference slot outside the DPB capacity cannot be indexed in DXVA_PicParams_HEVC",
        ));
    }
    if dpb_capacity == 0 || dpb_capacity > 16 {
        return Err(D3d12DecodeError::BadParams(
            "HEVC DPB capacity outside the DXVA/Main-profile 1..=16 slot range",
        ));
    }
    if info.colour_plane_id != 0 {
        return Err(D3d12DecodeError::BadParams(
            "HEVC colour_plane_id pictures (separate colour planes) are not supported",
        ));
    }
    if let Some(vui) = params.vui.as_ref()
        && vui.field_seq_flag
    {
        return Err(D3d12DecodeError::BadParams(
            "HEVC field_seq_flag (field-coded) streams are not supported: DXVA decodes \
             frame pictures only",
        ));
    }
    let min_cb_shift = params
        .log2_min_luma_coding_block_size_minus3
        .checked_add(3)
        .filter(|shift| *shift < 32)
        .ok_or(D3d12DecodeError::Overflow)?;
    let min_cb = 1u32 << min_cb_shift;
    let pic_width_in_min_cbs_y = u16::try_from(info.params.coded_width.div_ceil(min_cb))
        .map_err(|_| D3d12DecodeError::Overflow)?;
    let pic_height_in_min_cbs_y = u16::try_from(info.params.coded_height.div_ceil(min_cb))
        .map_err(|_| D3d12DecodeError::Overflow)?;
    let format_flags = ((u32::from(params.chroma_format_idc) & 0b11)
        | u32::from(params.separate_colour_plane_flag) << 2
        | (u32::from(params.bit_depth_luma_minus8) & 0b111) << 3
        | (u32::from(params.bit_depth_chroma_minus8) & 0b111) << 6
        | (u32::from(params.log2_max_pic_order_cnt_lsb_minus4) & 0b1111) << 9)
        as u16;
    let mut tools: u32 = 0;
    fn set_bit(bits: &mut u32, bit: u32, value: bool) {
        if value {
            *bits |= 1 << bit;
        }
    }
    set_bit(&mut tools, 0, params.scaling_list_enabled_flag);
    set_bit(&mut tools, 1, params.amp_enabled_flag);
    set_bit(&mut tools, 2, params.sample_adaptive_offset_enabled_flag);
    set_bit(&mut tools, 3, params.pcm_enabled_flag);
    if params.pcm_enabled_flag {
        tools |= (u32::from(params.pcm_sample_bit_depth_luma_minus1) & 0xF) << 4;
        tools |= (u32::from(params.pcm_sample_bit_depth_chroma_minus1) & 0xF) << 8;
        tools |= (u32::from(params.log2_min_pcm_luma_coding_block_size_minus3) & 0b11) << 12;
        tools |= (u32::from(params.log2_diff_max_min_pcm_luma_coding_block_size) & 0b11) << 14;
    }
    set_bit(&mut tools, 16, params.pcm_loop_filter_disabled_flag);
    set_bit(&mut tools, 17, params.long_term_ref_pics_present_flag);
    set_bit(&mut tools, 18, params.temporal_mvp_enabled_flag);
    set_bit(&mut tools, 19, params.strong_intra_smoothing_enabled_flag);
    set_bit(&mut tools, 20, params.dependent_slice_segments_enabled_flag);
    set_bit(&mut tools, 21, params.output_flag_present_flag);
    tools |= (u32::from(params.num_extra_slice_header_bits) & 0b111) << 22;
    set_bit(&mut tools, 25, params.sign_data_hiding_enabled_flag);
    set_bit(&mut tools, 26, params.cabac_init_present_flag);
    let mut picture_flags: u32 = 0;
    set_bit(&mut picture_flags, 0, params.constrained_intra_pred_flag);
    set_bit(&mut picture_flags, 1, params.transform_skip_enabled_flag);
    set_bit(&mut picture_flags, 2, params.cu_qp_delta_enabled_flag);
    set_bit(
        &mut picture_flags,
        3,
        params.slice_chroma_qp_offsets_present_flag,
    );
    set_bit(&mut picture_flags, 4, params.weighted_pred_flag);
    set_bit(&mut picture_flags, 5, params.weighted_bipred_flag);
    set_bit(&mut picture_flags, 6, params.transquant_bypass_enabled_flag);
    set_bit(&mut picture_flags, 7, params.tiles_enabled_flag);
    set_bit(
        &mut picture_flags,
        8,
        params.entropy_coding_sync_enabled_flag,
    );
    set_bit(&mut picture_flags, 9, params.uniform_spacing_flag);
    set_bit(
        &mut picture_flags,
        10,
        params.tiles_enabled_flag && params.loop_filter_across_tiles_enabled_flag,
    );
    set_bit(
        &mut picture_flags,
        11,
        params.loop_filter_across_slices_enabled_flag,
    );
    set_bit(
        &mut picture_flags,
        12,
        params.deblocking_filter_override_enabled_flag,
    );
    set_bit(
        &mut picture_flags,
        13,
        params.deblocking_filter_disabled_flag,
    );
    set_bit(
        &mut picture_flags,
        14,
        params.lists_modification_present_flag,
    );
    set_bit(
        &mut picture_flags,
        15,
        params.slice_segment_header_extension_present_flag,
    );
    set_bit(&mut picture_flags, 16, info.is_irap); // IrapPicFlag
    set_bit(&mut picture_flags, 17, info.is_idr); // IdrPicFlag
    set_bit(&mut picture_flags, 18, info.is_irap); // IntraPicFlag (the FFmpeg mapping)
    let mut column_widths = [0u16; 19];
    let mut row_heights = [0u16; 21];
    let mut num_tile_columns_minus1 = 0;
    let mut num_tile_rows_minus1 = 0;
    if params.tiles_enabled_flag {
        let columns = usize::from(params.num_tile_columns_minus1) + 1;
        let rows = usize::from(params.num_tile_rows_minus1) + 1;
        if columns > 20 || rows > 22 {
            return Err(D3d12DecodeError::BadParams(
                "HEVC tile grid exceeds the DXVA column/row width arrays",
            ));
        }
        num_tile_columns_minus1 = params.num_tile_columns_minus1;
        num_tile_rows_minus1 = params.num_tile_rows_minus1;
        if !params.uniform_spacing_flag {
            let wanted_columns = columns - 1;
            let wanted_rows = rows - 1;
            if params.column_width_minus1.len() < wanted_columns
                || params.row_height_minus1.len() < wanted_rows
            {
                return Err(D3d12DecodeError::BadParams(
                    "HEVC non-uniform tile grid is missing its column/row extents",
                ));
            }
            for (slot, &value) in column_widths
                .iter_mut()
                .zip(params.column_width_minus1.iter())
            {
                *slot = u16::try_from(value).map_err(|_| D3d12DecodeError::Overflow)?;
            }
            for (slot, &value) in row_heights.iter_mut().zip(params.row_height_minus1.iter()) {
                *slot = u16::try_from(value).map_err(|_| D3d12DecodeError::Overflow)?;
            }
        }
    }
    let mut ref_pic_list = [0xFFu8; 15];
    let mut pic_order_cnt_val_list = [0i32; 15];
    // A picture standing in for a lost one is in the set twice, and in this list once.
    let mut listed = smallvec::SmallVec::<[PocRef; 16]>::new();
    let mut set_entries = smallvec::SmallVec::<[u8; 16]>::new();
    for reference in refs {
        let entry = listed.iter().position(|other| other == reference);
        let entry = entry.unwrap_or(listed.len());
        if entry == listed.len() {
            ref_pic_list[entry] = hevc_pic_entry(reference.slot as u32, reference.long_term)?;
            pic_order_cnt_val_list[entry] = reference.poc;
            listed.push(*reference);
        }
        set_entries.push(entry as u8);
    }
    let rps_index = |start: usize, count: usize| -> [u8; 8] {
        let mut entries = [0xFFu8; 8];
        for (slot, &entry) in entries
            .iter_mut()
            .zip(set_entries.iter().skip(start).take(count))
        {
            *slot = entry;
        }
        entries
    };
    let ref_pic_set_st_curr_before = rps_index(0, before);
    let ref_pic_set_st_curr_after = rps_index(before, after);
    let ref_pic_set_lt_curr = rps_index(before + after, long_term);
    Ok(PicParamsHevc {
        pic_width_in_min_cbs_y,
        pic_height_in_min_cbs_y,
        w_format_and_sequence_info_flags: format_flags,
        curr_pic: hevc_pic_entry(curr_slot as u32, false)?,
        sps_max_dec_pic_buffering_minus1: hevc_max_dec_pic_buffering_minus1(params),
        log2_min_luma_coding_block_size_minus3: params.log2_min_luma_coding_block_size_minus3,
        log2_diff_max_min_luma_coding_block_size: params.log2_diff_max_min_luma_coding_block_size,
        log2_min_transform_block_size_minus2: params.log2_min_luma_transform_block_size_minus2,
        log2_diff_max_min_transform_block_size: params.log2_diff_max_min_luma_transform_block_size,
        max_transform_hierarchy_depth_inter: params.max_transform_hierarchy_depth_inter,
        max_transform_hierarchy_depth_intra: params.max_transform_hierarchy_depth_intra,
        num_short_term_ref_pic_sets: params.num_short_term_ref_pic_sets,
        num_long_term_ref_pics_sps: params.num_long_term_ref_pics_sps,
        num_ref_idx_l0_default_active_minus1: params.num_ref_idx_l0_default_active_minus1,
        num_ref_idx_l1_default_active_minus1: params.num_ref_idx_l1_default_active_minus1,
        init_qp_minus26: params.init_qp_minus26,
        uc_num_delta_pocs_of_ref_rps_idx,
        w_num_bits_for_short_term_rps_in_slice,
        reserved_bits2: 0,
        dw_coding_param_tool_flags: tools,
        dw_coding_setting_picture_property_flags: picture_flags,
        pps_cb_qp_offset: params.cb_qp_offset,
        pps_cr_qp_offset: params.cr_qp_offset,
        num_tile_columns_minus1,
        num_tile_rows_minus1,
        column_width_minus1: column_widths,
        row_height_minus1: row_heights,
        diff_cu_qp_delta_depth: params.diff_cu_qp_delta_depth,
        pps_beta_offset_div2: params.beta_offset_div2,
        pps_tc_offset_div2: params.tc_offset_div2,
        log2_parallel_merge_level_minus2: params.log2_parallel_merge_level_minus2,
        curr_pic_order_cnt_val: info.poc,
        ref_pic_list,
        reserved_bits5: 0,
        pic_order_cnt_val_list,
        ref_pic_set_st_curr_before,
        ref_pic_set_st_curr_after,
        ref_pic_set_lt_curr,
        reserved_bits6: 0,
        reserved_bits7: 0,
        status_report_feedback_number: feedback,
    })
}

/// Pure `DXVA_PicParams_HEVC_RangeExt` builder: `params` with the active parameter sets' range
/// extensions, in the field mapping of the FFmpeg patch that decodes 4:4:4 with D3D11VA
/// (`ffmpeg-patches/windows/0001-dxva-hevc-rext.patch`). All zero without the extensions.
pub fn build_hevc_range_ext(
    params: PicParamsHevc,
    source: &HevcParams,
) -> Result<PicParamsHevcRangeExt> {
    let narrow = |value: u32| u8::try_from(value).map_err(|_| D3d12DecodeError::Overflow);
    let mut ext = PicParamsHevcRangeExt {
        params,
        dw_range_extension_flags: 0,
        diff_cu_chroma_qp_offset_depth: 0,
        log2_sao_offset_scale_luma: 0,
        log2_sao_offset_scale_chroma: 0,
        log2_max_transform_skip_block_size_minus2: 0,
        cb_qp_offset_list: [0; 6],
        cr_qp_offset_list: [0; 6],
        chroma_qp_offset_list_len_minus1: 0,
        reserved_bits9: 0,
    };
    let mut flags = 0u16;
    if let Some(sps) = &source.range_extension {
        for (bit, set) in [
            sps.transform_skip_rotation_enabled_flag,
            sps.transform_skip_context_enabled_flag,
            sps.implicit_rdpcm_enabled_flag,
            sps.explicit_rdpcm_enabled_flag,
            sps.extended_precision_processing_flag,
            sps.intra_smoothing_disabled_flag,
            sps.persistent_rice_adaptation_enabled_flag,
            sps.high_precision_offsets_enabled_flag,
            sps.cabac_bypass_alignment_enabled_flag,
        ]
        .into_iter()
        .enumerate()
        {
            flags |= u16::from(set) << bit;
        }
    }
    if let Some(pps) = &source.pps_range_extension {
        flags |= u16::from(pps.cross_component_prediction_enabled_flag) << 9;
        flags |= u16::from(pps.chroma_qp_offset_list_enabled_flag) << 10;
        ext.diff_cu_chroma_qp_offset_depth = narrow(pps.diff_cu_chroma_qp_offset_depth)?;
        ext.log2_sao_offset_scale_luma = narrow(pps.log2_sao_offset_scale_luma)?;
        ext.log2_sao_offset_scale_chroma = narrow(pps.log2_sao_offset_scale_chroma)?;
        ext.log2_max_transform_skip_block_size_minus2 =
            narrow(pps.log2_max_transform_skip_block_size_minus2)?;
        if pps.chroma_qp_offset_list_enabled_flag {
            let last = narrow(pps.chroma_qp_offset_list_len_minus1)?;
            if last > 5 {
                return Err(D3d12DecodeError::BadParams(
                    "HEVC chroma QP offset list exceeds the 6 entries it can have",
                ));
            }
            ext.chroma_qp_offset_list_len_minus1 = last;
            for index in 0..=usize::from(last) {
                let offset =
                    |value: i32| i8::try_from(value).map_err(|_| D3d12DecodeError::Overflow);
                ext.cb_qp_offset_list[index] = offset(pps.cb_qp_offset_list[index])?;
                ext.cr_qp_offset_list[index] = offset(pps.cr_qp_offset_list[index])?;
            }
        }
    }
    ext.dw_range_extension_flags = flags;
    Ok(ext)
}

/// Refuses coding tools a session cannot be told about, which it would decode wrongly: range
/// extensions with 4:2:0, whose profiles take the Main parameters only, and screen content
/// coding, which has a DXVA profile of its own. Pure.
#[cfg(any(windows, test))]
fn refuse_untold_hevc_tools(params: &HevcParams) -> Result<()> {
    let screen_content = params.scc_extension.as_ref().is_some_and(|scc| {
        scc.curr_pic_ref_enabled_flag
            || scc.palette_mode_enabled_flag
            || scc.motion_vector_resolution_control_idc != 0
            || scc.intra_boundary_filtering_disabled_flag
    }) || params.pps_scc_extension.as_ref().is_some_and(|scc| {
        scc.curr_pic_ref_enabled_flag || scc.residual_adaptive_colour_transform_enabled_flag
    });
    if screen_content {
        return Err(D3d12DecodeError::BadParams(
            "HEVC screen content coding tools are not in the parameters of this session",
        ));
    }
    if params.chroma_format_idc == 3 {
        return Ok(());
    }
    let ext = build_hevc_range_ext(PicParamsHevc::default(), params)?;
    let sizes = [
        ext.diff_cu_chroma_qp_offset_depth,
        ext.log2_sao_offset_scale_luma,
        ext.log2_sao_offset_scale_chroma,
        ext.log2_max_transform_skip_block_size_minus2,
    ];
    if ext.dw_range_extension_flags != 0 || sizes != [0; 4] {
        return Err(D3d12DecodeError::BadParams(
            "HEVC range extension tools are not in the parameters of a 4:2:0 session",
        ));
    }
    Ok(())
}

/// Adds the pictures `pp`'s picture keeps for later ones without predicting from them, after
/// its used references. DXVA's `RefPicList` names every picture still marked for reference,
/// as FFmpeg fills it: a driver may drop what it holds for a surface missing from the list,
/// such as its motion vectors, and a later picture can still predict from it. The `RefPicSet`
/// arrays index the used entries only, so they stay as built.
#[cfg(any(windows, test))]
fn list_kept_hevc_references(pp: &mut PicParamsHevc, kept: &[PocRef]) -> Result<()> {
    let list = pp.ref_pic_list;
    let used = list.iter().position(|&entry| entry == 0xFF);
    let used = used.unwrap_or(list.len());
    if used + kept.len() > pp.ref_pic_list.len() {
        return Err(D3d12DecodeError::BadParams(
            "HEVC keeps more references than the DXVA RefPicList holds (15)",
        ));
    }
    for (offset, reference) in kept.iter().enumerate() {
        pp.ref_pic_list[used + offset] =
            hevc_pic_entry(reference.slot as u32, reference.long_term)?;
        pp.pic_order_cnt_val_list[used + offset] = reference.poc;
    }
    Ok(())
}

/// Pure `DXVA_Qmatrix_HEVC` builder from the active scaling lists (PPS lists when the
/// PPS signals them, else the SPS lists, else the spec's default lists when neither
/// structure is present — an absent set means the SPS lists, matching FFmpeg). The
/// parser stores lists in the spec's diagonal order, which is the order DXVA wants;
/// the DC coefficients convert from `scaling_list_dc_coef_minus8`.
pub fn build_hevc_qmatrix(params: &HevcParams) -> Result<QmatrixHevc> {
    let default_lists;
    let lists = if params.pps_scaling_list_data_present_flag {
        &params.pps_scaling_lists
    } else if params.scaling_list_data_present_flag {
        &params.scaling_lists
    } else {
        default_lists = hevc_default_scaling_lists();
        &default_lists
    };
    let mut dc_size_id2 = [0u8; 6];
    let mut dc_size_id3 = [0u8; 2];
    for (entry, &dc) in dc_size_id2
        .iter_mut()
        .zip(lists.scaling_list_dc_coef_minus8_16x16.iter())
    {
        *entry = u8::try_from(i32::from(dc) + 8).map_err(|_| D3d12DecodeError::Overflow)?;
    }
    // DXVA carries the two 32x32 matrices 0 and 3 only; the other four cannot be
    // expressed by this struct (as with the 8x8 slots' documented H.264 gap).
    for (entry, &dc) in dc_size_id3.iter_mut().zip(
        [
            lists.scaling_list_dc_coef_minus8_32x32[0],
            lists.scaling_list_dc_coef_minus8_32x32[3],
        ]
        .iter(),
    ) {
        *entry = u8::try_from(i32::from(dc) + 8).map_err(|_| D3d12DecodeError::Overflow)?;
    }
    Ok(QmatrixHevc {
        uc_scaling_lists0: lists.scaling_list_4x4,
        uc_scaling_lists1: lists.scaling_list_8x8,
        uc_scaling_lists2: lists.scaling_list_16x16,
        uc_scaling_lists3: [lists.scaling_list_32x32[0], lists.scaling_list_32x32[3]],
        uc_scaling_list_dc_coef_size_id2: dc_size_id2,
        uc_scaling_list_dc_coef_size_id3: dc_size_id3,
    })
}

/// One `DXVA_PicEntry_AV1` (SDK `dxva.h`, packed-1, 36 bytes): the surface index of
/// one reference name (`Index`, 0xFF when that AV1 slot holds no picture), the
/// referenced picture's extent, and the current picture's global-motion parameters for
/// that name. `GlobalMotionFlags` packs bit 0 `wminvalid` (no motion, or one the warp filter
/// cannot follow, [`Av1GlobalMotionInfo::warp_valid`]) and bits 1..2 `wmtype`.
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct PicEntryAv1 {
    pub width: u32,
    pub height: u32,
    pub wmmat: [i32; 6],
    pub global_motion_flags: u8,
    pub index: u8,
    pub reserved16_bits: u16,
}

/// `DXVA_PicParams_AV1` loop-filter block (SDK `dxva.h`, packed-1, 28 bytes): the
/// per-plane levels and sharpness, the mode/reference delta flags and tables, and the
/// loop-restoration types/sizes (`log2` units, 8 when no restoration is used).
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct LoopFilterAv1 {
    pub filter_level: [u8; 2],
    pub filter_level_u: u8,
    pub filter_level_v: u8,
    pub sharpness_level: u8,
    pub control_flags: u8,
    pub ref_deltas: [i8; 8],
    pub mode_deltas: [i8; 2],
    pub delta_lf_res: u8,
    pub frame_restoration_type: [u8; 3],
    pub log2_restoration_unit_size: [u16; 3],
    pub reserved16_bits: u16,
}

/// `DXVA_PicParams_AV1` quantization block (SDK `dxva.h`, packed-1, 12 bytes):
/// `ControlFlags` packs bit 0 `delta_q_present` and bits 1..2 `delta_q_res`; the QM
/// indices are 0xFF when the frame does not use a quantizer matrix.
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct QuantizationAv1 {
    pub control_flags: u8,
    pub base_qindex: u8,
    pub y_dc_delta_q: i8,
    pub u_dc_delta_q: i8,
    pub v_dc_delta_q: i8,
    pub u_ac_delta_q: i8,
    pub v_ac_delta_q: i8,
    pub qm_y: u8,
    pub qm_u: u8,
    pub qm_v: u8,
    pub reserved16_bits: u16,
}

/// `DXVA_PicParams_AV1` CDEF block (SDK `dxva.h`, packed-1, 17 bytes): `ControlFlags`
/// packs bits 0..1 `damping` (minus 3) and bits 2..3 `bits`; each strength packs the
/// 6-bit primary and 2-bit secondary value.
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct CdefAv1 {
    pub control_flags: u8,
    pub y_strengths: [u8; 8],
    pub uv_strengths: [u8; 8],
}

/// `DXVA_PicParams_AV1` segmentation block (SDK `dxva.h`, packed-1, 140 bytes):
/// `ControlFlags` carries the four segmentation flags, `feature_mask[i]` bit `j` is
/// `feature_enabled[i][j]`, and `feature_data` is the signalled value table.
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct SegmentationAv1 {
    pub control_flags: u8,
    pub reserved24_bits: [u8; 3],
    pub feature_mask: [u8; 8],
    pub feature_data: [[i16; 8]; 8],
}

/// `DXVA_PicParams_AV1` film-grain block (SDK `dxva.h`, packed-1, 158 bytes),
/// filled by `build_av1_film_grain` whenever the frame applies (or updates)
/// grain: `ControlFlags` packs apply, the scaling/coefficient shifts,
/// chroma-scaling, overlap, clip and identity bits in header order. The DXVA
/// block has no `update_grain`/`film_grain_params_ref_idx` fields (the parser
/// has already resolved referenced grain parameters into the frame fields);
/// `matrix_coeff_is_identity` is the one DXVA-only bit, derived from the
/// sequence colour config there.
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct FilmGrainAv1 {
    pub control_flags: u16,
    pub grain_seed: u16,
    pub scaling_points_y: [[u8; 2]; 14],
    pub num_y_points: u8,
    pub scaling_points_cb: [[u8; 2]; 10],
    pub num_cb_points: u8,
    pub scaling_points_cr: [[u8; 2]; 10],
    pub num_cr_points: u8,
    pub ar_coeffs_y: [u8; 24],
    pub ar_coeffs_cb: [u8; 25],
    pub ar_coeffs_cr: [u8; 25],
    pub cb_mult: u8,
    pub cb_luma_mult: u8,
    pub cr_mult: u8,
    pub cr_luma_mult: u8,
    pub reserved8_bits: u8,
    pub cb_offset: i16,
    pub cr_offset: i16,
}

/// `DXVA_PicParams_AV1` (SDK `dxva.h`, packed-1, 912 bytes). Local mirror: the pinned
/// windows crate ships no DXVA picture-parameter types. The unions are kept as raw
/// words (`coding`, `format`, the sub-blocks' `control_flags`); bit positions are built
/// in [`build_av1_pic_params`] exactly as the header declares them.
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct PicParamsAv1 {
    pub width: u32,
    pub height: u32,
    pub max_width: u32,
    pub max_height: u32,
    pub curr_pic_texture_index: u8,
    pub superres_denom: u8,
    pub bitdepth: u8,
    pub seq_profile: u8,
    pub tiles_cols: u8,
    pub tiles_rows: u8,
    pub tiles_context_update_id: u16,
    pub tiles_widths: [u16; 64],
    pub tiles_heights: [u16; 64],
    pub coding: u32,
    pub format: u8,
    pub primary_ref_frame: u8,
    pub order_hint: u8,
    pub order_hint_bits: u8,
    pub frame_refs: [PicEntryAv1; 7],
    pub ref_frame_map_texture_index: [u8; 8],
    pub loop_filter: LoopFilterAv1,
    pub quantization: QuantizationAv1,
    pub cdef: CdefAv1,
    pub interp_filter: u8,
    pub segmentation: SegmentationAv1,
    pub film_grain: FilmGrainAv1,
    pub reserved32_bits: u32,
    pub status_report_feedback_number: u32,
}

impl Default for PicParamsAv1 {
    fn default() -> Self {
        // SAFETY: all-zero is the DXVA default for every field of this packed struct.
        unsafe { std::mem::zeroed() }
    }
}

/// `DXVA_Tile_AV1` (SDK `dxva.h`, packed-1, 16 bytes): where one tile's bytes sit in
/// the concatenated tile-group buffer, its raster position, and the anchor frame
/// (0xFF for a normal picture).
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct DxvaTileAv1 {
    pub data_offset: u32,
    pub data_size: u32,
    pub row: u16,
    pub column: u16,
    pub reserved16_bits: u16,
    pub anchor_frame: u8,
    pub reserved8_bits: u8,
}

/// The concatenated tile-group data one AV1 submit feeds the driver, with one
/// [`DxvaTileAv1`] per raster tile pointing into it.
pub struct PackedAv1Tiles {
    pub packed: Vec<u8>,
    pub tiles: Vec<DxvaTileAv1>,
}

fn av1_u8(value: u32, why: &'static str) -> Result<u8> {
    u8::try_from(value).map_err(|_| D3d12DecodeError::BadParams(why))
}

fn av1_i8(value: i32, why: &'static str) -> Result<i8> {
    i8::try_from(value).map_err(|_| D3d12DecodeError::BadParams(why))
}

fn av1_frame_type_raw(frame_type: Av1FrameType) -> u8 {
    match frame_type {
        Av1FrameType::KeyFrame => 0,
        Av1FrameType::InterFrame => 1,
        Av1FrameType::IntraOnlyFrame => 2,
        Av1FrameType::SwitchFrame => 3,
    }
}

fn set_u32_bit(bits: &mut u32, bit: u32, value: bool) {
    if value {
        *bits |= 1 << bit;
    }
}

/// The AV1 open checks: this wave presents Profile-0 4:2:0 and Profile-1 4:4:4 at
/// 8 bits or 10 bits (420 as NV12/P010, 444 packed as AYUV/Y410), every other
/// seq_profile/chroma combination and 12-bit refuse visibly, mono refuses, frame-id
/// sequences refuse because `expectedFrameId` is not exposed by the parser, and the
/// DPB is the fixed 8 reference slots plus the current picture's setup image. The
/// full sequence parameters are kept as the session identity, so any sequence change
/// refuses at decode instead of decoding into the open-time pools.
#[cfg(any(windows, test))]
fn av1_capacity(params: &Av1SeqParams) -> Result<usize> {
    if params.bit_depth != 8 && params.bit_depth != 10 {
        return Err(D3d12DecodeError::BadParams(
            "only 8-bit and 10-bit AV1 open in this wave (12-bit AV1 \
             refuses visibly, never downconverted)",
        ));
    }
    // Profile 0 is 4:2:0; Profile 1 is the packed 4:4:4 path (no subsampling). Any
    // other pairing (Profile 0 at 444, Profile 1/2 at 420, 4:2:2, mono) refuses.
    let is420_profile0 =
        params.seq_profile == 0 && params.chroma_subsampling_x && params.chroma_subsampling_y;
    let is444_profile1 =
        params.seq_profile == 1 && !params.chroma_subsampling_x && !params.chroma_subsampling_y;
    if params.mono_chrome || !(is420_profile0 || is444_profile1) {
        return Err(D3d12DecodeError::BadParams(
            "only AV1 seq_profile 0 4:2:0 or seq_profile 1 4:4:4 opens in the D3D12VA \
             session (mono and every other seq_profile/chroma pairing refuses here)",
        ));
    }
    if params.max_frame_width == 0 || params.max_frame_height == 0 {
        return Err(D3d12DecodeError::BadParams(
            "AV1 maximum frame size is zero",
        ));
    }
    if params.frame_id_numbers_present_flag {
        return Err(D3d12DecodeError::BadParams(
            "AV1 frame_id_numbers_present_flag: expectedFrameId[8] is not exposed by the \
             parser, so frame-id streams are refused rather than zero-guessed",
        ));
    }
    // NUM_REF_FRAMES (8) plus one setup image for pictures that refresh nothing.
    Ok(9)
}

/// The DXVA film-grain block for one frame, mirroring FFmpeg's
/// `dxva2_av1.c` field mapping (and the Vulkan session's
/// `StdVideoAV1FilmGrain` build): filled when the frame applies or updates
/// grain, zeroed otherwise. `matrix_coefficients` is the sequence colour
/// config's raw value (0 = identity/RGB, FFmpeg's `AVCOL_SPC_RGB` test).
/// `update_grain` and `film_grain_params_ref_idx` have no DXVA fields: the
/// parser resolves referenced parameters into these fields before the
/// builder sees them, and an update always accompanies an apply in the
/// syntax, so the DXVA apply bit alone carries the presentation decision.
/// Values that leave their DXVA field (point counts past the 14/10/10
/// arrays, the 2-bit shift/lag fields, offsets past `i16`) refuse visibly
/// naming the field. Pure.
fn build_av1_film_grain(grain: &Av1FilmGrainInfo, matrix_coefficients: u8) -> Result<FilmGrainAv1> {
    if !(grain.apply_grain || grain.update_grain) {
        return Ok(FilmGrainAv1::default());
    }
    if grain.num_y_points > 14 || grain.num_cb_points > 10 || grain.num_cr_points > 10 {
        return Err(D3d12DecodeError::BadParams(
            "AV1 film grain point counts exceed the DXVA arrays \
             (num_y_points>14 or num_cb/cr_points>10)",
        ));
    }
    let scaling_shift = u16::from(grain.grain_scaling_minus_8);
    if scaling_shift > 0b11 {
        return Err(D3d12DecodeError::BadParams(
            "AV1 grain_scaling_minus_8 exceeds the DXVA 2-bit field",
        ));
    }
    if grain.ar_coeff_lag > 0b11 {
        return Err(D3d12DecodeError::BadParams(
            "AV1 ar_coeff_lag exceeds the DXVA 2-bit field",
        ));
    }
    if grain.ar_coeff_shift_minus_6 > 0b11 {
        return Err(D3d12DecodeError::BadParams(
            "AV1 ar_coeff_shift_minus_6 exceeds the DXVA 2-bit field",
        ));
    }
    if grain.grain_scale_shift > 0b11 {
        return Err(D3d12DecodeError::BadParams(
            "AV1 grain_scale_shift exceeds the DXVA 2-bit field",
        ));
    }
    // ControlFlags bits in `dxva.h` order: apply_grain, scaling_shift_minus8
    // (2), chroma_scaling_from_luma, ar_coeff_lag (2), ar_coeff_shift_minus6
    // (2), grain_scale_shift (2), overlap_flag, clip_to_restricted_range,
    // matrix_coeff_is_identity.
    let mut control_flags: u16 = u16::from(grain.apply_grain);
    control_flags |= scaling_shift << 1;
    control_flags |= u16::from(grain.chroma_scaling_from_luma) << 3;
    control_flags |= u16::from(grain.ar_coeff_lag) << 4;
    control_flags |= u16::from(grain.ar_coeff_shift_minus_6) << 6;
    control_flags |= u16::from(grain.grain_scale_shift) << 8;
    control_flags |= u16::from(grain.overlap_flag) << 10;
    control_flags |= u16::from(grain.clip_to_restricted_range) << 11;
    control_flags |= u16::from(matrix_coefficients == 0) << 12;
    let mut scaling_points_y = [[0u8; 2]; 14];
    for (point, pair) in scaling_points_y
        .iter_mut()
        .take(usize::from(grain.num_y_points))
        .enumerate()
    {
        *pair = [grain.point_y_value[point], grain.point_y_scaling[point]];
    }
    let mut scaling_points_cb = [[0u8; 2]; 10];
    for (point, pair) in scaling_points_cb
        .iter_mut()
        .take(usize::from(grain.num_cb_points))
        .enumerate()
    {
        *pair = [grain.point_cb_value[point], grain.point_cb_scaling[point]];
    }
    let mut scaling_points_cr = [[0u8; 2]; 10];
    for (point, pair) in scaling_points_cr
        .iter_mut()
        .take(usize::from(grain.num_cr_points))
        .enumerate()
    {
        *pair = [grain.point_cr_value[point], grain.point_cr_scaling[point]];
    }
    let mut ar_coeffs_y = [0u8; 24];
    ar_coeffs_y.copy_from_slice(&grain.ar_coeffs_y_plus_128[..24]);
    Ok(FilmGrainAv1 {
        control_flags,
        grain_seed: grain.grain_seed,
        scaling_points_y,
        num_y_points: grain.num_y_points,
        scaling_points_cb,
        num_cb_points: grain.num_cb_points,
        scaling_points_cr,
        num_cr_points: grain.num_cr_points,
        ar_coeffs_y,
        ar_coeffs_cb: grain.ar_coeffs_cb_plus_128,
        ar_coeffs_cr: grain.ar_coeffs_cr_plus_128,
        cb_mult: grain.cb_mult,
        cb_luma_mult: grain.cb_luma_mult,
        cr_mult: grain.cr_mult,
        cr_luma_mult: grain.cr_luma_mult,
        reserved8_bits: 0,
        cb_offset: i16::try_from(grain.cb_offset).map_err(|_| {
            D3d12DecodeError::BadParams("AV1 film grain cb_offset exceeds the DXVA i16 field")
        })?,
        cr_offset: i16::try_from(grain.cr_offset).map_err(|_| {
            D3d12DecodeError::BadParams("AV1 film grain cr_offset exceeds the DXVA i16 field")
        })?,
    })
}

/// Pure `DXVA_PicParams_AV1` builder, mirroring FFmpeg's `dxva2_av1.c` field mapping:
/// `mirror` maps AV1 slots to DPB images (the `RefFrameMapTextureIndex` table and each
/// name's surface index), `ref_sizes` keeps each DPB image's extent (after superres) so a
/// reference entry carries the referenced picture's size, and `curr_slot` is the DPB
/// image this picture decodes into. Surface indices are 0xFF when an AV1 slot has
/// never been refreshed. Global motion is the current frame's per-reference-name
/// `gm_type`/`gm_params` (the parser's mirror of FFmpeg's `cur_frame.gm_*`);
/// `wminvalid` is set for a motion the warp filter cannot follow, as FFmpeg's `gm_invalid`,
/// and for the identity entry, which has no motion to follow.
/// `StatusReportFeedbackNumber` stays 0: FFmpeg leaves it 0 too (a non-zero value is
/// documented to break decoding on some drivers).
pub fn build_av1_pic_params(
    info: &Av1PictureInfo,
    mirror: &Av1SlotMirror,
    ref_sizes: &[(u32, u32)],
    curr_slot: usize,
) -> Result<PicParamsAv1> {
    let frame = &info.frame;
    let params = &info.params;
    if frame.show_existing_frame {
        // Never built: the session routes show-existing pictures to its
        // no-decode transient copy before any pic-params exist. Kept as the
        // builder's own guard so a stray call refuses visibly.
        return Err(D3d12DecodeError::BadParams(
            "AV1 show_existing_frame pictures carry no tile data for D3D12VA and are \
             not submitted (the session presents the referenced slot instead)",
        ));
    }
    if params.frame_id_numbers_present_flag {
        return Err(D3d12DecodeError::BadParams(
            "AV1 frame_id_numbers_present_flag is not representable (expectedFrameId is \
             not exposed) and refuses at decode too",
        ));
    }
    if curr_slot >= mirror.capacity() {
        return Err(D3d12DecodeError::BadParams(
            "AV1 current DPB slot outside the session pool cannot be CurrPic",
        ));
    }
    if frame.frame_width == 0 || frame.frame_height == 0 {
        return Err(D3d12DecodeError::BadParams("AV1 frame size is zero"));
    }
    if frame.upscaled_width > params.max_frame_width || frame.frame_height > params.max_frame_height
    {
        return Err(D3d12DecodeError::BadParams(
            "AV1 frame is larger than its sequence allows, which the textures are made for",
        ));
    }
    let tile = &frame.tile_info;
    if tile.tile_cols == 0 || tile.tile_rows == 0 || tile.tile_cols > 64 || tile.tile_rows > 64 {
        return Err(D3d12DecodeError::BadParams(
            "AV1 tile grid is empty or exceeds the DXVA 64x64 tile arrays",
        ));
    }
    let columns = tile.tile_cols as usize;
    let rows = tile.tile_rows as usize;
    if tile.width_in_sbs_minus_1.len() < columns || tile.height_in_sbs_minus_1.len() < rows {
        return Err(D3d12DecodeError::BadParams(
            "AV1 tile grid is missing its superblock extents",
        ));
    }
    let mut tiles_widths = [0u16; 64];
    let mut tiles_heights = [0u16; 64];
    for (index, &value) in tile.width_in_sbs_minus_1.iter().take(columns).enumerate() {
        tiles_widths[index] = value
            .checked_add(1)
            .and_then(|v| u16::try_from(v).ok())
            .ok_or(D3d12DecodeError::Overflow)?;
    }
    for (index, &value) in tile.height_in_sbs_minus_1.iter().take(rows).enumerate() {
        tiles_heights[index] = value
            .checked_add(1)
            .and_then(|v| u16::try_from(v).ok())
            .ok_or(D3d12DecodeError::Overflow)?;
    }
    let mut coding: u32 = 0;
    set_u32_bit(&mut coding, 0, params.use_128x128_superblock);
    set_u32_bit(&mut coding, 1, params.enable_intra_edge_filter);
    set_u32_bit(&mut coding, 2, params.enable_interintra_compound);
    set_u32_bit(&mut coding, 3, params.enable_masked_compound);
    set_u32_bit(&mut coding, 4, frame.allow_warped_motion);
    set_u32_bit(&mut coding, 5, params.enable_dual_filter);
    set_u32_bit(&mut coding, 6, params.enable_jnt_comp);
    set_u32_bit(&mut coding, 7, frame.allow_screen_content_tools != 0);
    set_u32_bit(&mut coding, 8, frame.force_integer_mv != 0);
    set_u32_bit(&mut coding, 9, params.enable_cdef);
    set_u32_bit(&mut coding, 10, params.enable_restoration);
    set_u32_bit(&mut coding, 11, params.film_grain_params_present);
    set_u32_bit(&mut coding, 12, frame.allow_intrabc);
    set_u32_bit(&mut coding, 13, frame.allow_high_precision_mv);
    set_u32_bit(&mut coding, 14, frame.is_motion_mode_switchable);
    set_u32_bit(&mut coding, 15, params.enable_filter_intra);
    set_u32_bit(&mut coding, 16, frame.disable_frame_end_update_cdf);
    set_u32_bit(&mut coding, 17, frame.disable_cdf_update);
    set_u32_bit(&mut coding, 18, frame.reference_select);
    set_u32_bit(&mut coding, 19, frame.skip_mode_present);
    set_u32_bit(&mut coding, 20, frame.reduced_tx_set);
    set_u32_bit(&mut coding, 21, frame.use_superres);
    coding |= (frame.tx_mode & 0b11) << 22;
    set_u32_bit(&mut coding, 24, frame.use_ref_frame_mvs);
    set_u32_bit(&mut coding, 25, params.enable_ref_frame_mvs);
    set_u32_bit(&mut coding, 26, frame.refresh_frame_flags != 0); // reference_frame_update
    let format = (av1_frame_type_raw(frame.frame_type) & 0b11)
        | u8::from(frame.show_frame) << 2
        | u8::from(frame.showable_frame) << 3
        | u8::from(params.chroma_subsampling_x) << 4
        | u8::from(params.chroma_subsampling_y) << 5
        | u8::from(params.mono_chrome) << 6;
    let mut frame_refs = [PicEntryAv1::default(); 7];
    for (name, entry) in frame_refs.iter_mut().enumerate() {
        let slot = usize::from(frame.ref_frame_indices[name]);
        let resolved = mirror.dpb_of(slot);
        let (index, width, height) = match resolved {
            Some(dpb) => {
                let (width, height) = ref_sizes.get(dpb).copied().unwrap_or((0, 0));
                (frame.ref_frame_indices[name], width, height)
            }
            None => (0xFF, 0, 0),
        };
        // gm arrays are indexed by reference type: INTRA (0), LAST (1) .. ALTREF (7).
        let gm_index = 1 + name;
        let gm_type = frame.global_motion.gm_type[gm_index];
        if gm_type > 3 {
            return Err(D3d12DecodeError::BadParams(
                "AV1 global-motion type exceeds the DXVA 2-bit field",
            ));
        }
        let wmmat = frame.global_motion.gm_params[gm_index];
        *entry = PicEntryAv1 {
            width,
            height,
            wmmat,
            global_motion_flags: u8::from(gm_type == 0 || !Av1GlobalMotionInfo::warp_valid(&wmmat))
                | ((gm_type as u8) << 1),
            index,
            reserved16_bits: 0,
        };
    }
    let mut ref_frame_map_texture_index = [0xFFu8; 8];
    for (slot, entry) in ref_frame_map_texture_index.iter_mut().enumerate() {
        if let Some(dpb) = mirror.dpb_of(slot) {
            *entry = u8::try_from(dpb).map_err(|_| D3d12DecodeError::Overflow)?;
        }
    }
    let loop_filter_info = &frame.loop_filter;
    let mut loop_control: u8 = 0;
    if loop_filter_info.loop_filter_delta_enabled {
        loop_control |= 1;
    }
    if loop_filter_info.loop_filter_delta_update {
        loop_control |= 2;
    }
    if loop_filter_info.delta_lf_multi {
        loop_control |= 4;
    }
    if loop_filter_info.delta_lf_present {
        loop_control |= 8;
    }
    let mut restoration_types = [0u8; 3];
    for (entry, &value) in restoration_types
        .iter_mut()
        .zip(frame.loop_restoration.frame_restoration_type.iter())
    {
        if value > 3 {
            return Err(D3d12DecodeError::BadParams(
                "AV1 loop-restoration type exceeds the DXVA enum (0..3)",
            ));
        }
        *entry = value as u8;
    }
    // The parser stores loop-restoration *sample* sizes (64/128/256...); DXVA
    // wants their log2 (FFmpeg: 6+lr_unit_shift, 6+shift-uv_shift), and 8 when
    // no restoration is used.
    let log2_restoration_unit_size = if frame.loop_restoration.uses_lr {
        let mut log2_sizes = [0u16; 3];
        for (entry, &size) in log2_sizes
            .iter_mut()
            .zip(frame.loop_restoration.loop_restoration_size.iter())
        {
            if !size.is_power_of_two() {
                return Err(D3d12DecodeError::BadParams(
                    "AV1 loop-restoration unit size is not a power of two and has no \
                     log2 value for DXVA",
                ));
            }
            *entry = size.trailing_zeros() as u16;
        }
        log2_sizes
    } else {
        [8; 3]
    };
    let loop_filter = LoopFilterAv1 {
        filter_level: [
            loop_filter_info.loop_filter_level[0],
            loop_filter_info.loop_filter_level[1],
        ],
        filter_level_u: loop_filter_info.loop_filter_level[2],
        filter_level_v: loop_filter_info.loop_filter_level[3],
        sharpness_level: loop_filter_info.loop_filter_sharpness,
        control_flags: loop_control,
        ref_deltas: loop_filter_info.loop_filter_ref_deltas,
        mode_deltas: loop_filter_info.loop_filter_mode_deltas,
        delta_lf_res: loop_filter_info.delta_lf_res,
        frame_restoration_type: restoration_types,
        log2_restoration_unit_size,
        reserved16_bits: 0,
    };
    let mut quant_control: u8 = 0;
    if frame.delta_q_present {
        quant_control |= 1;
    }
    quant_control |= ((frame.delta_q_res & 0b11) as u8) << 1;
    let quantization = QuantizationAv1 {
        control_flags: quant_control,
        base_qindex: u8::try_from(frame.base_q_idx).map_err(|_| D3d12DecodeError::Overflow)?,
        y_dc_delta_q: av1_i8(frame.delta_q_y_dc, "AV1 delta_q_y_dc out of i8 range")?,
        u_dc_delta_q: av1_i8(frame.delta_q_u_dc, "AV1 delta_q_u_dc out of i8 range")?,
        v_dc_delta_q: av1_i8(frame.delta_q_v_dc, "AV1 delta_q_v_dc out of i8 range")?,
        u_ac_delta_q: av1_i8(frame.delta_q_u_ac, "AV1 delta_q_u_ac out of i8 range")?,
        v_ac_delta_q: av1_i8(frame.delta_q_v_ac, "AV1 delta_q_v_ac out of i8 range")?,
        qm_y: if frame.using_qmatrix {
            av1_u8(frame.qm_y, "AV1 qm_y exceeds u8")?
        } else {
            0xFF
        },
        qm_u: if frame.using_qmatrix {
            av1_u8(frame.qm_u, "AV1 qm_u exceeds u8")?
        } else {
            0xFF
        },
        qm_v: if frame.using_qmatrix {
            av1_u8(frame.qm_v, "AV1 qm_v exceeds u8")?
        } else {
            0xFF
        },
        reserved16_bits: 0,
    };
    let damping_minus_3 = frame
        .cdef
        .cdef_damping
        .checked_sub(3)
        .filter(|value| *value <= 3)
        .ok_or(D3d12DecodeError::BadParams(
            "AV1 cdef_damping leaves the DXVA 2-bit minus-3 field",
        ))?;
    if frame.cdef.cdef_bits > 3 {
        return Err(D3d12DecodeError::BadParams(
            "AV1 cdef_bits exceeds the DXVA 2-bit field",
        ));
    }
    let strength = |primary: u32, secondary: u32| -> Result<u8> {
        // `cros-codecs` expands coded secondary CDEF strength `3` to `4`
        // (AV1 spec §5.9.19); DXVA `DXVA_PicParams_AV1::cdef` expects the raw
        // 2-bit bitstream syntax element (0..=3) packed in bits 6..7.
        let secondary = if secondary == 4 { 3 } else { secondary };
        if primary > 0x3F || secondary > 0x3 {
            return Err(D3d12DecodeError::BadParams(
                "AV1 CDEF strength exceeds its 6-/2-bit DXVA packing",
            ));
        }
        Ok((primary | (secondary << 6)) as u8)
    };
    let mut y_strengths = [0u8; 8];
    let mut uv_strengths = [0u8; 8];
    for index in 0..8 {
        y_strengths[index] = strength(
            frame.cdef.cdef_y_pri_strength[index],
            frame.cdef.cdef_y_sec_strength[index],
        )?;
        uv_strengths[index] = strength(
            frame.cdef.cdef_uv_pri_strength[index],
            frame.cdef.cdef_uv_sec_strength[index],
        )?;
    }
    let cdef = CdefAv1 {
        control_flags: (damping_minus_3 as u8) | ((frame.cdef.cdef_bits as u8) << 2),
        y_strengths,
        uv_strengths,
    };
    let mut segmentation_control: u8 = 0;
    if frame.segmentation.segmentation_enabled {
        segmentation_control |= 1;
    }
    if frame.segmentation.segmentation_update_map {
        segmentation_control |= 2;
    }
    if frame.segmentation.segmentation_update_data {
        segmentation_control |= 4;
    }
    if frame.segmentation.segmentation_temporal_update {
        segmentation_control |= 8;
    }
    let mut feature_mask = [0u8; 8];
    for (segment, mask) in feature_mask.iter_mut().enumerate() {
        for (feature, &enabled) in frame.segmentation.feature_enabled[segment]
            .iter()
            .enumerate()
        {
            if enabled {
                *mask |= 1 << feature;
            }
        }
    }
    let segmentation = SegmentationAv1 {
        control_flags: segmentation_control,
        reserved24_bits: [0; 3],
        feature_mask,
        feature_data: frame.segmentation.feature_data,
    };
    Ok(PicParamsAv1 {
        // The width after superres, as FFmpeg passes it; `superres_denom` gives the coded one.
        width: frame.upscaled_width,
        height: frame.frame_height,
        max_width: params.max_frame_width,
        max_height: params.max_frame_height,
        curr_pic_texture_index: u8::try_from(curr_slot).map_err(|_| D3d12DecodeError::Overflow)?,
        superres_denom: u8::try_from(frame.superres_denom)
            .map_err(|_| D3d12DecodeError::Overflow)?,
        bitdepth: av1_u8(params.bit_depth, "AV1 bit depth exceeds u8")?,
        seq_profile: params.seq_profile,
        tiles_cols: u8::try_from(tile.tile_cols).map_err(|_| D3d12DecodeError::Overflow)?,
        tiles_rows: u8::try_from(tile.tile_rows).map_err(|_| D3d12DecodeError::Overflow)?,
        tiles_context_update_id: u16::try_from(tile.context_update_tile_id)
            .map_err(|_| D3d12DecodeError::Overflow)?,
        tiles_widths,
        tiles_heights,
        coding,
        format,
        primary_ref_frame: av1_u8(frame.primary_ref_frame, "AV1 primary_ref_frame exceeds u8")?,
        order_hint: av1_u8(frame.order_hint, "AV1 order_hint exceeds u8")?,
        order_hint_bits: if params.enable_order_hint {
            u8::try_from(params.order_hint_bits)
                .map_err(|_| D3d12DecodeError::BadParams("AV1 order_hint_bits out of u8 range"))?
        } else {
            0
        },
        frame_refs,
        ref_frame_map_texture_index,
        loop_filter,
        quantization,
        cdef,
        interp_filter: av1_u8(
            frame.interpolation_filter,
            "AV1 interpolation_filter exceeds u8",
        )?,
        segmentation,
        film_grain: build_av1_film_grain(&frame.film_grain, params.matrix_coefficients)?,
        reserved32_bits: 0,
        status_report_feedback_number: 0,
    })
}

/// Concatenates one access unit's tile-group data (the parser's per-group OBU ranges,
/// which for a frame OBU are the tile-data subrange) and builds one [`DxvaTileAv1`]
/// per raster tile pointing into it. Tiles must arrive in raster order — the driver's
/// slice-control array addresses them by position — and every tile range must sit in
/// its tile group. Pure.
fn plan_av1_tiles(au: &[u8], info: &Av1PictureInfo, tiles: &mut Vec<DxvaTileAv1>) -> Result<usize> {
    tiles.clear();
    let expected_tiles = info
        .frame
        .tile_info
        .tile_cols
        .checked_mul(info.frame.tile_info.tile_rows)
        .ok_or(D3d12DecodeError::Overflow)?;
    let mut total: usize = 0;
    let tile_count = info.tile_groups.iter().map(|group| group.tiles.len()).sum();
    tiles.reserve(tile_count);
    let mut expect_index: u32 = 0;
    for group in &info.tile_groups {
        let group_bytes = au
            .get(group.obu_range.clone())
            .ok_or(D3d12DecodeError::Overflow)?;
        let group_base = u32::try_from(total).map_err(|_| D3d12DecodeError::Overflow)?;
        total = total
            .checked_add(group_bytes.len())
            .ok_or(D3d12DecodeError::Overflow)?;
        for tile in &group.tiles {
            if tile.tile_index != expect_index {
                return Err(D3d12DecodeError::BadParams(
                    "AV1 tile groups are not in raster order (the DXVA tile array \
                     would address tiles out of position)",
                ));
            }
            expect_index += 1;
            if tile.range.start < group.obu_range.start
                || tile.range.start > tile.range.end
                || tile.range.end > group.obu_range.end
            {
                return Err(D3d12DecodeError::BadParams(
                    "AV1 tile range lies outside its tile-group data",
                ));
            }
            let within = u32::try_from(tile.range.start - group.obu_range.start)
                .map_err(|_| D3d12DecodeError::Overflow)?;
            tiles.push(DxvaTileAv1 {
                data_offset: group_base
                    .checked_add(within)
                    .ok_or(D3d12DecodeError::Overflow)?,
                data_size: u32::try_from(tile.range.end - tile.range.start)
                    .map_err(|_| D3d12DecodeError::Overflow)?,
                row: u16::try_from(tile.tile_row).map_err(|_| D3d12DecodeError::Overflow)?,
                column: u16::try_from(tile.tile_col).map_err(|_| D3d12DecodeError::Overflow)?,
                reserved16_bits: 0,
                anchor_frame: 0xFF,
                reserved8_bits: 0,
            });
        }
    }
    if expect_index != expected_tiles {
        return Err(D3d12DecodeError::BadParams(
            "AV1 tile groups do not cover the frame's tile grid",
        ));
    }
    Ok(total)
}

fn write_av1_tiles_into(au: &[u8], info: &Av1PictureInfo, dst: &mut [u8]) -> usize {
    let mut offset = 0usize;
    for group in &info.tile_groups {
        let group_bytes = &au[group.obu_range.clone()];
        dst[offset..offset + group_bytes.len()].copy_from_slice(group_bytes);
        offset += group_bytes.len();
    }
    offset
}

pub fn pack_av1_tiles(au: &[u8], info: &Av1PictureInfo) -> Result<PackedAv1Tiles> {
    let mut tiles = Vec::new();
    let total = plan_av1_tiles(au, info, &mut tiles)?;
    let mut packed = vec![0u8; total];
    write_av1_tiles_into(au, info, &mut packed);
    Ok(PackedAv1Tiles { packed, tiles })
}

/// The `D3D12_VIDEO_DECODE_PROFILE_*` GUID for a codec/bit-depth/chroma triple, or
/// `None` where this wave accepts no profile (H.264 is 8-bit 4:2:0 only here; HEVC
/// Main/Main10 and AV1 Profile 0 at 8 or 10 bits open for 4:2:0; HEVC Main-444 /
/// Main10-444 and AV1 Profile 1 open for packed 4:4:4; 12-bit and any 10-bit H.264
/// refuse visibly). Constant names are the pinned windows crate's
/// (`D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN_444` / `_HEVC_MAIN10_444` /
/// `_AV1_PROFILE1`, SDK `d3d12video.h`).
#[cfg(windows)]
pub fn decode_profile_guid(
    codec: Codec,
    bit_depth_luma: u8,
    chroma444: bool,
) -> Option<windows_core::GUID> {
    use windows::Win32::Media::MediaFoundation as mf;
    match (codec, bit_depth_luma, chroma444) {
        (Codec::H264, 8, false) => Some(mf::D3D12_VIDEO_DECODE_PROFILE_H264),
        (Codec::Hevc, 8, false) => Some(mf::D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN),
        (Codec::Hevc, 10, false) => Some(mf::D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN10),
        (Codec::Hevc, 8, true) => Some(mf::D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN_444),
        (Codec::Hevc, 10, true) => Some(mf::D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN10_444),
        (Codec::Av1, 8 | 10, false) => Some(mf::D3D12_VIDEO_DECODE_PROFILE_AV1_PROFILE0),
        (Codec::Av1, 8 | 10, true) => Some(mf::D3D12_VIDEO_DECODE_PROFILE_AV1_PROFILE1),
        _ => None,
    }
}

/// `DXGI_FORMAT_NV12`'s value (the 8-bit 4:2:0 output format), kept numeric so the
/// format selection below stays pure.
pub const DECODE_FORMAT_NV12: u32 = 103;
/// `DXGI_FORMAT_P010`'s value (the 10-bit 4:2:0 output format), kept numeric so the
/// format selection below stays pure.
pub const DECODE_FORMAT_P010: u32 = 104;
/// `DXGI_FORMAT_AYUV`'s value (the 8-bit packed 4:4:4 output format; there is no
/// planar-444 DXGI texture format), kept numeric so format selection stays pure.
pub const DECODE_FORMAT_AYUV: u32 = 100;
/// `DXGI_FORMAT_Y410`'s value (the 10-bit packed 4:4:4 output format), kept numeric
/// so the format selection below stays pure. The 16-bit packed format (Y416, 102)
/// is out of scope and refuses.
pub const DECODE_FORMAT_Y410: u32 = 101;

/// The pure output-format selection for a session: 8-bit NV12 for every codec this
/// wave opens at 4:2:0, 10-bit P010 for HEVC Main10 and AV1 Profile 0, and packed
/// AYUV (8-bit) / Y410 (10-bit) for HEVC 444 and AV1 Profile 1. Everything else —
/// 12-bit HEVC/AV1, any 10-bit or 4:4:4 H.264, other depths — refuses visibly: there
/// is no downconvert path, so a heap must never be created in a format the presenter
/// cannot show. Pure.
pub fn decode_output_format(codec: Codec, bit_depth_luma: u8, chroma444: bool) -> Result<u32> {
    match (codec, bit_depth_luma, chroma444) {
        (Codec::H264, 8, false) | (Codec::Hevc, 8, false) | (Codec::Av1, 8, false) => {
            Ok(DECODE_FORMAT_NV12)
        }
        (Codec::Hevc, 10, false) | (Codec::Av1, 10, false) => Ok(DECODE_FORMAT_P010),
        (Codec::Hevc, 8, true) | (Codec::Av1, 8, true) => Ok(DECODE_FORMAT_AYUV),
        (Codec::Hevc, 10, true) | (Codec::Av1, 10, true) => Ok(DECODE_FORMAT_Y410),
        _ => Err(D3d12DecodeError::BadParams(
            "no D3D12VA output format for this codec/bit-depth/chroma (only 8-bit NV12, \
             HEVC/AV1 10-bit P010 and packed 4:4:4 AYUV/Y410 open; 12-bit and 10-bit \
             or 4:4:4 H.264 refuse visibly)",
        )),
    }
}

/// The sizing parameters a session's pools/heaps/DPB are created with, stored at open:
/// the SPS/PPS ids plus the coded extent, `max_num_ref_frames`, the frame-number
/// width, and the codec identity (codec, bit depths and chroma format — they select
/// the heap format, so a same-id depth/chroma/codec change must refuse too). A later
/// same-id SPS with different sizing would decode into old-sized textures/heap, so
/// [`SessionSizing::check`] refuses any mismatch — ids alone are not the session
/// identity. Pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionSizing {
    pub codec: Codec,
    pub chroma_format_idc: u8,
    pub bit_depth_luma: u8,
    pub bit_depth_chroma: u8,
    pub sps_id: u8,
    pub pps_id: u8,
    pub coded_width: u32,
    pub coded_height: u32,
    pub max_num_ref_frames: u32,
    pub log2_max_frame_num_minus4: u8,
}

impl SessionSizing {
    pub fn from_params(params: &CodecParams) -> Result<Self> {
        let h264 = params.h264.as_ref().ok_or(D3d12DecodeError::BadParams(
            "H.264 session parameters are missing",
        ))?;
        Ok(Self {
            codec: params.codec,
            chroma_format_idc: params.chroma_format_idc,
            bit_depth_luma: params.bit_depth_luma,
            bit_depth_chroma: params.bit_depth_chroma,
            sps_id: h264.sps_id,
            pps_id: h264.pps_id,
            coded_width: params.coded_width,
            coded_height: params.coded_height,
            max_num_ref_frames: params.max_num_ref_frames,
            log2_max_frame_num_minus4: h264.log2_max_frame_num_minus4,
        })
    }

    /// Refuses `params` when any sizing parameter differs from the open-time ones.
    pub fn check(&self, params: &CodecParams) -> Result<()> {
        if Self::from_params(params)? != *self {
            return Err(D3d12DecodeError::ParameterChange(
                "parameter-set sizing change needs a new D3D12VA session \
                 (codec / bit depth / chroma / coded size / max_num_ref_frames / \
                  log2_max_frame_num changed)",
            ));
        }
        Ok(())
    }
}

/// `D3D12_VIDEO_DECODE_CONFIGURATION_FLAG_REFERENCE_ONLY_ALLOCATIONS_REQUIRED`'s value
/// (verified against the pinned windows crate's constant in the tests).
#[cfg(any(windows, test))]
const REFERENCE_ONLY_ALLOCATIONS_REQUIRED: i32 = 4;

#[cfg(any(windows, test))]
const HEIGHT_ALIGNMENT_MULTIPLE_32_REQUIRED: i32 = 1;

/// Only the surfaces need this padding. The heap describes the coded bitstream.
#[cfg(any(windows, test))]
fn surface_size(
    width: u32,
    height: u32,
    format: u32,
    configuration_flags: i32,
) -> Result<(u32, u32)> {
    // NV12 and P010 store a chroma pair for each 2x2 square, including a partial one.
    let step = if matches!(format, DECODE_FORMAT_NV12 | DECODE_FORMAT_P010) {
        2
    } else {
        1
    };
    let rows = if configuration_flags & HEIGHT_ALIGNMENT_MULTIPLE_32_REQUIRED != 0 {
        32
    } else {
        step
    };
    Ok((
        width
            .checked_next_multiple_of(step)
            .ok_or(D3d12DecodeError::Overflow)?,
        height
            .checked_next_multiple_of(rows)
            .ok_or(D3d12DecodeError::Overflow)?,
    ))
}

/// Whether a probed configuration must be refused at open for its decode tier:
/// tier below 2 (tier 1 lacks the motion-vector/reference semantics this session
/// submits). Capturing the probe without gating it would silently decode on a
/// configuration the driver did not offer. Pure (`tier` is the raw probe value).
/// The reference-only flag is not a refusal: it selects the reference-only mode
/// (see [`reference_only_required`]).
#[cfg(any(windows, test))]
fn decode_tier_refusal(decode_tier: i32) -> Option<&'static str> {
    if decode_tier < 2 {
        Some("D3D12 video decode tier below 2 is not supported by this session")
    } else {
        None
    }
}

/// Deduplicates `reference_slots` excluding `output_index` into `out` so a
/// resource barrier batch never transitions the same slot twice or puts the
/// current output slot in `DecodeRead` before `DecodeWrite`.
#[cfg(any(windows, test))]
fn unique_reference_slots(reference_slots: &[usize], output_index: usize, out: &mut Vec<usize>) {
    out.clear();
    for &slot in reference_slots {
        if slot == output_index || out.contains(&slot) {
            continue;
        }
        out.push(slot);
    }
}

/// Displayable pool slots that need `DecodeRead` reference barriers around
/// `DecodeFrame`: empty in `reference_only` mode (where `ReferenceFrames`
/// binds only `ref_only` shadow textures and `resources` is touched solely at
/// `output_index` as `pOutputTexture2D`), and [`unique_reference_slots`]
/// otherwise.
#[cfg(any(windows, test))]
fn pool_reference_barrier_slots(
    reference_slots: &[usize],
    output_index: usize,
    reference_only: bool,
    out: &mut Vec<usize>,
) {
    if reference_only {
        out.clear();
    } else {
        unique_reference_slots(reference_slots, output_index, out);
    }
}

/// Whether a probed configuration requires reference-only allocations
/// (`D3D12_VIDEO_DECODE_CONFIGURATION_FLAG_REFERENCE_ONLY_ALLOCATIONS_REQUIRED`):
/// reference surfaces must be individually allocated `VIDEO_DECODE_REFERENCE_ONLY`
/// textures rather than taken from the decoder heap, and the decoded picture is
/// converted out of the output slot's shadow. Pure (`flags` is the raw probe value).
#[cfg(any(windows, test))]
fn reference_only_required(configuration_flags: i32) -> bool {
    configuration_flags & REFERENCE_ONLY_ALLOCATIONS_REQUIRED != 0
}

/// Why a poisoned session must refuse this picture: poisoned and not an IDR
/// (an IDR is allowed through to attempt recovery). Pure.
#[cfg(any(windows, test))]
fn poisoned_blocks(poisoned: bool, is_idr: bool) -> bool {
    poisoned && !is_idr
}

/// The poison flag after a decode attempt: a recovery picture (IDR/key frame)
/// clears the poison only when its submit succeeded, so a refusal on the way
/// (pack, parameter build, submit error) leaves the session poisoned for the
/// next non-recovery picture instead of believing recovery happened. Pure.
#[cfg(any(windows, test))]
fn poison_after_decode(poisoned: bool, is_recovery: bool, submitted: bool) -> bool {
    poisoned && !(is_recovery && submitted)
}

/// Maps the shared HEVC POC-table failures onto this session's typed refusals:
/// after a missing used reference the pipeline asks for a key frame, a table with
/// no room for the picture is fatal to the session, and the table's parameter
/// refusal keeps its own message. Nothing was submitted in any of them. Pure.
#[cfg(any(windows, test))]
fn hevc_error(error: VkHevcDecodeError) -> D3d12DecodeError {
    match error {
        VkHevcDecodeError::MissingReference(_) => D3d12DecodeError::MissingReference,
        VkHevcDecodeError::DpbExhausted => D3d12DecodeError::ReferenceEvicted,
        VkHevcDecodeError::BadParams(why) => D3d12DecodeError::BadParams(why),
        VkHevcDecodeError::ParameterChange(why) => D3d12DecodeError::ParameterChange(why),
        other => D3d12DecodeError::Unsupported(other.to_string()),
    }
}

/// Applies `info` to `dpb` only once `build` succeeds for the slot the apply
/// lands on: the apply runs on a clone, `build` derives every argument from
/// that slot, and the clone replaces `dpb` only when the build closure
/// returns. A refused build (e.g. a slice-header RPS) therefore leaves the
/// POC table exactly as it was — no phantom entry for a picture that was
/// never submitted. Pure.
#[cfg(test)]
fn hevc_apply_committed<T>(
    dpb: &mut HevcPocDpb,
    info: &HevcPictureInfo,
    refs: &[PocRef],
    build: impl FnOnce(usize) -> Result<T>,
) -> Result<(usize, T)> {
    let mut pending = dpb.clone();
    let slot = pending.apply(info, refs).map_err(hevc_error)?;
    let built = build(slot)?;
    *dpb = pending;
    Ok((slot, built))
}

/// Maps the AV1 slot mirror's allocation failure onto this session's typed refusal:
/// an all-referenced pool is fatal (nothing was submitted, the pipeline falls back),
/// while a mirror parameter refusal keeps its own message. Pure.
#[cfg(windows)]
fn av1_error(error: VkAv1DecodeError) -> D3d12DecodeError {
    match error {
        VkAv1DecodeError::DpbExhausted => D3d12DecodeError::ReferenceEvicted,
        VkAv1DecodeError::MissingReference => D3d12DecodeError::MissingReference,
        VkAv1DecodeError::BadParams(why) => D3d12DecodeError::BadParams(why),
        VkAv1DecodeError::ParameterChange(why) => D3d12DecodeError::ParameterChange(why),
        other => D3d12DecodeError::Unsupported(other.to_string()),
    }
}

/// H.264 sessions decode into a distinct surface while the previous pictures
/// are still in use. The SPS reference limit excludes that current target.
#[cfg(any(windows, test))]
fn h264_open_params(params: &CodecParams) -> Result<(u32, u32, Dpb)> {
    if params.codec != Codec::H264 {
        return Err(D3d12DecodeError::BadParams(
            "only H.264 sessions open in Phase 3 (HEVC pic-params are absent from the windows crate; see module header)",
        ));
    }
    if params.chroma_format_idc != 1 || params.bit_depth_luma != 8 || params.bit_depth_chroma != 8 {
        return Err(D3d12DecodeError::BadParams(
            "only 8-bit 4:2:0 H.264 opens in Phase 3",
        ));
    }
    let h264 = params.h264.as_ref().ok_or(D3d12DecodeError::BadParams(
        "H.264 session parameters are missing",
    ))?;
    if !h264.frame_mbs_only_flag {
        return Err(D3d12DecodeError::BadParams(
            "field pictures are not supported in Phase 3 (DXVA field flags are not mirrored)",
        ));
    }
    if params.is_full_baseline() {
        return Err(D3d12DecodeError::BadParams(
            "of H.264 Baseline only the constrained subset opens",
        ));
    }
    Ok((
        params.coded_width,
        params.coded_height,
        Dpb::with_decode_slot(
            params.max_num_ref_frames,
            1u32 << (u32::from(h264.log2_max_frame_num_minus4) + 4),
        ),
    ))
}

/// Tracks one staging buffer's last signalled fence value, so reusing that
/// buffer (after the ring of three wraps) waits only its own previous submit
/// before overwriting it — the mapped upload buffer is read asynchronously by
/// the GPU until its fence completes. Pure, so the wait-or-not decision is
/// testable without a GPU; `None` until the buffer's first submit, when the
/// wait is zero-cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg(any(windows, test))]
struct SubmittedFence(Option<u64>);

#[cfg(any(windows, test))]
impl SubmittedFence {
    /// The fence value a reusing submit must wait first, or `None` if this
    /// buffer has never been submitted from.
    fn wait_target(self) -> Option<u64> {
        self.0
    }

    /// Records a just-signalled fence value as this buffer's outstanding submit.
    fn record(&mut self, value: u64) {
        self.0 = Some(value);
    }
}

/// Depth of the staging bitstream ring: how many decode submits may be in
/// flight (their buffers still being read by the GPU) before a submit must
/// bounded-wait the buffer it is about to reuse.
#[cfg(windows)]
const STAGING_RING_DEPTH: usize = 3;

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Queue {
    Decode,
    Copy,
}

/// Each queue alone signals its fence. A later decode can pass an unrelated
/// copy without signalling a texture ready to the presenter prematurely.
#[cfg(any(windows, test))]
#[derive(Default)]
struct QueueTail {
    submitted: u64,
    /// Highest dependency on the other fence already ordered on this queue.
    waited: u64,
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct Timeline {
    decode: QueueTail,
    copy: QueueTail,
    failed: Option<Queue>,
}

#[cfg(any(windows, test))]
impl Timeline {
    fn check(&self) -> Result<()> {
        if self.failed.is_some() {
            return Err(D3d12DecodeError::Windows(
                "previous queue signal failed".into(),
            ));
        }
        Ok(())
    }

    /// Completed signals already satisfy dependencies on the other queue.
    /// A poll can lag a queued wait, so never move the ordered value backwards.
    fn observe_completed(&mut self, decode: u64, copy: u64) {
        self.decode.waited = self.decode.waited.max(copy);
        self.copy.waited = self.copy.waited.max(decode);
    }

    fn submit(
        &mut self,
        queue: Queue,
        dependency: u64,
        wait: impl FnOnce(u64) -> Result<()>,
        execute_and_signal: impl FnOnce(u64) -> Result<()>,
    ) -> Result<u64> {
        self.check()?;
        let tail = match queue {
            Queue::Decode => &mut self.decode,
            Queue::Copy => &mut self.copy,
        };
        // D3D12 reserves UINT64_MAX for device removal.
        let value = tail
            .submitted
            .checked_add(1)
            .filter(|&value| value != u64::MAX)
            .ok_or(D3d12DecodeError::Overflow)?;
        if dependency > tail.waited {
            wait(dependency)?;
            tail.waited = dependency;
        }
        tail.submitted = value;
        // A failed signal after execution leaves this queue without a
        // completion marker. Only teardown may touch either queue again.
        self.failed = Some(queue);
        execute_and_signal(tail.submitted)?;
        self.failed = None;
        Ok(tail.submitted)
    }
}

/// A copy reads its DPB slot in COPY_SOURCE. Even read-only decode
/// references transition from COMMON and must be ordered after that copy.
/// Reference-only shadows never appear in the displayable barrier list.
#[cfg(any(windows, test))]
fn copy_dependency(last_copy: &[u64], output: usize, displayable_refs: &[usize]) -> u64 {
    displayable_refs
        .iter()
        .fold(last_copy[output], |latest, &slot| {
            latest.max(last_copy[slot])
        })
}

#[cfg(any(windows, test))]
fn completed_value(value: u64) -> Result<u64> {
    if value == u64::MAX {
        return Err(D3d12DecodeError::Windows("decode device removed".into()));
    }
    Ok(value)
}

/// Count each acknowledged picture once, at its final signal. A completed
/// hidden decode cannot advance past a visible picture whose copy is pending.
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
struct PictureTracker {
    confirmed: u64,
    outstanding: VecDeque<(Queue, u64)>,
}

#[cfg(any(windows, test))]
impl PictureTracker {
    fn record(&mut self, queue: Queue, value: u64) {
        self.outstanding.push_back((queue, value));
    }

    fn poll_completed(&mut self, decode: u64, copy: u64) -> u64 {
        while let Some(&(queue, value)) = self.outstanding.front() {
            let completed = match queue {
                Queue::Decode => decode,
                Queue::Copy => copy,
            };
            if value > completed {
                break;
            }
            self.outstanding.pop_front();
            self.confirmed += 1;
        }
        self.confirmed
    }
}

/// Output capacity before the pacer requests extra leases. NV12 sessions allocate
/// this many only if the presenter actually holds enough pictures.
#[cfg(any(windows, test))]
fn transient_output_count(dpb_slots: usize) -> usize {
    dpb_slots + 2
}

/// The most transient outputs a session makes, as many as the D3D11VA bridge's shared
/// textures. The presenter caches this many opened ones.
#[cfg(any(windows, test))]
pub(crate) const MAX_TRANSIENT_OUTPUTS: usize = crate::media::MAX_RING_TEXTURES;

/// How far the transient ring may grow for `waiting` pictures waiting to be shown
/// (`pipeline::pool_waiting`), plus the ones held beyond them and the one being decoded. Pacing
/// by the PC's frame times holds every picture for up to 50 ms, more than the ring starts with
/// at 60 FPS and up. Pure.
#[cfg(any(windows, test))]
fn transient_output_limit(dpb_slots: usize, waiting: usize) -> usize {
    waiting
        .saturating_add(crate::media::HELD_BEYOND_WAITING + 1)
        .min(MAX_TRANSIENT_OUTPUTS)
        .max(transient_output_count(dpb_slots))
}

/// Deferred outputs below the original pool size are mandatory. Their allocation
/// errors still select the fallback decoder. Only extra pacer capacity is optional.
#[cfg(any(windows, test))]
fn output_growth_failed(
    limit: &mut usize,
    count: usize,
    dpb_slots: usize,
    error: D3d12DecodeError,
) -> Result<()> {
    if count < transient_output_count(dpb_slots) {
        return Err(error);
    }
    eprintln!(
        "nightjar: native D3D12VA keeps {count} output pictures, no more could be made: {error}"
    );
    *limit = count;
    Ok(())
}

/// First unleased transient-ring entry at or after `next` (lease counters live beside the
/// DPB resources in `counters[base..base + count]`), or `None` when every transient is
/// leased — the `PipelineFull` decision, made before any DPB state is touched. Pure
/// apart from the counters themselves.
#[cfg(any(windows, test))]
fn pick_transient_from(
    counters: &[Arc<AtomicUsize>],
    base: usize,
    count: usize,
    next: usize,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    (0..count).find_map(|step| {
        let index = base + (next + step) % count;
        (counters[index].load(Ordering::Acquire) == 0).then_some(index)
    })
}
/// Inserts `info` through the DPB's protected allocation, mapping its
/// no-safe-victim outcome to this session's fatal reference-eviction refusal:
/// `Dpb::apply_picture` protects every slot in `info`'s spec default lists,
/// every long-term slot and every MMCO-named slot, evicts transient-first, and
/// returns `DpbError::Exhausted` without mutating the DPB when no safe victim
/// exists. Exhausted surfaces as [`D3d12DecodeError::ReferenceEvicted`] (fatal:
/// the pipeline falls back visibly, and nothing is submitted); any other DPB
/// error keeps its `Dpb` variant. Pure bookkeeping, no GPU work.
#[cfg(any(windows, test))]
fn apply_picture_guarded(dpb: &mut Dpb, info: &PictureInfo) -> Result<usize> {
    dpb.apply_picture(info).map_err(|error| {
        if error == DpbError::Exhausted {
            D3d12DecodeError::ReferenceEvicted
        } else {
            D3d12DecodeError::from(error)
        }
    })
}

/// DXVA binds every live short- and long-term slot, even if a slice
/// modification selects a reference outside the signalled active counts.
/// The untruncated initial list 0 already contains each slot exactly once.
#[cfg(any(windows, test))]
fn h264_references(dpb: &Dpb, info: &PictureInfo) -> RefList {
    if info.is_idr {
        RefList::new()
    } else {
        dpb.initial_list(info, false)
    }
}

/// Sliding-window and MMCO marking retire references for the *next* picture.
/// Capture the surfaces needed by this decode first, including its barriers.
#[cfg(any(windows, test))]
fn reserve_h264_picture(dpb: &mut Dpb, info: &PictureInfo) -> Result<(usize, RefList)> {
    let references = h264_references(dpb, info);
    // The allocator uses empty and transient slots first. If none remain,
    // even an unlisted reference could be selected by a slice modification.
    if references.len() == dpb.capacity() {
        return Err(D3d12DecodeError::ReferenceEvicted);
    }
    let slot = apply_picture_guarded(dpb, info)?;
    Ok((slot, references))
}

/// The `ReferenceFrames` texture array is indexed by DPB slot: entry `i` is slot
/// `i`'s resource and `NumTexture2Ds` is the DPB capacity, because the DXVA
/// `CurrPic`/`RefFrameList` indices the driver dereferences are slot numbers
/// (including the current picture at its own slot). Pure.
#[cfg(any(windows, test))]
fn reference_texture_slots(capacity: usize) -> std::ops::Range<usize> {
    0..capacity
}

/// Each D3D11 read signals a new value on the transient's own fence. The
/// presenter can read a lease again after a texture reset. A dropped lease
/// with no reads leaves a zero target. A failed Signal leaves a read with no
/// completion marker, so neither reuse nor a GPU wait is safe.
#[cfg(any(windows, test))]
#[derive(Default)]
struct PresenterSignal {
    target: AtomicU64,
    sequence: AtomicU64,
}

#[cfg(any(windows, test))]
impl PresenterSignal {
    fn wait_target(&self) -> Result<Option<u64>> {
        match self.target.load(Ordering::Acquire) {
            0 => Ok(None),
            u64::MAX => Err(D3d12DecodeError::Windows(
                "D3D11 presenter signal failed after reading the transient".into(),
            )),
            value => Ok(Some(value)),
        }
    }

    /// One presenter owns the lease until every read and its signal have
    /// been queued. Reusing the slot clears the target but never its sequence.
    fn reserve_read(&self) -> Result<u64> {
        self.wait_target()?;
        let value = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        self.record(value);
        if value == u64::MAX {
            return Err(D3d12DecodeError::Overflow);
        }
        Ok(value)
    }

    fn record(&self, value: u64) {
        self.target.store(value, Ordering::Release);
    }
}

/// Bitstream upload-buffer capacity; one access unit's packed slices must fit.
#[cfg(windows)]
const BITSTREAM_CAPACITY: u64 = 16 << 20;
/// Bounded fence wait for [`Session::wait`] (mirrors `vk_decode`'s gate).
#[cfg(any(windows, test))]
const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(windows)]
mod session_impl {
    use super::*;
    use std::cell::Cell;
    use std::ptr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D11::ID3D11Device;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_FORMAT_UNKNOWN, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
    use windows::Win32::Media::MediaFoundation as mf;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::core::{IUnknown, Interface};

    use crate::media::{Finish, Finished};

    static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

    struct CachedFenceEvent(Cell<HANDLE>);

    impl CachedFenceEvent {
        const fn empty() -> Self {
            Self(Cell::new(HANDLE(std::ptr::null_mut())))
        }

        fn take(&self) -> Option<HANDLE> {
            let h = self.0.replace(HANDLE(std::ptr::null_mut()));
            (!h.is_invalid() && !h.0.is_null()).then_some(h)
        }

        fn put(&self, h: HANDLE) {
            let old = self.0.replace(h);
            if !old.is_invalid() && !old.0.is_null() {
                // SAFETY: Owned auto-reset event created by `CreateEventW`.
                let _ = unsafe { CloseHandle(old) };
            }
        }
    }

    impl Drop for CachedFenceEvent {
        fn drop(&mut self) {
            let h = self.0.get();
            if !h.is_invalid() && !h.0.is_null() {
                // SAFETY: Owned auto-reset event created by `CreateEventW` on this thread.
                let _ = unsafe { CloseHandle(h) };
            }
        }
    }

    thread_local! {
        static D3D12_FENCE_EVENT: CachedFenceEvent = const { CachedFenceEvent::empty() };
    }

    fn win<T>(result: windows_core::Result<T>, what: &str) -> Result<T> {
        result.map_err(|e| D3d12DecodeError::Windows(format!("{what}: {e}")))
    }

    /// What `CheckFeatureSupport(D3D12_FEATURE_VIDEO_DECODE_SUPPORT)` answered for one
    /// configuration — logged verbatim by callers rather than guessed from.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Probe {
        pub support_flags: mf::D3D12_VIDEO_DECODE_SUPPORT_FLAGS,
        pub configuration_flags: mf::D3D12_VIDEO_DECODE_CONFIGURATION_FLAGS,
        pub decode_tier: mf::D3D12_VIDEO_DECODE_TIER,
    }

    impl Probe {
        /// Whether the configuration is supported at all.
        pub fn is_supported(&self) -> bool {
            self.support_flags
                .contains(mf::D3D12_VIDEO_DECODE_SUPPORT_FLAG_SUPPORTED)
        }
    }

    /// Probes one decode configuration on `video_device` (the `ID3D12VideoDevice` QI'd from the
    /// session device). Returns the verbatim caps; support itself is the caller's check.
    pub fn probe_support(
        video_device: &mf::ID3D12VideoDevice,
        configuration: &mf::D3D12_VIDEO_DECODE_CONFIGURATION,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> Result<Probe> {
        let mut support = mf::D3D12_FEATURE_DATA_VIDEO_DECODE_SUPPORT {
            NodeIndex: 0,
            Configuration: *configuration,
            Width: width,
            Height: height,
            DecodeFormat: format,
            FrameRate: DXGI_RATIONAL {
                Numerator: 0,
                Denominator: 1,
            },
            BitRate: 0,
            SupportFlags: mf::D3D12_VIDEO_DECODE_SUPPORT_FLAG_NONE,
            ConfigurationFlags: mf::D3D12_VIDEO_DECODE_CONFIGURATION_FLAG_NONE,
            DecodeTier: mf::D3D12_VIDEO_DECODE_TIER_NOT_SUPPORTED,
        };
        win(
            unsafe {
                video_device.CheckFeatureSupport(
                    mf::D3D12_FEATURE_VIDEO_DECODE_SUPPORT,
                    ptr::addr_of_mut!(support).cast::<std::ffi::c_void>(),
                    std::mem::size_of::<mf::D3D12_FEATURE_DATA_VIDEO_DECODE_SUPPORT>() as u32,
                )
            },
            "CheckFeatureSupport(VIDEO_DECODE_SUPPORT)",
        )?;
        Ok(Probe {
            support_flags: support.SupportFlags,
            configuration_flags: support.ConfigurationFlags,
            decode_tier: support.DecodeTier,
        })
    }

    /// A presenter's lease on one decoded output resource: while any lease of a transient
    /// is alive the transient ring never reuses it. `fence_value` is the session fence value
    /// the transient-copy submit signalled — pixels in the transient are final at that
    /// value. The GPU orders the copy after decode. The lease never aliases a DPB
    /// slot, so eviction/reuse of the slot
    /// the picture decoded into cannot overwrite a shown picture.
    pub struct OutputLease {
        #[cfg(test)]
        source_index: usize,
        session_id: u64,
        session_alive: std::sync::Weak<()>,
        resource: ID3D12Resource,
        device: ID3D12Device,
        fence: ID3D12Fence,
        counters: Arc<AtomicUsize>,
        fence_value: u64,
        /// Per-transient fence the presenter signals after its D3D11 copy out of
        /// this lease's resource; the session waits it before reusing the
        /// transient (see the module header's presenter bridge).
        presenter_fence: ID3D12Fence,
        presenter_signal: Arc<PresenterSignal>,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    }

    struct FenceFinish {
        fence: ID3D12Fence,
        value: u64,
    }

    impl Finish for FenceFinish {
        fn wait(&self, limit: std::time::Duration) -> Finished {
            match Session::wait_for(&self.fence, self.value, limit) {
                Ok(()) => Finished::Yes,
                Err(D3d12DecodeError::Timeout) => Finished::NotYet,
                Err(_) => Finished::Unknown,
            }
        }
    }

    impl OutputLease {
        /// Monotonic identifier of the [`Session`] that created this lease.
        pub fn session_id(&self) -> u64 {
            self.session_id
        }

        /// Weak marker cleared when the creating [`Session`] drops.
        pub fn session_weak(&self) -> &std::sync::Weak<()> {
            &self.session_alive
        }

        /// The session fence value signalling this picture's decode.
        pub fn fence_value(&self) -> u64 {
            self.fence_value
        }

        /// When the chip has finished this picture and its copy. It keeps the session's fence, not
        /// the resource.
        pub fn finish(&self) -> Box<dyn Finish> {
            Box::new(FenceFinish {
                fence: self.fence.clone(),
                value: self.fence_value,
            })
        }

        /// The coded extent of the leased resource (the pool texture's size).
        pub fn width(&self) -> u32 {
            self.width
        }

        /// The coded height of the leased resource.
        pub fn height(&self) -> u32 {
            self.height
        }

        /// The leased resource's format (NV12 for the 8-bit sessions this phase opens).
        pub fn format(&self) -> DXGI_FORMAT {
            self.format
        }

        /// Waits (bounded, [`WAIT`]) until the session fence reaches this lease's value: the
        /// caller's ordering point before it opens the shared handle on another device (the
        /// presenter), mirroring [`Session::wait`] for a lease that outlives the session call.
        pub fn wait(&self) -> Result<()> {
            Session::wait_fence(&self.fence, self.fence_value)
        }

        /// The decoded picture's transient resource (NV12/P010, coded extent), copied from
        /// the DPB slot after decode. Its state after the copy submit is `COMMON` — the
        /// state the pre-transient-copy design left transient outputs in, unchanged for the
        /// presenter's shared-handle open.
        pub fn resource(&self) -> &ID3D12Resource {
            &self.resource
        }

        /// Reserve a distinct signal even for a second upload of this picture.
        pub(crate) fn reserve_presenter_read(&self) -> Result<u64> {
            self.presenter_signal.reserve_read()
        }

        fn export_fence(&self, fence: &ID3D12Fence, what: &str) -> Result<HANDLE> {
            // GENERIC_ALL: the presenter needs signal/wait access to the shared fence.
            const GENERIC_ALL: u32 = 0x1000_0000;
            win(
                unsafe {
                    self.device.CreateSharedHandle(
                        fence,
                        None,
                        GENERIC_ALL,
                        windows_core::PCWSTR::null(),
                    )
                },
                what,
            )
        }

        /// An NT handle for the session fence (created `D3D12_FENCE_FLAG_SHARED`),
        /// for the presenter to open as an `ID3D11Fence` and wait
        /// (`ID3D11DeviceContext4::Wait`) before copying. Caller owns the handle.
        pub fn shared_fence_handle(&self) -> Result<HANDLE> {
            self.export_fence(&self.fence, "CreateSharedHandle(session fence)")
        }

        /// An NT handle for this lease's per-transient presenter fence, for the
        /// presenter to open as an `ID3D11Fence` and signal after its copy.
        /// Caller owns the handle.
        pub fn presenter_fence_shared_handle(&self) -> Result<HANDLE> {
            self.export_fence(&self.presenter_fence, "CreateSharedHandle(presenter fence)")
        }

        /// A queued read may still own the transient even though Signal failed.
        pub(crate) fn mark_presenter_signal_failed(&self) {
            self.presenter_signal.record(u64::MAX);
        }

        /// An NT handle for the resource (pool resources are `D3D12_HEAP_FLAG_SHARED`), for the
        /// future presenter bridge: open it as an `ID3D11Texture2D` on the presenter device
        /// (same adapter). The handle stays owned by the caller.
        pub fn shared_handle(&self) -> Result<HANDLE> {
            output_handle(&self.device, &self.resource)
        }
    }

    fn output_handle(device: &ID3D12Device, resource: &ID3D12Resource) -> Result<HANDLE> {
        // GENERIC_ALL: the presenter needs read/sample access to the shared texture.
        const GENERIC_ALL: u32 = 0x1000_0000;
        win(
            // SAFETY: the session owns the resource and its creating device through this call.
            unsafe {
                device.CreateSharedHandle(resource, None, GENERIC_ALL, windows_core::PCWSTR::null())
            },
            "CreateSharedHandle(output resource)",
        )
    }

    impl Drop for OutputLease {
        fn drop(&mut self) {
            self.counters.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Tracked D3D12 state of one pool resource. Every pool resource rests in `Common`
    /// between submits (the FFmpeg `d3d12va` invariant: its frame textures are created in
    /// COMMON and every video barrier is swapped back to COMMON within the same decode
    /// list), so the `Decode*` states appear only in barriers recorded on the video-decode
    /// list around `DecodeFrame`, and the direct copy list names only `Common`/`Copy*`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ResourceState {
        DecodeWrite,
        DecodeRead,
        Common,
        CopySource,
        CopyDest,
    }

    impl ResourceState {
        fn d3d12(self) -> D3D12_RESOURCE_STATES {
            match self {
                Self::DecodeWrite => D3D12_RESOURCE_STATE_VIDEO_DECODE_WRITE,
                Self::DecodeRead => D3D12_RESOURCE_STATE_VIDEO_DECODE_READ,
                Self::Common => D3D12_RESOURCE_STATE_COMMON,
                Self::CopySource => D3D12_RESOURCE_STATE_COPY_SOURCE,
                Self::CopyDest => D3D12_RESOURCE_STATE_COPY_DEST,
            }
        }
    }

    /// Pre-copy transitions on the DIRECT copy list, `(before, after)` for the DPB-slot
    /// source then the transient destination; the post-copy barriers swap each pair. A
    /// direct list may name only the COMMON/COPY_* layouts: `VIDEO_DECODE_READ`/`WRITE`
    /// are video-decode-list layouts (DirectX-Specs enhanced-barriers table), and
    /// recording `DecodeRead -> CopySource` there deferred-validated to
    /// `copy command list Close: E_INVALIDARG` on every laptop D3D12 gate (2026-12-11).
    const COPY_PRE_TRANSITIONS: [(ResourceState, ResourceState); 2] = [
        (ResourceState::Common, ResourceState::CopySource),
        (ResourceState::Common, ResourceState::CopyDest),
    ];

    /// The codec-specific state one open session carries: the H.264 DPB (plus the
    /// bottom-field POC map `RefFrame` lacks), the HEVC POC DPB, and the open-time
    /// parameter-set identity. A session opens for exactly one codec; a decode call of
    /// another shape refuses instead of dispatching into the wrong DPB.
    enum SessionState {
        H264 {
            /// Open-time sizing identity; any later mismatch is refused (see
            /// [`SessionSizing`]).
            sizing: SessionSizing,
            // Only H.264 needs this inline slot table. Allocate it once at open
            // so the HEVC and AV1 session states do not carry its full size.
            dpb: Box<Dpb>,
            /// Per-slot bottom-field POC recorded at `apply_picture` time (`RefFrame`
            /// carries only the top POC; `dpb.rs` is owned elsewhere, so the map lives
            /// here, indexed by slot and overwritten on slot reuse).
            bottom_poc_by_slot: smallvec::SmallVec<[Option<i32>; 17]>,
            /// Set by a `PipelineFull` drop (the dropped AU may be a reference the
            /// DPB never saw); cleared by the next IDR. See [`poisoned_blocks`].
            poisoned: bool,
        },
        Hevc {
            /// Open-time parameter sets. A same-id redefinition is refused.
            params: HevcParams,
            dpb: HevcPocDpb,
            /// See the H.264 variant: dropped references poison the session until an
            /// IDR clears the DPB.
            poisoned: bool,
        },
        Av1 {
            /// Open-time sequence header. Any sequence change is refused.
            params: Box<Av1SeqParams>,
            /// AV1 slot (0..8) to DPB-image mapping, refreshed after each submit.
            mirror: Av1SlotMirror,
            /// Coded extent of each DPB image (the `frame_refs[i]` width/height).
            ref_sizes: Vec<(u32, u32)>,
            /// See the H.264 variant: a dropped key frame poisons the session until
            /// the next key frame refreshes every reference slot.
            poisoned: bool,
        },
    }

    impl SessionState {
        /// DPB slot count the pool's surface indices address.
        fn capacity(&self) -> usize {
            match self {
                Self::H264 { dpb, .. } => dpb.capacity(),
                Self::Hevc { dpb, .. } => dpb.capacity(),
                Self::Av1 { mirror, .. } => mirror.capacity(),
            }
        }

        /// Whether a dropped access unit poisoned the session (see
        /// [`poisoned_blocks`]).
        fn poisoned(&self) -> bool {
            match self {
                Self::H264 { poisoned, .. }
                | Self::Hevc { poisoned, .. }
                | Self::Av1 { poisoned, .. } => *poisoned,
            }
        }

        fn set_poisoned(&mut self, value: bool) {
            match self {
                Self::H264 { poisoned, .. }
                | Self::Hevc { poisoned, .. }
                | Self::Av1 { poisoned, .. } => *poisoned = value,
            }
        }
    }

    /// A typed stack argument borrowed until DecodeFrame records its bytes.
    /// The matrices stay picture-specific, including same-sized PPS updates.
    enum PicParamsArg<'a> {
        H264(&'a mut PicParamsH264),
        Hevc(&'a mut PicParamsHevc),
        HevcRangeExt(&'a mut PicParamsHevcRangeExt),
        Av1(&'a mut PicParamsAv1),
    }

    impl PicParamsArg<'_> {
        fn as_argument(&mut self) -> (*mut std::ffi::c_void, u32) {
            match self {
                Self::H264(params) => frame_argument(*params),
                Self::Hevc(params) => frame_argument(*params),
                Self::HevcRangeExt(params) => frame_argument(*params),
                Self::Av1(params) => frame_argument(*params),
            }
        }
    }

    enum AuxArg<'a> {
        H264(&'a mut QmatrixH264),
        Hevc(&'a mut QmatrixHevc),
    }

    impl AuxArg<'_> {
        fn as_argument(&mut self) -> (*mut std::ffi::c_void, u32) {
            match self {
                Self::H264(matrix) => frame_argument(*matrix),
                Self::Hevc(matrix) => frame_argument(*matrix),
            }
        }
    }

    fn frame_argument<T>(value: &mut T) -> (*mut std::ffi::c_void, u32) {
        (ptr::from_mut(value).cast(), std::mem::size_of::<T>() as u32)
    }

    /// The typed control array lives in SubmitScratch until recording completes.
    fn control_argument<T>(entries: &mut [T]) -> (*mut std::ffi::c_void, u32) {
        (
            entries.as_mut_ptr().cast(),
            std::mem::size_of_val(entries) as u32,
        )
    }

    enum BitstreamSource<'a> {
        H264 {
            au: &'a [u8],
            info: &'a PictureInfo,
        },
        Hevc {
            au: &'a [u8],
            info: &'a HevcPictureInfo,
        },
        Av1 {
            au: &'a [u8],
            info: &'a Av1PictureInfo,
        },
    }

    impl BitstreamSource<'_> {
        fn write_into(&self, dst: &mut [u8]) -> usize {
            match self {
                Self::H264 { au, info } => write_h264_slices_into(au, info, dst),
                Self::Hevc { au, info } => write_hevc_slices_into(au, info, dst),
                Self::Av1 { au, info } => write_av1_tiles_into(au, info, dst),
            }
        }
    }

    struct DecodeCommandPair {
        allocator: ID3D12CommandAllocator,
        typed: mf::ID3D12VideoDecodeCommandList,
        base: ID3D12CommandList,
    }

    struct CopyCommandPair {
        allocator: ID3D12CommandAllocator,
        typed: ID3D12GraphicsCommandList,
        base: ID3D12CommandList,
    }

    enum CommandKind {
        Decode(DecodeCommandPair),
        Copy(CopyCommandPair),
    }

    impl CommandKind {
        fn base(&self) -> &ID3D12CommandList {
            match self {
                Self::Decode(pair) => &pair.base,
                Self::Copy(pair) => &pair.base,
            }
        }
    }

    struct InFlightCommand {
        kind: CommandKind,
        fence_value: u64,
    }

    /// Reusable per-session scratch vectors for the decode submit and transient copy: barrier
    /// batches, transition bookkeeping and slot-indexed reference-frame arguments.
    /// The latter are immutable for this session, including reference-only shadows.
    struct SubmitScratch {
        // Only the active codec's vector ever allocates.
        h264_slices: Vec<SliceH264Short>,
        hevc_slices: Vec<SliceHevcShort>,
        av1_tiles: Vec<DxvaTileAv1>,
        ref_resources: Vec<Option<ID3D12Resource>>,
        ref_subresources: Vec<u32>,
        ref_heaps: Vec<Option<mf::ID3D12VideoDecoderHeap>>,
        barriers: Vec<D3D12_RESOURCE_BARRIER>,
        transitioned: Vec<usize>,
    }

    impl SubmitScratch {
        fn new(
            capacity: usize,
            resources: &[ID3D12Resource],
            shadows: &[Option<ID3D12Resource>],
            heap: &mf::ID3D12VideoDecoderHeap,
        ) -> Self {
            // DXVA indices address the entire DPB by slot, including CurrPic.
            // Retain these COM references once, until session teardown.
            let (ref_resources, ref_heaps) = if shadows.is_empty() {
                let textures = reference_texture_slots(capacity)
                    .map(|slot| Some(resources[slot].clone()))
                    .collect();
                (textures, vec![Some(heap.clone()); capacity])
            } else {
                (shadows.to_vec(), Vec::new())
            };
            Self {
                h264_slices: Vec::new(),
                hevc_slices: Vec::new(),
                av1_tiles: Vec::new(),
                ref_resources,
                ref_subresources: vec![0; capacity],
                ref_heaps,
                barriers: Vec::with_capacity(capacity * 2 + 4),
                transitioned: Vec::with_capacity(capacity),
            }
        }
    }

    /// One prepared picture waiting for the shared submit tail: bitstream source and
    /// frame arguments (alive until every argument has been copied into the command
    /// recording), the DPB slot it decodes into, the reference slots its decode reads,
    /// and the transient it is copied to (`None` for a decoded-but-not-for-output
    /// HEVC reference picture, which is submitted but never leased).
    struct PreparedPicture<'a> {
        source: BitstreamSource<'a>,
        unpadded: usize,
        padded: usize,
        pic_params: PicParamsArg<'a>,
        aux: Option<AuxArg<'a>>,
        output_index: usize,
        reference_slots: &'a [usize],
        transient_index: Option<usize>,
    }

    /// One staging bitstream buffer of the async ring: the upload-heap
    /// resource the GPU reads while its decode runs, its mapped pointer, and
    /// the fence value of the last submit that used it (the reuse wait).
    struct StagingBuffer {
        resource: ID3D12Resource,
        mapped: *mut u8,
        submitted: SubmittedFence,
    }

    /// One in-order D3D12VA session per stream. The decode and DIRECT
    /// queues each signal their own fence. A three-buffer staging ring and
    /// a bounded set of transient textures back the submissions.
    ///
    /// Discard the session on a device error or timeout. A decode may already
    /// have overwritten its physical slot when the following copy fails,
    /// before the new logical reference map is committed.
    pub struct Session {
        #[allow(dead_code, reason = "kept alive for COM decoder/heap lifetime")]
        video_device: mf::ID3D12VideoDevice,
        device: ID3D12Device,
        /// The presenter's device, once it refused an output made on D3D12: every output is made there then.
        transient_d3d11: Option<ID3D11Device>,
        queue: ID3D12CommandQueue,
        copy_queue: ID3D12CommandQueue,
        decoder: mf::ID3D12VideoDecoder,
        decoder_heap: mf::ID3D12VideoDecoderHeap,
        // Only DIRECT signals the shared fence exported to the presenter.
        fence: ID3D12Fence,
        decode_fence: ID3D12Fence,
        last_copy: Vec<u64>,
        timeline: Timeline,
        /// Confirmed-decode accounting for async submits (see `PictureTracker`).
        tracker: PictureTracker,
        feedback: u32,
        /// Codec-specific DPB + open-time parameter identity (see [`SessionState`]).
        state: SessionState,
        /// DPB slot resources first (`state.capacity()`), then the transient ring
        /// (`transient_count` entries, growing on demand up to `transient_limit`).
        resources: Vec<ID3D12Resource>,
        /// Whether the probed configuration requires reference-only allocations
        /// (flag `0x4`): reference surfaces are the `ref_only` shadows below, never
        /// the decoder-heap slot resources.
        reference_only: bool,
        /// Reference-only shadow textures parallel to `resources[0..capacity()]`
        /// (entry `slot` is that slot's shadow), preallocated at open in
        /// reference-only mode and empty otherwise. Never copied from, sampled,
        /// shared or handed to a presenter: they exist only as decode reference
        /// input and as the conversion source for their slot.
        ref_only: Vec<Option<ID3D12Resource>>,
        counters: Vec<Arc<AtomicUsize>>,
        /// Per-transient presenter fences (shared), aligned to the transient ring:
        /// each counts its own D3D11 reads, including repeated uploads.
        presenter_fences: Vec<ID3D12Fence>,
        presenter_signals: Vec<Arc<PresenterSignal>>,
        transient_count: usize,
        /// What `transient_count` may grow to before a picture is dropped for want of an
        /// output ([`Session::keep_waiting`]).
        transient_limit: usize,
        next_transient: usize,
        /// The staging bitstream ring (`STAGING_RING_DEPTH` mapped upload
        /// buffers, round-robin): a buffer is overwritten only after its own
        /// submit's fence completed (bounded wait at reuse).
        bitstreams: Vec<StagingBuffer>,
        next_bitstream: usize,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        session_id: u64,
        alive: Arc<()>,
        /// Allocators/lists of submitted-but-not-yet-pruned pictures, retired by fence value.
        retired: Vec<InFlightCommand>,
        free_decode_cmds: Vec<DecodeCommandPair>,
        free_copy_cmds: Vec<CopyCommandPair>,
        /// Reusable per-picture barrier and decode-argument scratch.
        scratch: SubmitScratch,
    }

    // SAFETY: the mapped upload pointer is only dereferenced from `&mut self` submits.
    unsafe impl Send for Session {}

    fn texture_desc(width: u32, height: u32, format: DXGI_FORMAT) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: u64::from(width),
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
        }
    }

    fn default_heap() -> D3D12_HEAP_PROPERTIES {
        D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
            MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
            CreationNodeMask: 0,
            VisibleNodeMask: 0,
        }
    }

    /// One transient output, resting in COMMON and shared so its lease can export a handle.
    fn transient_texture(
        device: &ID3D12Device,
        transient_d3d11: Option<&ID3D11Device>,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> Result<ID3D12Resource> {
        // Create the share on D3D11, then import it into the copy queue device.
        // Some drivers reject the reverse direction despite advertising sharing support.
        if let Some(d3d11) = transient_d3d11 {
            return transient_texture_from_d3d11(device, d3d11, width, height, format);
        }
        let mut resource: Option<ID3D12Resource> = None;
        win(
            unsafe {
                device.CreateCommittedResource(
                    &default_heap(),
                    D3D12_HEAP_FLAG_SHARED,
                    &texture_desc(width, height, format),
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut resource,
                )
            },
            "CreateCommittedResource(transient texture)",
        )?;
        resource.ok_or_else(|| {
            D3d12DecodeError::Windows("transient texture creation returned no resource".into())
        })
    }

    #[cfg(test)]
    fn transient_d3d11_device(device: &ID3D12Device) -> Result<ID3D11Device> {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};

        // SAFETY: the adapter stays alive through device creation and the output is local.
        unsafe {
            let factory: IDXGIFactory4 = win(CreateDXGIFactory1(), "CreateDXGIFactory1")?;
            let adapter: IDXGIAdapter = win(
                factory.EnumAdapterByLuid(device.GetAdapterLuid()),
                "EnumAdapterByLuid",
            )?;
            let mut d3d11 = None;
            win(
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_FLAG(0),
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d11),
                    None,
                    None,
                ),
                "D3D11CreateDevice(shared transient)",
            )?;
            d3d11.ok_or_else(|| {
                D3d12DecodeError::Windows("D3D11CreateDevice returned no device".into())
            })
        }
    }

    /// Create a shared output on the session's D3D11 device and open it on D3D12.
    fn transient_texture_from_d3d11(
        device: &ID3D12Device,
        d3d11: &ID3D11Device,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> Result<ID3D12Resource> {
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::{
            DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIResource1,
        };
        // SAFETY: descriptors are local and the shared handle is closed after opening.
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: 0,
                CPUAccessFlags: 0,
                MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE | D3D11_RESOURCE_MISC_SHARED).0
                    as u32,
            };
            let mut texture = None;
            win(
                d3d11.CreateTexture2D(&desc, None, Some(&mut texture)),
                "CreateTexture2D(shared transient)",
            )?;
            let texture = texture.ok_or_else(|| {
                D3d12DecodeError::Windows("CreateTexture2D returned no texture".into())
            })?;
            let dxgi: IDXGIResource1 = win(texture.cast(), "shared texture QI")?;
            let handle = win(
                dxgi.CreateSharedHandle(
                    None,
                    (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0,
                    windows_core::PCWSTR::null(),
                ),
                "CreateSharedHandle(D3D11 transient)",
            )?;
            let mut resource = None;
            let opened = device.OpenSharedHandle(handle, &mut resource);
            let _ = CloseHandle(handle);
            win(opened, "OpenSharedHandle(D3D11 transient)")?;
            resource.ok_or_else(|| {
                D3d12DecodeError::Windows("OpenSharedHandle returned no resource".into())
            })
        }
    }

    /// A D3D12 device on adapter 0: the ignored GPU gates' and measurements' open path.
    fn adapter_zero_device() -> Result<ID3D12Device> {
        let factory: IDXGIFactory1 = win(unsafe { CreateDXGIFactory1() }, "CreateDXGIFactory1")?;
        let adapter: IDXGIAdapter1 = win(unsafe { factory.EnumAdapters1(0) }, "EnumAdapters1(0)")?;
        let adapter_unknown: IUnknown = win(adapter.cast(), "adapter QI to IUnknown")?;
        let mut device: Option<ID3D12Device> = None;
        win(
            unsafe { D3D12CreateDevice(&adapter_unknown, D3D_FEATURE_LEVEL_11_0, &mut device) },
            "D3D12CreateDevice(adapter 0)",
        )?;
        device
            .ok_or_else(|| D3d12DecodeError::Windows("D3D12CreateDevice returned no device".into()))
    }

    /// What a codec-specific open hands the shared device/queue/pool setup: the coded
    /// extent, the surface format and decode profile, the DPB slot count its indices
    /// address, and the codec state (DPB, POC table or slot mirror) the session keeps.
    struct OpenPlan {
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        profile: windows_core::GUID,
        capacity: usize,
        state: SessionState,
        label: &'static str,
    }

    /// The HEVC open checks: 4:2:0 frame pictures at 8 bits (NV12) or 10 bits
    /// (Main10/P010), and packed 4:4:4 (`chroma_format_idc == 3`; 2 is 4:2:2 and
    /// stays refused) at 8 bits (Main-444/AYUV) or 10 bits (Main10-444/Y410), this
    /// wave (12-bit and mismatched luma/chroma depths refuse visibly), a usable
    /// coded extent, and the SPS DPB bound — the highest sub-layer's
    /// `sps_max_dec_pic_buffering_minus1` plus one, which must fit the DXVA 16-slot
    /// surface-index range. The full `HevcParams` is kept in the state so a same-id SPS
    /// redefinition (size, bound, depth or chroma) refuses at decode instead of decoding
    /// into the open-time pools. `scaling_list_data` and tile data are expressed by the
    /// picture-parameter/qmatrix builders.
    fn hevc_capacity(params: &HevcParams) -> Result<usize> {
        if !matches!(params.chroma_format_idc, 1 | 3) || params.separate_colour_plane_flag {
            return Err(D3d12DecodeError::BadParams(
                "only 4:2:0 or packed 4:4:4 HEVC without separate colour planes opens \
                 in the D3D12VA session (mono, 4:2:2 and other chroma refuse here, \
                 never copied)",
            ));
        }
        if params.bit_depth_luma_minus8 != 0 && params.bit_depth_luma_minus8 != 2
            || params.bit_depth_chroma_minus8 != params.bit_depth_luma_minus8
        {
            return Err(D3d12DecodeError::BadParams(
                "only 8-bit (NV12) and 10-bit (Main10/P010) HEVC with equal luma/chroma \
                 depths open in this wave (12-bit HEVC refuses visibly, never \
                 downconverted)",
            ));
        }
        refuse_untold_hevc_tools(params)?;
        if params.coded_width == 0 || params.coded_height == 0 {
            return Err(D3d12DecodeError::BadParams("HEVC SPS coded size is zero"));
        }
        if let Some(vui) = params.vui.as_ref()
            && vui.field_seq_flag
        {
            return Err(D3d12DecodeError::BadParams(
                "HEVC field_seq_flag (field-coded) streams are not supported: DXVA \
                 decodes frame pictures only",
            ));
        }
        let capacity = usize::from(hevc_max_dec_pic_buffering_minus1(params)) + 1;
        if capacity == 0 || capacity > 16 {
            return Err(D3d12DecodeError::BadParams(
                "HEVC DPB need exceeds the DXVA 1..=16 slot range",
            ));
        }
        Ok(capacity)
    }

    fn check_import(
        presenter: &ID3D11Device,
        device: &ID3D12Device,
        resource: &ID3D12Resource,
    ) -> Result<bool> {
        use windows::Win32::Graphics::Direct3D11::{ID3D11Device1, ID3D11Texture2D};
        let opener: ID3D11Device1 = win(presenter.cast(), "presenter ID3D11Device1")?;
        let handle = output_handle(device, resource)?;
        // SAFETY: the session owns the resource. Close the NT handle on either outcome.
        let result = unsafe {
            let opened = opener.OpenSharedResource1::<ID3D11Texture2D>(handle);
            let _ = CloseHandle(handle);
            opened
        };
        match result {
            Err(e) if e.code() == windows::Win32::Foundation::E_INVALIDARG => Ok(false),
            other => win(other, "OpenSharedResource1(first NV12 output)").map(|_| true),
        }
    }

    fn command_queues(device: &ID3D12Device) -> Result<(ID3D12CommandQueue, ID3D12CommandQueue)> {
        // SAFETY: both descriptors are initialized and live through their calls.
        let queue: ID3D12CommandQueue = win(
            unsafe {
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_VIDEO_DECODE,
                    Priority: 0,
                    Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                    NodeMask: 0,
                })
            },
            "CreateCommandQueue(VIDEO_DECODE)",
        )?;
        // Keep DIRECT here. On the 780M a COPY queue lost NV12 chroma when
        // writing D3D11-created outputs, even with separate plane copies.
        // SAFETY: this direct queue supports copies, which video-decode lists cannot record.
        let copy_queue: ID3D12CommandQueue = win(
            unsafe {
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    Priority: 0,
                    Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                    NodeMask: 0,
                })
            },
            "CreateCommandQueue(DIRECT)",
        )?;
        Ok((queue, copy_queue))
    }

    /// Allocate the fixed-size staging ring while the stream connects. A partial
    /// allocation drops here and the normal session open can try again.
    fn upload_buffers(device: &ID3D12Device) -> Result<Vec<ID3D12Resource>> {
        let mut buffers = Vec::with_capacity(STAGING_RING_DEPTH);
        for _ in 0..STAGING_RING_DEPTH {
            let mut bitstream: Option<ID3D12Resource> = None;
            win(
                unsafe {
                    device.CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES {
                            Type: D3D12_HEAP_TYPE_UPLOAD,
                            ..default_heap()
                        },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Alignment: 0,
                            Width: BITSTREAM_CAPACITY,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            Format: DXGI_FORMAT_UNKNOWN,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            Flags: D3D12_RESOURCE_FLAG_NONE,
                        },
                        D3D12_RESOURCE_STATE_GENERIC_READ,
                        None,
                        &mut bitstream,
                    )
                },
                "CreateCommittedResource(bitstream buffer)",
            )?;
            let bitstream = bitstream.ok_or_else(|| {
                D3d12DecodeError::Windows("bitstream buffer creation returned no resource".into())
            })?;
            buffers.push(bitstream);
        }
        Ok(buffers)
    }

    /// Objects independent of the bitstream. Keep the queues bundled
    /// with their device so a rebuild cannot accidentally reuse the wrong adapter.
    pub struct SessionDevice {
        device: ID3D12Device,
        queues: Option<(ID3D12CommandQueue, ID3D12CommandQueue)>,
        uploads: Option<Vec<ID3D12Resource>>,
    }

    impl From<ID3D12Device> for SessionDevice {
        fn from(device: ID3D12Device) -> Self {
            Self {
                device,
                queues: None,
                uploads: None,
            }
        }
    }

    impl SessionDevice {
        /// A chip that decodes nothing may refuse the decode queue. The device is kept then, and
        /// opening the session says why.
        pub(crate) fn prepare(device: ID3D12Device) -> Self {
            let queues = command_queues(&device).ok();
            let uploads = queues.as_ref().and_then(|_| upload_buffers(&device).ok());
            Self {
                device,
                queues,
                uploads,
            }
        }

        /// Whether the driver was reset since: only a new device helps then.
        pub(crate) fn is_lost(&self) -> bool {
            // SAFETY: only asks the device for its state.
            unsafe { self.device.GetDeviceRemovedReason() }.is_err()
        }
    }

    impl Session {
        /// Lets the presenter open the first output before any picture is submitted or leased. Some drivers
        /// refuse an NV12 texture made on D3D12, whatever the codec; the outputs are made on D3D11 then.
        pub(crate) fn prepare_output(mut self, presenter: &ID3D11Device) -> Result<Self> {
            if self.format != DXGI_FORMAT_NV12 {
                return Ok(self);
            }
            let start = self.state.capacity();
            let outputs = &mut self.resources[start..];
            if check_import(presenter, &self.device, &outputs[0])? {
                return Ok(self);
            }
            eprintln!(
                "nightjar: NV12 import returned E_INVALIDARG, retrying with D3D11-created outputs"
            );
            for output in outputs.iter_mut() {
                *output = transient_texture_from_d3d11(
                    &self.device,
                    presenter,
                    self.width,
                    self.height,
                    self.format,
                )?;
            }
            if !check_import(presenter, &self.device, &outputs[0])? {
                return Err(D3d12DecodeError::Windows(
                    "D3D11-created NV12 output also refused (E_INVALIDARG)".into(),
                ));
            }
            self.transient_d3d11 = Some(presenter.clone());
            Ok(self)
        }

        /// Opens a session on a device this session creates on adapter 0 (the ignored-test and
        /// measurement path; a presenter-lent device goes through [`Session::open_on_device`]).
        pub fn open(params: &CodecParams) -> Result<Self> {
            Self::open_on_device(adapter_zero_device()?, params)
        }

        /// Adapter-0 HEVC open for the ignored GPU gate and measurements (a presenter
        /// goes through [`Session::open_on_device_hevc`]).
        pub fn open_hevc(params: &HevcParams) -> Result<Self> {
            Self::open_on_device_hevc(adapter_zero_device()?, params)
        }

        /// Opens an H.264 session on `device` (the presenter's adapter device: QI'd to
        /// `ID3D12VideoDevice`, probed, and given a video-decode queue/decoder/heap/pools).
        /// Refuses visibly when the configuration is unsupported.
        pub fn open_on_device(
            device: impl Into<SessionDevice>,
            params: &CodecParams,
        ) -> Result<Self> {
            let (width, height, dpb) = h264_open_params(params)?;
            let sizing = SessionSizing::from_params(params)?;
            let capacity = dpb.capacity();
            let state = SessionState::H264 {
                sizing,
                dpb: Box::new(dpb),
                bottom_poc_by_slot: smallvec::smallvec![None; capacity],
                poisoned: false,
            };
            let format =
                DXGI_FORMAT(
                    decode_output_format(params.codec, params.bit_depth_luma, false)? as i32,
                );
            let profile = decode_profile_guid(params.codec, params.bit_depth_luma, false).ok_or(
                D3d12DecodeError::BadParams("no D3D12 decode profile for these parameters"),
            )?;
            Self::open_with_plan(
                device.into(),
                OpenPlan {
                    width,
                    height,
                    format,
                    profile,
                    capacity,
                    state,
                    label: "H.264",
                },
            )
        }

        /// Opens an HEVC session on `device`: 8-bit Main (NV12) or 10-bit Main10
        /// (P010) at 4:2:0, and packed 4:4:4 as AYUV/Y410, this wave (the profile
        /// GUID and heap format come from the parsed depth and chroma), with the
        /// SPS DPB bound as the pool size and the parsed SPS/PPS kept as the
        /// session identity.
        pub fn open_on_device_hevc(
            device: impl Into<SessionDevice>,
            params: &HevcParams,
        ) -> Result<Self> {
            let capacity = hevc_capacity(params)?;
            let bit_depth = params
                .bit_depth_luma_minus8
                .checked_add(8)
                .ok_or(D3d12DecodeError::Overflow)?;
            let chroma444 = params.chroma_format_idc == 3;
            let format =
                DXGI_FORMAT(decode_output_format(Codec::Hevc, bit_depth, chroma444)? as i32);
            let profile = decode_profile_guid(Codec::Hevc, bit_depth, chroma444).ok_or(
                D3d12DecodeError::BadParams("no D3D12 decode profile for these HEVC parameters"),
            )?;
            Self::open_with_plan(
                device.into(),
                OpenPlan {
                    width: params.coded_width,
                    height: params.coded_height,
                    format,
                    profile,
                    capacity,
                    state: SessionState::Hevc {
                        params: params.clone(),
                        dpb: HevcPocDpb::new(capacity),
                        poisoned: false,
                    },
                    label: "HEVC",
                },
            )
        }

        /// Opens an adapter-0 AV1 session for the ignored GPU gate and measurements
        /// (a presenter goes through [`Session::open_on_device_av1`]).
        pub fn open_av1(params: &Av1SeqParams) -> Result<Self> {
            Self::open_on_device_av1(adapter_zero_device()?, params)
        }

        /// Opens an AV1 session on `device`: Profile 0 4:2:0 at 8 bits (NV12) or
        /// 10 bits (P010), and Profile 1 packed 4:4:4 as AYUV/Y410, this wave (the
        /// profile GUID and heap format come from the parsed depth and chroma),
        /// with the fixed 8-reference-plus-setup DPB and the sequence header kept
        /// as the session identity.
        pub fn open_on_device_av1(
            device: impl Into<SessionDevice>,
            params: &Av1SeqParams,
        ) -> Result<Self> {
            let capacity = av1_capacity(params)?;
            let chroma444 = params.seq_profile == 1
                && !params.chroma_subsampling_x
                && !params.chroma_subsampling_y;
            let format =
                DXGI_FORMAT(
                    decode_output_format(Codec::Av1, params.bit_depth as u8, chroma444)? as i32,
                );
            let profile = decode_profile_guid(Codec::Av1, params.bit_depth as u8, chroma444)
                .ok_or(D3d12DecodeError::BadParams(
                    "no D3D12 decode profile for these AV1 parameters",
                ))?;
            Self::open_with_plan(
                device.into(),
                OpenPlan {
                    width: params.max_frame_width,
                    height: params.max_frame_height,
                    format,
                    profile,
                    capacity,
                    state: SessionState::Av1 {
                        params: Box::new(params.clone()),
                        mirror: Av1SlotMirror::new(capacity),
                        ref_sizes: vec![(0, 0); capacity],
                        poisoned: false,
                    },
                    label: "AV1",
                },
            )
        }

        fn open_with_plan(prepared: SessionDevice, plan: OpenPlan) -> Result<Self> {
            let SessionDevice {
                device,
                queues,
                uploads,
            } = prepared;
            let OpenPlan {
                width,
                height,
                format,
                profile,
                capacity,
                state,
                label,
            } = plan;
            let configuration = mf::D3D12_VIDEO_DECODE_CONFIGURATION {
                DecodeProfile: profile,
                BitstreamEncryption: mf::D3D12_BITSTREAM_ENCRYPTION_TYPE_NONE,
                InterlaceType: mf::D3D12_VIDEO_FRAME_CODED_INTERLACE_TYPE_NONE,
            };
            let video_device: mf::ID3D12VideoDevice =
                win(device.cast(), "device QI to ID3D12VideoDevice")?;
            let probe = probe_support(&video_device, &configuration, width, height, format)?;
            if !probe.is_supported() {
                let mf::D3D12_VIDEO_DECODE_SUPPORT_FLAGS(flags) = probe.support_flags;
                let mf::D3D12_VIDEO_DECODE_TIER(tier) = probe.decode_tier;
                return unsupported(format!(
                    "D3D12VA {label} decode unsupported on this adapter (support_flags={flags:#x}, tier={tier}, configuration_flags={:?})",
                    probe.configuration_flags.0
                ));
            }
            // Gate the probed tier: a supported-but-tier-1 configuration is
            // refused visibly (sticky FFmpeg fallback in the pipeline), never
            // silently decoded against. The reference-only flag instead selects
            // the reference-only mode threaded into the session below.
            if let Some(why) = decode_tier_refusal(probe.decode_tier.0) {
                return unsupported(format!(
                    "D3D12VA {label} decode refused on this adapter ({why}; tier={}, configuration_flags={:#x})",
                    probe.decode_tier.0, probe.configuration_flags.0
                ));
            }
            let reference_only = reference_only_required(probe.configuration_flags.0);
            let (queue, copy_queue) = match queues {
                Some(queues) => queues,
                None => command_queues(&device)?,
            };
            let decoder: mf::ID3D12VideoDecoder = win(
                unsafe {
                    video_device.CreateVideoDecoder(&mf::D3D12_VIDEO_DECODER_DESC {
                        NodeMask: 0,
                        Configuration: configuration,
                    })
                },
                "CreateVideoDecoder({label})",
            )?;
            let decoder_heap: mf::ID3D12VideoDecoderHeap = win(
                unsafe {
                    video_device.CreateVideoDecoderHeap(&mf::D3D12_VIDEO_DECODER_HEAP_DESC {
                        NodeMask: 0,
                        Configuration: configuration,
                        DecodeWidth: width,
                        DecodeHeight: height,
                        Format: format,
                        FrameRate: DXGI_RATIONAL {
                            Numerator: 0,
                            Denominator: 1,
                        },
                        BitRate: 0,
                        MaxDecodePictureBufferCount: capacity as u32,
                    })
                },
                "CreateVideoDecoderHeap",
            )?;
            // Resource pools: DPB slots first, then the transient ring — both created in
            // COMMON, the resting state between submits (the video-decode list converts
            // to/from the VIDEO_DECODE_* states around each `DecodeFrame`, and the direct
            // copy list to/from COPY_SOURCE/COPY_DEST around the copy-in). Heap-flag
            // SHARED on both so leases can export NT handles for the presenter.
            let (width, height) =
                surface_size(width, height, format.0 as u32, probe.configuration_flags.0)?;
            // NV12 import can require replacing every output with a D3D11 texture.
            // Start with one per in-flight decode. pick_transient grows the same
            // ring with the tested sharing method if the presenter needs more.
            let transient_limit = transient_output_count(capacity);
            let transient_count = if format == DXGI_FORMAT_NV12 {
                transient_limit.min(STAGING_RING_DEPTH)
            } else {
                transient_limit
            };
            let count = capacity + transient_count;
            let mut resources = Vec::with_capacity(count);
            for _ in 0..capacity {
                let mut resource: Option<ID3D12Resource> = None;
                win(
                    unsafe {
                        device.CreateCommittedResource(
                            &default_heap(),
                            D3D12_HEAP_FLAG_SHARED,
                            &texture_desc(width, height, format),
                            D3D12_RESOURCE_STATE_COMMON,
                            None,
                            &mut resource,
                        )
                    },
                    "CreateCommittedResource(DPB slot texture)",
                )?;
                resources.push(resource.ok_or_else(|| {
                    D3d12DecodeError::Windows("DPB slot creation returned no resource".into())
                })?);
            }
            let transient_d3d11 = None;
            for _ in 0..transient_count {
                resources.push(transient_texture(
                    &device,
                    transient_d3d11.as_ref(),
                    width,
                    height,
                    format,
                )?);
            }
            // Reference-only shadows (reference-only mode only): one individually
            // allocated texture per DPB slot, created in COMMON on a non-shared
            // DEFAULT heap resource with VIDEO_DECODE_REFERENCE_ONLY |
            // DENY_SHADER_RESOURCE and no ALLOW_SIMULTANEOUS_ACCESS. The decoder
            // heap above is unchanged (its descriptor has no flags field): in
            // this mode the heap's surfaces are not the reference surfaces, the
            // shadows are. Creation failure refuses the open visibly rather than
            // falling back to heap reference surfaces mid-stream.
            let mut ref_only: Vec<Option<ID3D12Resource>> = Vec::new();
            if reference_only {
                let mut desc = texture_desc(width, height, format);
                desc.Flags = D3D12_RESOURCE_FLAG_VIDEO_DECODE_REFERENCE_ONLY
                    | D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE;
                for _ in 0..capacity {
                    let mut resource: Option<ID3D12Resource> = None;
                    win(
                        unsafe {
                            device.CreateCommittedResource(
                                &default_heap(),
                                D3D12_HEAP_FLAG_NONE,
                                &desc,
                                D3D12_RESOURCE_STATE_COMMON,
                                None,
                                &mut resource,
                            )
                        },
                        "CreateCommittedResource(reference-only texture)",
                    )
                    .map_err(|error| match error {
                        D3d12DecodeError::Windows(why) => D3d12DecodeError::Unsupported(format!(
                            "reference-only allocation creation failed: {why}"
                        )),
                        other => other,
                    })?;
                    let resource = resource.ok_or_else(|| {
                        D3d12DecodeError::Unsupported(
                            "reference-only allocation creation returned no resource".into(),
                        )
                    })?;
                    ref_only.push(Some(resource));
                }
            }
            // Map only here, so no raw upload pointer travels on the preparation thread.
            let uploads = match uploads {
                Some(uploads) => uploads,
                None => upload_buffers(&device)?,
            };
            let mut bitstreams = Vec::with_capacity(STAGING_RING_DEPTH);
            for bitstream in uploads {
                let mut mapped: *mut std::ffi::c_void = ptr::null_mut();
                win(
                    unsafe { bitstream.Map(0, None, Some(&mut mapped)) },
                    "Map(bitstream buffer)",
                )?;
                if mapped.is_null() {
                    return Err(D3d12DecodeError::Windows(
                        "bitstream buffer mapped null".into(),
                    ));
                }
                bitstreams.push(StagingBuffer {
                    resource: bitstream,
                    mapped: mapped.cast::<u8>(),
                    submitted: SubmittedFence::default(),
                });
            }
            // SHARED: the presenter opens this fence as an ID3D11Fence on its device
            // and waits it (Context4::Wait) before copying a lease out.
            let fence: ID3D12Fence = win(
                unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_SHARED) },
                "CreateFence",
            )?;
            let decode_fence: ID3D12Fence = win(
                unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) },
                "CreateFence(decode)",
            )?;
            let mut presenter_fences = Vec::with_capacity(transient_count);
            for _ in 0..transient_count {
                presenter_fences.push(win(
                    unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_SHARED) },
                    "CreateFence(presenter)",
                )?);
            }
            let scratch = SubmitScratch::new(capacity, &resources, &ref_only, &decoder_heap);
            Ok(Self {
                video_device,
                device,
                transient_d3d11,
                queue,
                copy_queue,
                decoder,
                decoder_heap,
                fence,
                decode_fence,
                last_copy: vec![0; capacity],
                timeline: Timeline::default(),
                tracker: PictureTracker::default(),
                feedback: 0,
                reference_only,
                ref_only,
                counters: (0..count).map(|_| Arc::new(AtomicUsize::new(0))).collect(),
                presenter_fences,
                presenter_signals: (0..transient_count)
                    .map(|_| Arc::new(PresenterSignal::default()))
                    .collect(),
                resources,
                state,
                transient_count,
                transient_limit,
                next_transient: 0,
                bitstreams,
                next_bitstream: 0,
                format,
                session_id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
                alive: Arc::new(()),
                retired: Vec::new(),
                free_decode_cmds: Vec::new(),
                free_copy_cmds: Vec::new(),
                width,
                height,
                scratch,
            })
        }

        fn acquire_decode_command(&mut self) -> Result<DecodeCommandPair> {
            if let Some(pair) = self.free_decode_cmds.pop() {
                win(unsafe { pair.allocator.Reset() }, "Reset(decode allocator)")?;
                win(
                    unsafe { pair.typed.Reset(&pair.allocator) },
                    "Reset(ID3D12VideoDecodeCommandList)",
                )?;
                return Ok(pair);
            }
            let allocator: ID3D12CommandAllocator = win(
                unsafe {
                    self.device
                        .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_VIDEO_DECODE)
                },
                "CreateCommandAllocator(VIDEO_DECODE)",
            )?;
            let typed: mf::ID3D12VideoDecodeCommandList = win(
                unsafe {
                    self.device.CreateCommandList(
                        0,
                        D3D12_COMMAND_LIST_TYPE_VIDEO_DECODE,
                        &allocator,
                        None::<&ID3D12PipelineState>,
                    )
                },
                "CreateCommandList(VIDEO_DECODE)",
            )?;
            let base: ID3D12CommandList =
                win(typed.cast(), "cast decode list to ID3D12CommandList")?;
            Ok(DecodeCommandPair {
                allocator,
                typed,
                base,
            })
        }

        fn acquire_copy_command(&mut self) -> Result<CopyCommandPair> {
            if let Some(pair) = self.free_copy_cmds.pop() {
                win(unsafe { pair.allocator.Reset() }, "Reset(copy allocator)")?;
                win(
                    unsafe {
                        pair.typed
                            .Reset(&pair.allocator, None::<&ID3D12PipelineState>)
                    },
                    "Reset(ID3D12GraphicsCommandList)",
                )?;
                return Ok(pair);
            }
            let allocator: ID3D12CommandAllocator = win(
                unsafe {
                    self.device
                        .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                },
                "CreateCommandAllocator(DIRECT)",
            )?;
            let typed: ID3D12GraphicsCommandList = win(
                unsafe {
                    self.device.CreateCommandList(
                        0,
                        D3D12_COMMAND_LIST_TYPE_DIRECT,
                        &allocator,
                        None::<&ID3D12PipelineState>,
                    )
                },
                "CreateCommandList(DIRECT)",
            )?;
            let base: ID3D12CommandList = win(typed.cast(), "cast copy list to ID3D12CommandList")?;
            Ok(CopyCommandPair {
                allocator,
                typed,
                base,
            })
        }

        /// Lets the transient ring grow for `waiting` pictures waiting to be shown.
        pub fn keep_waiting(&mut self, waiting: usize) {
            self.transient_limit = transient_output_limit(self.state.capacity(), waiting);
        }

        /// A free transient, a new one while the ring may still grow, or `None`, the
        /// `PipelineFull` decision.
        fn pick_transient(&mut self) -> Result<Option<usize>> {
            let free = pick_transient_from(
                &self.counters,
                self.state.capacity(),
                self.transient_count,
                self.next_transient,
            );
            if free.is_some() || self.transient_count >= self.transient_limit {
                return Ok(free);
            }
            let started = std::time::Instant::now();
            let made = transient_texture(
                &self.device,
                self.transient_d3d11.as_ref(),
                self.width,
                self.height,
                self.format,
            )
            .and_then(|texture| {
                let fence: ID3D12Fence = win(
                    // SAFETY: the live session owns the device and the initial fence value is zero.
                    unsafe { self.device.CreateFence(0, D3D12_FENCE_FLAG_SHARED) },
                    "CreateFence(presenter)",
                )?;
                Ok((texture, fence))
            });
            match made {
                Ok((texture, fence)) => {
                    self.resources.push(texture);
                    self.counters.push(Arc::new(AtomicUsize::new(0)));
                    self.presenter_fences.push(fence);
                    self.presenter_signals
                        .push(Arc::new(PresenterSignal::default()));
                    self.transient_count += 1;
                    eprintln!(
                        "nightjar: native D3D12VA made output picture {} of at most {} in {} us, as every other is held",
                        self.transient_count,
                        self.transient_limit,
                        started.elapsed().as_micros()
                    );
                    Ok(Some(self.resources.len() - 1))
                }
                Err(error) => {
                    output_growth_failed(
                        &mut self.transient_limit,
                        self.transient_count,
                        self.state.capacity(),
                        error,
                    )?;
                    Ok(None)
                }
            }
        }

        /// Non-blocking health poll (submit entry): reads both fences’
        /// completed value, retires every allocator/list the GPU has passed,
        /// and advances the confirmed-decode count over the submits it covers.
        /// Returns the confirmed count.
        fn poll_confirmed(&mut self) -> Result<u64> {
            self.timeline.check()?;
            let decode = completed_value(unsafe { self.decode_fence.GetCompletedValue() })?;
            let copy = completed_value(unsafe { self.fence.GetCompletedValue() })?;
            self.timeline.observe_completed(decode, copy);
            let mut idx = 0;
            while idx < self.retired.len() {
                let completed = match self.retired[idx].kind {
                    CommandKind::Decode(_) => decode,
                    CommandKind::Copy(_) => copy,
                };
                if self.retired[idx].fence_value <= completed {
                    let done = self.retired.swap_remove(idx);
                    match done.kind {
                        CommandKind::Decode(pair) => self.free_decode_cmds.push(pair),
                        CommandKind::Copy(pair) => self.free_copy_cmds.push(pair),
                    }
                } else {
                    idx += 1;
                }
            }
            Ok(self.tracker.poll_completed(decode, copy))
        }

        // A delayed presenter can stall the copy queue while hidden AV1
        // decodes keep completing. Bound both pending acknowledgements and
        // retained command lists even if callers drop their leases immediately.
        fn begin_picture(&mut self) -> Result<()> {
            self.poll_confirmed()?;
            // Deferring output allocation must not lower the in-flight budget.
            let outputs = self
                .transient_count
                .max(transient_output_count(self.state.capacity()));
            if self.tracker.outstanding.len() >= outputs + STAGING_RING_DEPTH
                && let Some(&(queue, value)) = self.tracker.outstanding.front()
            {
                let fence = match queue {
                    Queue::Decode => &self.decode_fence,
                    Queue::Copy => &self.fence,
                };
                Self::wait_fence(fence, value)?;
                self.poll_confirmed()?;
            }
            Ok(())
        }

        /// How many decodes the GPU has confirmed complete, after a
        /// non-blocking poll. Pipeline stall accounting keys off this, not
        /// submit returns.
        pub fn confirmed_decoded(&mut self) -> u64 {
            self.poll_confirmed().unwrap_or(self.tracker.confirmed)
        }

        /// Whether a previous `PipelineFull` drop poisoned this session's DPB
        /// until a recovery keyframe submits cleanly.
        pub fn is_poisoned(&self) -> bool {
            self.state.poisoned()
        }

        /// Restores the session's poisoned state (for example, before retrying a
        /// `PipelineFull` submit after freeing a queued picture via eviction).
        pub fn restore_poison(&mut self, poisoned: bool) {
            self.state.set_poisoned(poisoned);
        }

        fn execute(&mut self, kind: CommandKind, dependency: u64) -> Result<u64> {
            let (engine, queue, fence, other) = match &kind {
                CommandKind::Decode(_) => {
                    (Queue::Decode, &self.queue, &self.decode_fence, &self.fence)
                }
                CommandKind::Copy(_) => (
                    Queue::Copy,
                    &self.copy_queue,
                    &self.fence,
                    &self.decode_fence,
                ),
            };
            let exec_list = kind.base().clone();
            self.timeline.submit(
                engine,
                dependency,
                |value| win(unsafe { queue.Wait(other, value) }, "queue Wait"),
                |value| {
                    // Retain both objects even if Signal fails after execution.
                    self.retired.push(InFlightCommand {
                        kind,
                        fence_value: value,
                    });
                    unsafe { queue.ExecuteCommandLists(&[Some(exec_list)]) };
                    win(unsafe { queue.Signal(fence, value) }, "queue Signal")
                },
            )
        }

        // Only transition barriers enter this scratch. ResourceBarrier has
        // recorded the arguments before we reuse them for the reverse batch.
        fn transitions(
            barriers: &mut [D3D12_RESOURCE_BARRIER],
        ) -> impl Iterator<Item = &mut D3D12_RESOURCE_TRANSITION_BARRIER> {
            barriers.iter_mut().map(|barrier| {
                debug_assert_eq!(barrier.Type, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION);
                // SAFETY: transition() initialized this union member.
                unsafe {
                    &mut *ptr::addr_of_mut!(barrier.Anonymous.Transition)
                        .cast::<D3D12_RESOURCE_TRANSITION_BARRIER>()
                }
            })
        }

        fn reverse_barriers(barriers: &mut [D3D12_RESOURCE_BARRIER]) {
            for transition in Self::transitions(barriers) {
                std::mem::swap(&mut transition.StateBefore, &mut transition.StateAfter);
            }
        }

        fn release_barriers(barriers: &mut Vec<D3D12_RESOURCE_BARRIER>) {
            for transition in Self::transitions(barriers) {
                drop(transition.pResource.take());
            }
            barriers.clear();
        }

        fn transition(
            barriers: &mut Vec<D3D12_RESOURCE_BARRIER>,
            resource: &ID3D12Resource,
            from: ResourceState,
            to: ResourceState,
        ) {
            if from == to {
                return;
            }
            barriers.push(D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::ManuallyDrop::new(Some(resource.clone())),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: from.d3d12(),
                        StateAfter: to.d3d12(),
                    }),
                },
            });
        }

        /// Decodes one access unit (`au` + its Phase-1 `info`) and returns its lease on a
        /// transient output copied from the picture's DPB slot. The picture is placed
        /// in the DPB through the DPB's protected allocation (spec default lists,
        /// MMCO-named and long-term slots protected; `Exhausted` surfaces as
        /// [`D3d12DecodeError::ReferenceEvicted`] before any submit); the submitted
        /// `RefFrameList` then carries every post-allocation DPB reference.
        /// CPU waits are bounded to staging reuse and backlog pressure. The
        /// queues wait for dependencies on the GPU. The presenter waits for
        /// the returned lease's copy fence through [`OutputLease::wait`].
        pub fn decode_picture_h264(
            &mut self,
            au: &[u8],
            info: &PictureInfo,
        ) -> Result<OutputLease> {
            let h264 = info
                .params
                .h264
                .as_ref()
                .ok_or(D3d12DecodeError::BadParams(
                    "picture carries no H.264 session parameters",
                ))?;
            // Ids alone are not the session identity: a same-id SPS with different
            // coded size / max refs / log2 would decode into old-sized pools.
            let SessionState::H264 { sizing, .. } = &self.state else {
                return Err(D3d12DecodeError::BadParams(
                    "H.264 picture submitted to a non-H.264 session",
                ));
            };
            sizing.check(&info.params)?;
            if poisoned_blocks(self.state.poisoned(), info.is_idr) {
                return Err(D3d12DecodeError::Poisoned);
            }
            if !h264.frame_mbs_only_flag {
                return Err(D3d12DecodeError::BadParams(
                    "field pictures are not supported in Phase 3",
                ));
            }
            // Validate slices and compute padded staging size (256-byte size alignment)
            // without allocating or copying into a temporary buffer.
            let unpadded = plan_h264_slices(au, info, &mut self.scratch.h264_slices)?;
            let padded = unpadded
                .checked_next_multiple_of(256)
                .ok_or(D3d12DecodeError::Overflow)?;
            if padded as u64 > BITSTREAM_CAPACITY {
                return unsupported(format!(
                    "access unit packs to {padded} bytes, over the {BITSTREAM_CAPACITY}-byte bitstream buffer"
                ));
            }
            let transient_index = match self.pick_transient()? {
                Some(index) => index,
                None => {
                    self.state.set_poisoned(true);
                    return Err(D3d12DecodeError::PipelineFull);
                }
            };
            let capacity = self.state.capacity();
            let (staged_dpb, staged_bottom_poc, slot_index, all_refs) = {
                let SessionState::H264 {
                    dpb,
                    bottom_poc_by_slot,
                    ..
                } = &self.state
                else {
                    unreachable!("state matched H.264 above")
                };
                // Stage the slots on the stack, never clone the session's box.
                let mut staged_dpb = dpb.as_ref().clone();
                let (slot_index, references) = reserve_h264_picture(&mut staged_dpb, info)?;
                let mut staged_bottom_poc = bottom_poc_by_slot.clone();
                staged_bottom_poc[slot_index] =
                    Some(info.poc.saturating_add(info.delta_poc_bottom));
                (staged_dpb, staged_bottom_poc, slot_index, references)
            };
            let output_index = slot_index;
            let reference_slots: smallvec::SmallVec<[usize; 16]> =
                all_refs.iter().map(|reference| reference.slot).collect();
            self.feedback = self.feedback.wrapping_add(1);
            let mut pic_params = build_h264_pic_params(
                info,
                &all_refs,
                slot_index,
                capacity,
                staged_bottom_poc.as_slice(),
                self.feedback,
            )?;
            let mut qmatrix = build_h264_qmatrix(info)?;
            let prepared = PreparedPicture {
                source: BitstreamSource::H264 { au, info },
                unpadded,
                padded,
                pic_params: PicParamsArg::H264(&mut pic_params),
                aux: Some(AuxArg::H264(&mut qmatrix)),
                output_index,
                reference_slots: &reference_slots,
                transient_index: Some(transient_index),
            };
            let submitted = self.submit_prepared(prepared).and_then(|lease| {
                lease.ok_or_else(|| {
                    D3d12DecodeError::Windows("H.264 submit produced no lease".into())
                })
            });
            // An IDR clears the poison only once its decode actually submitted;
            // any refusal above leaves the session poisoned.
            self.state.set_poisoned(poison_after_decode(
                self.state.poisoned(),
                info.is_idr,
                submitted.is_ok(),
            ));
            let lease = submitted?;
            if let SessionState::H264 {
                dpb,
                bottom_poc_by_slot,
                ..
            } = &mut self.state
            {
                **dpb = staged_dpb;
                *bottom_poc_by_slot = staged_bottom_poc;
            }
            self.next_transient = (transient_index - capacity + 1) % self.transient_count;
            Ok(lease)
        }

        /// Decodes one HEVC access unit (`au` + its Phase-1 `info`) and submits it,
        /// returning its transient lease when the bitstream marks it for output and
        /// `Ok(None)` when `pic_output_flag` is clear (decoded and kept as a reference,
        /// counted decoded by the caller, never queued for presentation). The session
        /// parameters are compared in full at every picture (ids, coded size, DPB bound,
        /// bit depth and chroma included), so a same-id SPS redefinition refuses instead
        /// of decoding into the pools the session was opened with. References resolve
        /// against the POC DPB before allocation, and every bitstream-derived argument
        /// is built against a cloned POC table that commits only when every build
        /// succeeds (`hevc_apply_committed`), so `PipelineFull`/`MissingReference`
        /// and build refusals leave no trace.
        pub fn decode_picture_hevc(
            &mut self,
            au: &[u8],
            info: &HevcPictureInfo,
        ) -> Result<Option<OutputLease>> {
            let SessionState::Hevc {
                params, poisoned, ..
            } = &self.state
            else {
                return Err(D3d12DecodeError::BadParams(
                    "HEVC picture submitted to a non-HEVC session",
                ));
            };
            if &info.params != params {
                return Err(D3d12DecodeError::ParameterChange(
                    "HEVC parameter-set change needs a new D3D12VA session (the SPS/PPS \
                     sizing, DPB bound or depth differs from open)",
                ));
            }
            if poisoned_blocks(*poisoned, info.is_idr) {
                return Err(D3d12DecodeError::Poisoned);
            }
            let unpadded = plan_hevc_slices(au, info, &mut self.scratch.hevc_slices)?;
            let padded = unpadded
                .checked_next_multiple_of(256)
                .ok_or(D3d12DecodeError::Overflow)?;
            if padded as u64 > BITSTREAM_CAPACITY {
                return unsupported(format!(
                    "access unit packs to {padded} bytes, over the {BITSTREAM_CAPACITY}-byte bitstream buffer"
                ));
            }
            // Read-only resolution first: a missing reference refuses fatally before
            // any transient is taken or the POC table mutates.
            let refs = match &self.state {
                SessionState::Hevc { dpb, .. } => dpb.resolve(info).map_err(hevc_error)?,
                _ => unreachable!("state matched HEVC above"),
            };
            // Reserve the transient output only for a picture the bitstream marks for
            // output; a not-for-output reference needs no lease, so a full ring cannot
            // drop it (nothing would be shown for it anyway).
            let transient_index = if info.pic_output_flag {
                match self.pick_transient()? {
                    Some(index) => Some(index),
                    None => {
                        self.state.set_poisoned(true);
                        return Err(D3d12DecodeError::PipelineFull);
                    }
                }
            } else {
                None
            };
            let capacity = self.state.capacity();
            let mut reference_slots = smallvec::SmallVec::<[usize; 16]>::new();
            for reference in &refs {
                if !reference_slots.contains(&reference.slot) {
                    reference_slots.push(reference.slot);
                }
            }
            self.feedback = self.feedback.wrapping_add(1);
            let feedback = self.feedback;
            // Stage POC table updates onto a clone and commit solely after
            // `submit_prepared` succeeds, so a submit or build failure leaves no
            // phantom DPB state behind.
            let (staged_dpb, slot_index, mut pic_params, mut qmatrix) = match &self.state {
                SessionState::Hevc { dpb, .. } => {
                    let mut staged = dpb.clone();
                    let slot = staged.apply(info, &refs).map_err(hevc_error)?;
                    let mut pic_params =
                        build_hevc_pic_params(info, &refs, slot, capacity, feedback)?;
                    let kept = staged.kept_unused(slot, &refs);
                    list_kept_hevc_references(&mut pic_params, &kept)?;
                    // Listed surfaces are bound for reading, like the used ones.
                    reference_slots.extend(kept.iter().map(|reference| reference.slot));
                    let aux = if hevc_uses_qmatrix(&info.params) {
                        Some(build_hevc_qmatrix(&info.params)?)
                    } else {
                        None
                    };
                    (staged, slot, pic_params, aux)
                }
                _ => unreachable!("state matched HEVC above"),
            };
            // The 4:4:4 profiles take the longer structure, the Main ones refuse it.
            let mut range_ext = if info.params.chroma_format_idc == 3 {
                Some(build_hevc_range_ext(pic_params, &info.params)?)
            } else {
                None
            };
            let prepared = PreparedPicture {
                source: BitstreamSource::Hevc { au, info },
                unpadded,
                padded,
                pic_params: match &mut range_ext {
                    Some(range_ext) => PicParamsArg::HevcRangeExt(range_ext),
                    None => PicParamsArg::Hevc(&mut pic_params),
                },
                aux: qmatrix.as_mut().map(AuxArg::Hevc),
                output_index: slot_index,
                reference_slots: &reference_slots,
                transient_index,
            };
            let submitted = self.submit_prepared(prepared);
            // An IDR clears the poison only once its decode actually submitted;
            // any refusal above leaves the session poisoned.
            self.state.set_poisoned(poison_after_decode(
                self.state.poisoned(),
                info.is_idr,
                submitted.is_ok(),
            ));
            let lease = submitted?;
            if let SessionState::Hevc { dpb, .. } = &mut self.state {
                *dpb = staged_dpb;
            }
            if let Some(transient) = transient_index {
                self.next_transient = (transient - capacity + 1) % self.transient_count;
            }
            Ok(lease)
        }

        /// Decodes one AV1 access unit (`au` + its Phase-1 `info`) and submits it,
        /// returning its transient lease when the frame is shown
        /// (`show_frame` set) and `Ok(None)` for a hidden frame (decoded and
        /// refreshed as a reference, counted decoded by the caller, never queued
        /// for presentation — mirroring HEVC not-for-output). The AV1 slot mirror
        /// resolves the reference names before the
        /// setup image is allocated (both read-only), every derived argument is built
        /// before the submit, and the mirror/refresh and reference sizes update
        /// immediately after the submit is queued (in-order queue semantics:
        /// the next decode records behind this one). `show_existing_frame` pictures are
        /// never submitted (no tile data/`show` field): they present the
        /// referenced slot again through the transient copy
        /// (`show_existing_av1`). A replayed keyframe refreshes the mirror
        /// only in a healthy session.
        /// Film-grain pictures carry their grain block in the pic params
        /// ([`build_av1_film_grain`]); frame-id sequences refuse (`expectedFrameId`
        /// is not exposed).
        pub fn decode_picture_av1(
            &mut self,
            au: &[u8],
            info: &Av1PictureInfo,
        ) -> Result<Option<OutputLease>> {
            let SessionState::Av1 {
                params,
                poisoned,
                mirror,
                ..
            } = &self.state
            else {
                return Err(D3d12DecodeError::BadParams(
                    "AV1 picture submitted to a non-AV1 session",
                ));
            };
            if info.params != *params.as_ref() {
                return Err(D3d12DecodeError::ParameterChange(
                    "AV1 sequence parameter change needs a new D3D12VA session",
                ));
            }
            let key_frame = info.frame.is_recovery_point();
            if poisoned_blocks(*poisoned, key_frame) {
                return Err(D3d12DecodeError::Poisoned);
            }
            // Replaying a slot needs an intact mirror too.
            if info.frame.show_existing_frame {
                return self.show_existing_av1(info);
            }
            let unpadded = plan_av1_tiles(au, info, &mut self.scratch.av1_tiles)?;
            let padded = unpadded
                .checked_next_multiple_of(256)
                .ok_or(D3d12DecodeError::Overflow)?;
            if padded as u64 > BITSTREAM_CAPACITY {
                return unsupported(format!(
                    "access unit packs to {padded} bytes, over the {BITSTREAM_CAPACITY}-byte bitstream buffer"
                ));
            }
            let plan = plan_av1_setup(mirror, &info.frame).map_err(av1_error)?;
            let setup_dpb = plan.setup_dpb;
            // Reserve the transient output only for a shown picture; a hidden
            // frame (`show_frame` clear) is decoded and refreshed into the DPB
            // but never presented, so a full ring cannot drop it.
            let transient_index = if info.frame.show_frame {
                match self.pick_transient()? {
                    Some(index) => Some(index),
                    None => {
                        self.state.set_poisoned(true);
                        return Err(D3d12DecodeError::PipelineFull);
                    }
                }
            } else {
                None
            };
            let capacity = self.state.capacity();
            let mut pic_params = match &self.state {
                SessionState::Av1 {
                    mirror, ref_sizes, ..
                } => build_av1_pic_params(info, mirror, ref_sizes, setup_dpb)?,
                _ => unreachable!("state matched AV1 above"),
            };
            let prepared = PreparedPicture {
                source: BitstreamSource::Av1 { au, info },
                unpadded,
                padded,
                pic_params: PicParamsArg::Av1(&mut pic_params),
                aux: None,
                output_index: setup_dpb,
                reference_slots: &plan.ref_dpbs,
                transient_index,
            };
            let submitted = self.submit_prepared(prepared);
            // A key frame clears the poison only once its decode actually
            // submitted; any refusal above leaves the session poisoned.
            self.state.set_poisoned(poison_after_decode(
                self.state.poisoned(),
                key_frame,
                submitted.is_ok(),
            ));
            let lease = submitted?;
            if let Some(transient) = transient_index {
                self.next_transient = (transient - capacity + 1) % self.transient_count;
            }
            match &mut self.state {
                SessionState::Av1 {
                    mirror, ref_sizes, ..
                } => {
                    ref_sizes[setup_dpb] = (info.frame.upscaled_width, info.frame.frame_height);
                    mirror.apply_refresh(&info.frame, setup_dpb);
                }
                _ => unreachable!("state matched AV1 above"),
            }
            Ok(lease)
        }

        /// Presents a `show_existing_frame` picture again without any decode:
        /// resolves `frame_to_show_map_idx` through the slot mirror (visible
        /// `MissingReference` when that slot was never refreshed), then copies
        /// the referenced DPB slot into a leased transient through the same
        /// fence/copy tail a decoded picture takes (`copy_slot_to_transient`),
        /// GPU-ordered behind the last signalled fence value so the slot's
        /// decode has completed before the copy reads it. For a keyframe
        /// `show_existing_frame`, refreshes the slot mirror (all slots) per the
        /// AV1 specification; otherwise mirror and poison stay untouched.
        fn show_existing_av1(&mut self, info: &Av1PictureInfo) -> Result<Option<OutputLease>> {
            let referenced = match &self.state {
                SessionState::Av1 { mirror, .. } => mirror
                    .resolve_show_existing(&info.frame)
                    .map_err(av1_error)?,
                _ => unreachable!("state matched AV1 by the caller"),
            };
            let transient_index = match self.pick_transient()? {
                Some(index) => index,
                None => {
                    // Dropping a keyframe replay loses the parser's refresh of
                    // all eight slots. A non-key replay leaves them unchanged.
                    if info.frame.frame_type == Av1FrameType::KeyFrame {
                        self.state.set_poisoned(true);
                    }
                    return Err(D3d12DecodeError::PipelineFull);
                }
            };
            self.begin_picture()?;
            let lease = self.copy_slot_to_transient(referenced, transient_index)?;
            let capacity = self.state.capacity();
            self.next_transient = (transient_index - capacity + 1) % self.transient_count;
            if let SessionState::Av1 { mirror, .. } = &mut self.state {
                mirror.apply_show_existing_keyframe(info.frame.frame_to_show_map_idx as usize);
            }
            Ok(Some(lease))
        }

        /// The shared submit tail: health-polls both fences, stages the
        /// packed access unit into the next ring buffer (bounded-waiting only
        /// that buffer's previous submit at reuse), records one `DecodeFrame`
        /// with the codec's picture parameters/inverse-quantization matrix
        /// (the latter only where the codec carries one) and slice-control
        /// array, then either copies the decoded DPB slot into its transient
        /// lease — ordered after the decode by a GPU-side `copy_queue.Wait`,
        /// never a CPU wait — or, for a not-for-output picture
        /// (`transient_index` `None`), returns no lease with the decode fence
        /// value as its confirmed-tracking completion. Reference barriers are
        /// per-slot, and every argument's backing allocation outlives the
        /// `DecodeFrame` recording by construction.
        fn submit_prepared(
            &mut self,
            prepared: PreparedPicture<'_>,
        ) -> Result<Option<OutputLease>> {
            let PreparedPicture {
                source,
                unpadded,
                padded,
                mut pic_params,
                mut aux,
                output_index,
                reference_slots,
                transient_index,
            } = prepared;
            let capacity = self.state.capacity();
            // Reference-only mode never falls back to heap reference surfaces: a
            // missing shadow (preallocated at open, so this is an invariant
            // breach) refuses this decode visibly before anything is recorded.
            if self.reference_only
                && (self.ref_only.len() != capacity || self.ref_only.iter().any(Option::is_none))
            {
                return Err(D3d12DecodeError::Unsupported(
                    "reference-only allocations required but a reference-only shadow texture \
                     is missing"
                        .into(),
                ));
            }
            // Submit-entry health poll: confirms completed submits and returns
            // their allocators/lists to the reusable pools.
            self.begin_picture()?;
            // Claim the next staging ring buffer. Reuse waits (bounded, the
            // session's [`WAIT`] via `wait_fence`) only this buffer's previous
            // submit — every third submit at most; a timeout is fatal.
            let staging_index = self.next_bitstream;
            if let Some(previous) = self.bitstreams[staging_index].submitted.wait_target() {
                Self::wait_fence(&self.decode_fence, previous)?;
                self.poll_confirmed()?;
            }
            self.next_bitstream = (staging_index + 1) % STAGING_RING_DEPTH;
            // SAFETY: staging buffer is ours, upload-heap, mapped for BITSTREAM_CAPACITY
            // bytes for the session's life; this call is the only writer, its previous
            // submit completed above, and `padded <= BITSTREAM_CAPACITY` was checked.
            unsafe {
                let mapped =
                    std::slice::from_raw_parts_mut(self.bitstreams[staging_index].mapped, padded);
                let written = source.write_into(&mut mapped[..unpadded]);
                debug_assert_eq!(written, unpadded);
                if padded > unpadded {
                    mapped[unpadded..padded].fill(0);
                }
            }
            // Reused or fresh command allocator + video-decode list.
            let cmd = self.acquire_decode_command()?;
            let list = &cmd.typed;
            let SubmitScratch {
                h264_slices,
                hevc_slices,
                av1_tiles,
                ref_resources,
                ref_subresources,
                ref_heaps,
                barriers,
                transitioned,
                ..
            } = &mut self.scratch;
            barriers.clear();
            // Outside reference-only mode, deduplicated referenced pool slots
            // (excluding `output_index`) move to VIDEO_DECODE_READ. In
            // reference-only mode `ReferenceFrames` binds only the shadows, so
            // transitioning `self.resources[slot]` would emit spurious GPU
            // barriers on textures `DecodeFrame` never reads.
            pool_reference_barrier_slots(
                reference_slots,
                output_index,
                self.reference_only,
                transitioned,
            );
            let dependency = copy_dependency(&self.last_copy, output_index, transitioned);
            for &slot in transitioned.iter() {
                Self::transition(
                    barriers,
                    &self.resources[slot],
                    ResourceState::Common,
                    ResourceState::DecodeRead,
                );
            }
            Self::transition(
                barriers,
                &self.resources[output_index],
                ResourceState::Common,
                ResourceState::DecodeWrite,
            );
            // Reference-only shadows ride the same barrier batch: the output
            // shadow goes to VIDEO_DECODE_WRITE and each referenced shadow to
            // VIDEO_DECODE_READ, skipping the output slot and any slot already
            // transitioned in this batch. They rest in COMMON between decodes
            // (the post-decode batch below returns them).
            if self.reference_only {
                unique_reference_slots(reference_slots, output_index, transitioned);
                for &slot in transitioned.iter() {
                    let resource = self.ref_only[slot]
                        .as_ref()
                        .expect("reference-only shadow validated at submit entry");
                    Self::transition(
                        barriers,
                        resource,
                        ResourceState::Common,
                        ResourceState::DecodeRead,
                    );
                }
                let resource = self.ref_only[output_index]
                    .as_ref()
                    .expect("reference-only shadow validated at submit entry");
                Self::transition(
                    barriers,
                    resource,
                    ResourceState::Common,
                    ResourceState::DecodeWrite,
                );
            }
            if !barriers.is_empty() {
                unsafe { list.ResourceBarrier(barriers.as_slice()) };
            }
            let mut input = mf::D3D12_VIDEO_DECODE_INPUT_STREAM_ARGUMENTS {
                CompressedBitstream: mf::D3D12_VIDEO_DECODE_COMPRESSED_BITSTREAM {
                    pBuffer: std::mem::ManuallyDrop::new(Some(
                        self.bitstreams[staging_index].resource.clone(),
                    )),
                    Offset: 0,
                    Size: padded as u64,
                },
                pHeap: std::mem::ManuallyDrop::new(Some(self.decoder_heap.clone())),
                ReferenceFrames: mf::D3D12_VIDEO_DECODE_REFERENCE_FRAMES {
                    NumTexture2Ds: ref_resources.len() as u32,
                    ppTexture2Ds: ref_resources.as_mut_ptr(),
                    pSubresources: ref_subresources.as_mut_ptr(),
                    // Null in reference-only mode, as FFmpeg leaves it: the
                    // shadows are not backed by the decoder heap, so there is
                    // no per-texture heap to name. The crate field is a raw
                    // pointer, so a null pointer carries that exactly (an empty
                    // Vec's dangling pointer is never passed).
                    ppHeaps: if self.reference_only {
                        ptr::null_mut()
                    } else {
                        ref_heaps.as_mut_ptr()
                    },
                },
                ..Default::default()
            };
            let frame_argument = |argument: &mut mf::D3D12_VIDEO_DECODE_FRAME_ARGUMENT,
                                  ty: mf::D3D12_VIDEO_DECODE_ARGUMENT_TYPE,
                                  data: *mut std::ffi::c_void,
                                  size: u32| {
                argument.Type = ty;
                argument.Size = size;
                argument.pData = data;
            };
            let mut arguments = 0;
            let (pic_data, pic_size) = pic_params.as_argument();
            frame_argument(
                &mut input.FrameArguments[arguments],
                mf::D3D12_VIDEO_DECODE_ARGUMENT_TYPE_PICTURE_PARAMETERS,
                pic_data,
                pic_size,
            );
            arguments += 1;
            if let Some(aux) = aux.as_mut() {
                let (aux_data, aux_size) = aux.as_argument();
                frame_argument(
                    &mut input.FrameArguments[arguments],
                    mf::D3D12_VIDEO_DECODE_ARGUMENT_TYPE_INVERSE_QUANTIZATION_MATRIX,
                    aux_data,
                    aux_size,
                );
                arguments += 1;
            }
            let (control_data, control_size) = match source {
                BitstreamSource::H264 { .. } => control_argument(h264_slices),
                BitstreamSource::Hevc { .. } => control_argument(hevc_slices),
                BitstreamSource::Av1 { .. } => control_argument(av1_tiles),
            };
            frame_argument(
                &mut input.FrameArguments[arguments],
                mf::D3D12_VIDEO_DECODE_ARGUMENT_TYPE_SLICE_CONTROL,
                control_data,
                control_size,
            );
            arguments += 1;
            input.NumFrameArguments = arguments as u32;
            // In reference-only mode the decode writes the shadow, so the
            // displayable heap slot is filled by conversion from the output
            // slot's shadow — always, reference picture or not (a
            // non-reference picture's shadow is its setup slot's). Outside
            // this mode the arguments stay default, exactly as before.
            let conversion_arguments = if self.reference_only {
                mf::D3D12_VIDEO_DECODE_CONVERSION_ARGUMENTS {
                    Enable: windows_core::BOOL(1),
                    pReferenceTexture2D: std::mem::ManuallyDrop::new(
                        self.ref_only[output_index].clone(),
                    ),
                    ReferenceSubresource: 0,
                    DecodeColorSpace: Default::default(),
                    OutputColorSpace: Default::default(),
                }
            } else {
                mf::D3D12_VIDEO_DECODE_CONVERSION_ARGUMENTS::default()
            };
            let mut output = mf::D3D12_VIDEO_DECODE_OUTPUT_STREAM_ARGUMENTS {
                pOutputTexture2D: std::mem::ManuallyDrop::new(Some(
                    self.resources[output_index].clone(),
                )),
                OutputSubresource: 0,
                ConversionArguments: conversion_arguments,
            };
            unsafe { list.DecodeFrame(&self.decoder, &output, &input) };
            // Restore COMMON on exactly the resources transitioned above.
            Self::reverse_barriers(barriers);
            unsafe { list.ResourceBarrier(barriers.as_slice()) };
            // Capture the Close result, release every ManuallyDrop clone unconditionally,
            // then propagate: an early `?` on Close leaked one clone per argument/barrier.
            let close = win(unsafe { list.Close() }, "video command list Close");
            // Release the ManuallyDrop clones taken for the argument structs (DecodeFrame
            // has copied them into the recording, and ResourceBarrier likewise; dropping
            // the recording clones here releases exactly those, once, whether or not the
            // list is executed).
            // SAFETY: each ManuallyDrop below holds the single clone taken for argument
            // recording; dropping it releases exactly that clone, once.
            unsafe {
                std::mem::ManuallyDrop::drop(&mut input.CompressedBitstream.pBuffer);
                std::mem::ManuallyDrop::drop(&mut input.pHeap);
                std::mem::ManuallyDrop::drop(&mut output.pOutputTexture2D);
                // The conversion source clone taken in reference-only mode;
                // outside that mode this drops a `None` and releases nothing.
                std::mem::ManuallyDrop::drop(&mut output.ConversionArguments.pReferenceTexture2D);
            }
            Self::release_barriers(barriers);
            close?;
            let decode_fence_value = self.execute(CommandKind::Decode(cmd), dependency)?;
            self.bitstreams[staging_index]
                .submitted
                .record(decode_fence_value);
            // Each accepted picture counts exactly once. The command list
            // itself is already retained even if a subsequent copy fails.
            let Some(transient_index) = transient_index else {
                self.tracker.record(Queue::Decode, decode_fence_value);
                return Ok(None);
            };
            // No CPU wait for the decode: the copy queues a GPU-side
            // `copy_queue.Wait` on `decode_fence_value` before executing.
            self.copy_slot_to_transient(output_index, transient_index)
                .map(Some)
        }

        /// Copies DPB slot `output_index` into transient `transient_index` on
        /// the direct queue and leases the transient. Shared by the decode
        /// submit tail and AV1 show-existing (including consecutive copies).
        fn copy_slot_to_transient(
            &mut self,
            output_index: usize,
            transient_index: usize,
        ) -> Result<OutputLease> {
            let capacity = self.state.capacity();

            // Transient copy (HIGH-3): the lease must never alias the DPB slot, or the
            // next allocation that evicts this slot would overwrite a picture still being
            // shown. The copy cannot ride the video-decode list (its vtable has no texture
            // copy — see the module header), so it is submitted on the direct queue,
            // GPU-ordered by the timeline waits in both directions. The slot is
            // then free for DPB reuse regardless of the transient's lease.
            // Both resources rest in COMMON here (the decode list's
            // post-barriers returned the slot above; the transient rests there between
            // leases) and visit COPY_SOURCE/COPY_DEST only around the copy itself
            // ([`COPY_PRE_TRANSITIONS`]) — a direct list must not name the
            // VIDEO_DECODE_* layouts, which is what failed this list's Close on the
            // laptop gates.
            // Transient reuse waits the presenter's D3D11 copy of the previous
            // lease on this transient (its Signal is queued behind that copy):
            // without it the copy-in below could overwrite the transient while
            // the D3D11 presenter still reads it. A previous lease dropped
            // without a presenter copy signalled nothing and waits nothing.
            // The fence object is the session's per-transient `ID3D12Fence` —
            // the very fence whose shared handle the lease exports for the
            // presenter to open as an `ID3D11Fence` (`presenter_fence_shared_handle`,
            // upload.rs `OpenSharedFence`), so aliasing is verified in code and
            // the wait queues GPU-side on `copy_queue` below instead of a CPU
            // spin. (The presenter's own bounded wait on the *session* fence in
            // upload.rs is untouched.)
            let transient_slot = transient_index - capacity;
            let presenter_wait = self.presenter_signals[transient_slot].wait_target()?;
            let copy_cmd = self.acquire_copy_command()?;
            let copy_list = &copy_cmd.typed;
            let copy_barriers = &mut self.scratch.barriers;
            debug_assert!(copy_barriers.is_empty());
            Self::transition(
                copy_barriers,
                &self.resources[output_index],
                COPY_PRE_TRANSITIONS[0].0,
                COPY_PRE_TRANSITIONS[0].1,
            );
            Self::transition(
                copy_barriers,
                &self.resources[transient_index],
                COPY_PRE_TRANSITIONS[1].0,
                COPY_PRE_TRANSITIONS[1].1,
            );
            unsafe { copy_list.ResourceBarrier(copy_barriers.as_slice()) };
            // Both pools have one mip and one array slice. Subresource zero
            // contains only luma. Copy the UV plane separately so the shared
            // NV12 or P010 texture also receives the decoded colour.
            let location = |index: usize| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(self.resources[index].clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                ..Default::default()
            };
            let mut src = location(output_index);
            let mut dst = location(transient_index);
            let planes = match self.format.0 as u32 {
                DECODE_FORMAT_NV12 | DECODE_FORMAT_P010 => 2,
                _ => 1,
            };
            for plane in 0..planes {
                src.Anonymous.SubresourceIndex = plane;
                dst.Anonymous.SubresourceIndex = plane;
                unsafe { copy_list.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
            }
            // SAFETY: release each recording clone once. The session owns
            // the textures until the GPU has finished with the command list.
            unsafe {
                std::mem::ManuallyDrop::drop(&mut src.pResource);
                std::mem::ManuallyDrop::drop(&mut dst.pResource);
            }
            Self::reverse_barriers(copy_barriers);
            unsafe { copy_list.ResourceBarrier(copy_barriers.as_slice()) };
            let copy_close = win(unsafe { copy_list.Close() }, "copy command list Close");
            Self::release_barriers(copy_barriers);
            copy_close?;
            // The ring usually comes back to a texture several frames after
            // D3D11 finished reading it. Keep the GPU wait for a pending read.
            if let Some(target) = presenter_wait
                && completed_value(unsafe {
                    self.presenter_fences[transient_slot].GetCompletedValue()
                })? < target
            {
                win(
                    unsafe {
                        self.copy_queue
                            .Wait(&self.presenter_fences[transient_slot], target)
                    },
                    "copy queue Wait(presenter fence)",
                )?;
            }
            let fence_value =
                self.execute(CommandKind::Copy(copy_cmd), self.timeline.decode.submitted)?;
            self.last_copy[output_index] = fence_value;
            self.tracker.record(Queue::Copy, fence_value);
            self.counters[transient_index].fetch_add(1, Ordering::AcqRel);
            // pick_transient acquired the zero lease count, and any previous
            // presenter signal has been ordered before this copy. No previous
            // lease can mark the slot again. Reset only after successful submit.
            let presenter_signal = Arc::clone(&self.presenter_signals[transient_slot]);
            presenter_signal.record(0);
            Ok(OutputLease {
                #[cfg(test)]
                source_index: output_index,
                session_id: self.session_id,
                session_alive: Arc::downgrade(&self.alive),
                resource: self.resources[transient_index].clone(),
                device: self.device.clone(),
                fence: self.fence.clone(),
                counters: self.counters[transient_index].clone(),
                fence_value,
                presenter_fence: self.presenter_fences[transient_slot].clone(),
                presenter_signal,
                width: self.width,
                height: self.height,
                format: self.format,
            })
        }

        /// Waits (bounded, [`WAIT`]) until `fence` reaches `value` using a
        /// thread-local auto-reset Win32 event (`SetEventOnCompletion`).
        fn wait_fence(fence: &ID3D12Fence, value: u64) -> Result<()> {
            Self::wait_for(fence, value, WAIT)
        }

        fn wait_for(fence: &ID3D12Fence, value: u64, timeout: std::time::Duration) -> Result<()> {
            // SAFETY: `GetCompletedValue` is a plain fence read; any armed event
            // is reclaimed clean after `WAIT_OBJECT_0` (auto-reset) or closed.
            unsafe {
                if completed_value(fence.GetCompletedValue())? >= value {
                    return Ok(());
                }
                let event = match D3D12_FENCE_EVENT.with(CachedFenceEvent::take) {
                    Some(event) => event,
                    None => win(
                        CreateEventW(None, false, false, windows_core::PCWSTR::null()),
                        "CreateEventW(D3D12 fence wait)",
                    )?,
                };
                let armed = fence.SetEventOnCompletion(value, event);
                let timeout_ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
                let waited = armed
                    .is_ok()
                    .then(|| WaitForSingleObject(event, timeout_ms));
                if waited == Some(WAIT_OBJECT_0) {
                    D3D12_FENCE_EVENT.with(|slot| slot.put(event));
                } else {
                    let _ = CloseHandle(event);
                }
                win(armed, "ID3D12Fence::SetEventOnCompletion")?;
                if completed_value(fence.GetCompletedValue())? >= value {
                    return Ok(());
                }
                if waited == Some(WAIT_OBJECT_0) {
                    return Err(D3d12DecodeError::Windows(
                        "D3D12 fence event signalled before fence reached target value".into(),
                    ));
                }
                Err(D3d12DecodeError::Timeout)
            }
        }

        /// Waits (bounded, [`WAIT`]) until the copy fence reaches a lease’s `value`.
        pub fn wait(&self, value: u64) -> Result<()> {
            Self::wait_fence(&self.fence, value)
        }
    }

    fn should_retain_on_drop(wait_ok: bool, device_removed: bool) -> bool {
        !wait_ok && !device_removed
    }

    impl Drop for Session {
        fn drop(&mut self) {
            if self.retired.is_empty() {
                return;
            }
            // Mark a failed signal only for teardown. Both queue tails
            // must drain before resources can be released, within one WAIT.
            if let Some(failed) = self.timeline.failed {
                let (queue, fence, value) = match failed {
                    Queue::Decode => (
                        &self.queue,
                        &self.decode_fence,
                        self.timeline.decode.submitted,
                    ),
                    Queue::Copy => (&self.copy_queue, &self.fence, self.timeline.copy.submitted),
                };
                let _ = unsafe { queue.Signal(fence, value) };
            }
            let start = std::time::Instant::now();
            let wait_result = Self::wait_fence(&self.decode_fence, self.timeline.decode.submitted)
                .and_then(|()| {
                    Self::wait_for(
                        &self.fence,
                        self.timeline.copy.submitted,
                        WAIT.saturating_sub(start.elapsed()),
                    )
                });
            let device_removed = unsafe { self.device.GetDeviceRemovedReason().is_err() };
            if should_retain_on_drop(wait_result.is_ok(), device_removed) {
                // A removed device can be released. A live queue whose completion could not be
                // proven (timeout or non-timeout fence/event error) may still touch in-flight
                // resources, so retain them rather than causing GPU use-after-free.
                eprintln!(
                    "nightjar: D3D12 decode drain did not complete ({wait_result:?}), retaining in-flight resources"
                );
                std::mem::forget((
                    self.queue.clone(),
                    self.copy_queue.clone(),
                    self.decoder.clone(),
                    self.decoder_heap.clone(),
                    self.fence.clone(),
                    self.decode_fence.clone(),
                    std::mem::take(&mut self.presenter_fences),
                    std::mem::take(&mut self.retired),
                    std::mem::take(&mut self.bitstreams),
                    std::mem::take(&mut self.resources),
                    std::mem::take(&mut self.ref_only),
                ));
            }
        }
    }

    /// The picture's planes as tight rows of the whole texture.
    #[cfg(test)]
    pub(crate) fn read_planes(session: &Session, source: &ID3D12Resource) -> Result<Vec<Vec<u8>>> {
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010};

        let desc = unsafe { source.GetDesc() };
        let planes = match desc.Format {
            DXGI_FORMAT_NV12 | DXGI_FORMAT_P010 => 2,
            _ => 1,
        };
        let mut footprints = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2];
        let mut rows = [0u32; 2];
        let mut row_bytes = [0u64; 2];
        let mut total: u64 = 0;
        unsafe {
            session.device.GetCopyableFootprints(
                &desc,
                0,
                planes as u32,
                0,
                Some(footprints.as_mut_ptr()),
                Some(rows.as_mut_ptr()),
                Some(row_bytes.as_mut_ptr()),
                Some(&mut total),
            )
        };
        let mut readback: Option<ID3D12Resource> = None;
        win(
            unsafe {
                session.device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_READBACK,
                        ..default_heap()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Alignment: 0,
                        Width: total,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: DXGI_FORMAT_UNKNOWN,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        Flags: D3D12_RESOURCE_FLAG_NONE,
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut readback,
                )
            },
            "CreateCommittedResource(readback)",
        )?;
        let readback =
            readback.ok_or_else(|| D3d12DecodeError::Windows("no readback resource".into()))?;
        let copy_queue: ID3D12CommandQueue = win(
            unsafe {
                session
                    .device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                        Priority: 0,
                        Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                        NodeMask: 0,
                    })
            },
            "CreateCommandQueue(DIRECT)",
        )?;
        let allocator: ID3D12CommandAllocator = win(
            unsafe {
                session
                    .device
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
            },
            "CreateCommandAllocator(DIRECT)",
        )?;
        let list: ID3D12GraphicsCommandList = win(
            unsafe {
                session.device.CreateCommandList(
                    0,
                    D3D12_COMMAND_LIST_TYPE_DIRECT,
                    &allocator,
                    None::<&ID3D12PipelineState>,
                )
            },
            "CreateCommandList(DIRECT)",
        )?;
        let mut barriers = Vec::new();
        Session::transition(
            &mut barriers,
            source,
            ResourceState::Common,
            ResourceState::CopySource,
        );
        unsafe { list.ResourceBarrier(&barriers) };
        let mut src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(source.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            ..Default::default()
        };
        let mut dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(readback.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            ..Default::default()
        };
        for (plane, footprint) in footprints[..planes].iter().enumerate() {
            src.Anonymous.SubresourceIndex = plane as u32;
            dst.Anonymous.PlacedFootprint = *footprint;
            unsafe { list.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
        }
        Session::reverse_barriers(&mut barriers);
        unsafe { list.ResourceBarrier(&barriers) };
        Session::release_barriers(&mut barriers);
        drop(src.pResource.take());
        drop(dst.pResource.take());
        win(unsafe { list.Close() }, "copy list Close")?;
        let list_any: ID3D12CommandList = win(list.cast(), "cast copy list")?;
        let readback_fence: ID3D12Fence = win(
            unsafe { session.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) },
            "readback fence",
        )?;
        unsafe { copy_queue.ExecuteCommandLists(&[Some(list_any)]) };
        let ready = win(
            unsafe { copy_queue.Signal(&readback_fence, 1) },
            "signal copy fence",
        )
        .and_then(|()| Session::wait_fence(&readback_fence, 1));
        if let Err(error) = ready {
            // A failed signal or wait does not stop a live GPU from
            // using the submitted list and either end of the copy.
            if unsafe { session.device.GetDeviceRemovedReason().is_ok() } {
                std::mem::forget((
                    copy_queue,
                    allocator,
                    list,
                    readback_fence,
                    readback,
                    source.clone(),
                ));
            }
            return Err(error);
        }
        let mut mapped: *mut std::ffi::c_void = ptr::null_mut();
        win(
            unsafe { readback.Map(0, None, Some(&mut mapped)) },
            "Map(readback)",
        )?;
        let bytes = unsafe { std::slice::from_raw_parts(mapped.cast::<u8>(), total as usize) };
        let mut result = Vec::new();
        for (plane, footprint) in footprints[..planes].iter().enumerate() {
            let pitch = footprint.Footprint.RowPitch as usize;
            let width = row_bytes[plane] as usize;
            let mut pixels = Vec::with_capacity(width * rows[plane] as usize);
            for row in 0..rows[plane] as usize {
                let start = footprint.Offset as usize + row * pitch;
                pixels.extend_from_slice(&bytes[start..start + width]);
            }
            result.push(pixels);
        }
        unsafe { readback.Unmap(0, None) };
        Ok(result)
    }

    #[cfg(test)]
    pub(in crate::native_decode) mod tests {
        use super::*;
        use crate::latency_bench::H264_CLIP;
        use crate::native_decode::Parser;

        #[test]
        fn matrix_arguments_point_at_the_entire_matrix() {
            let mut h264 = QmatrixH264::default();
            let mut hevc = QmatrixHevc::default();
            for mut arg in [AuxArg::H264(&mut h264), AuxArg::Hevc(&mut hevc)] {
                let (expected, size) = match &mut arg {
                    AuxArg::H264(matrix) => (ptr::from_mut(&mut **matrix).cast(), 224),
                    AuxArg::Hevc(matrix) => (ptr::from_mut(&mut **matrix).cast(), 1000),
                };
                assert_eq!(arg.as_argument(), (expected, size));
            }
        }

        /// 10-bit counterparts of the bundled bench clips (1920x1080@60, 24 frames:
        /// HEVC Main10 via libx265 `yuv420p10le`, AV1 Profile 0 via libsvtav1
        /// `yuv420p10le`), kept under desktop-media's own fixtures so they never
        /// ship in the Android APK's bench assets.
        const HEVC_MAIN10_CLIP: &[u8] = include_bytes!("../../tests/fixtures/hevc-main10.mp4");
        const AV1_PROFILE0_10BIT_CLIP: &[u8] =
            include_bytes!("../../tests/fixtures/av1-profile0-10bit.mp4");
        /// Packed 4:4:4 counterparts (256x256, libx265 `yuv444p`/`yuv444p10le`
        /// `high444` and libaom-av1 `-profile:v 1` `yuv444p`/`yuv444p10le`):
        /// HEVC Main-444/Main10-444 and AV1 Profile 1 fixtures for the ignored
        /// GPU gates below.
        const HEVC_MAIN444_CLIP: &[u8] = include_bytes!("../../tests/fixtures/hevc-main444.mp4");
        const HEVC_MAIN444_10BIT_CLIP: &[u8] =
            include_bytes!("../../tests/fixtures/hevc-main444-10bit.mp4");
        const AV1_PROFILE1_CLIP: &[u8] = include_bytes!("../../tests/fixtures/av1-profile1.mp4");
        const AV1_PROFILE1_10BIT_CLIP: &[u8] =
            include_bytes!("../../tests/fixtures/av1-profile1-10bit.mp4");

        /// Regression (laptop gates, 2026-12-11): the direct copy list recorded
        /// `DecodeRead -> CopySource -> DecodeRead` on the DPB slot and its `Close`
        /// failed with E_INVALIDARG on all three codecs — a direct list may not name
        /// the VIDEO_DECODE_* layouts. The copy's pre-transitions must stay
        /// COMMON -> COPY_* (the post-copy barriers swap each pair back to COMMON).
        #[test]
        fn direct_copy_barriers_never_name_video_decode_states() {
            assert_eq!(
                COPY_PRE_TRANSITIONS,
                [
                    (ResourceState::Common, ResourceState::CopySource),
                    (ResourceState::Common, ResourceState::CopyDest),
                ]
            );
            for &(before, after) in &COPY_PRE_TRANSITIONS {
                assert!(
                    !matches!(
                        before,
                        ResourceState::DecodeRead | ResourceState::DecodeWrite
                    ),
                    "direct copy barrier names a video-decode state before the copy"
                );
                assert!(
                    !matches!(
                        after,
                        ResourceState::DecodeRead | ResourceState::DecodeWrite
                    ),
                    "direct copy barrier names a video-decode state after the copy"
                );
            }
        }

        /// NEVER RUN on this host (AMD Windows driver crashes on new decode paths; see the
        /// module header). On a known-good host: opens adapter 0, decodes the clip's first AU
        /// (IDR, self-referencing its DPB slot), copies the output to a readback buffer on a
        /// direct queue and asserts non-zero pixels at the coded extent.
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_decode_first_h264_au_readback() {
            let clip = crate::mp4::read(H264_CLIP).expect("bundled H264 clip");
            let au = &clip.samples[0];
            let mut parser = Parser::new();
            let info = parser
                .parse_access_unit(Codec::H264, au)
                .expect("first AU parses");
            let mut session = Session::open(&info.params).expect("adapter 0 D3D12VA session");
            let lease = session
                .decode_picture_h264(au, &info)
                .expect("decode first AU");
            session.wait(lease.fence_value()).expect("decode fence");
            let done = lease.finish().wait(std::time::Duration::ZERO);
            assert_eq!(done, Finished::Yes);
            assert_lease_readback(&session, &lease);
        }

        /// These gates read the first picture before any slot reuse. Verify
        /// both decoded planes and the copy the presenter would receive.
        fn assert_lease_readback(session: &Session, lease: &OutputLease) {
            let original = read_planes(session, &session.resources[lease.source_index]).unwrap();
            let copied = read_planes(session, lease.resource()).unwrap();
            assert_eq!(copied.len(), original.len());
            for (plane, (src, dst)) in original.iter().zip(&copied).enumerate() {
                assert!(src.iter().any(|&b| b != 0), "empty decoded plane {plane}");
                assert!(src == dst, "copy differs from decoded plane {plane}");
            }
        }

        #[test]
        #[ignore = "requires D3D12VA HEVC on adapter 0"]
        fn gpu_hevc_prepared_session_reuses_queues() {
            let ready =
                std::thread::spawn(|| SessionDevice::prepare(adapter_zero_device().unwrap()))
                    .join()
                    .unwrap();
            let (decode, copy) = ready.queues.clone().unwrap();
            let uploads = ready.uploads.clone().unwrap();
            let clip = crate::mp4::read(crate::latency_bench::HEVC_CLIP).unwrap();
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::HevcParser::new();
            let info = parser.parse_access_unit(au).unwrap();
            let start = std::time::Instant::now();
            let mut session = Session::open_on_device_hevc(ready, &info.params).unwrap();
            assert_eq!(session.queue, decode);
            assert_eq!(session.copy_queue, copy);
            assert_eq!(uploads.len(), STAGING_RING_DEPTH);
            assert!(
                uploads
                    .iter()
                    .eq(session.bitstreams.iter().map(|b| &b.resource))
            );
            let lease = session.decode_picture_hevc(au, &info).unwrap().unwrap();
            session.wait(lease.fence_value()).unwrap();
            eprintln!("prepared first decode {:?}", start.elapsed());
            assert_lease_readback(&session, &lease);
        }

        /// NEVER RUN on this host (see the H.264 gate): the HEVC equivalent for the
        /// bundled clip's first (IDR) access unit.
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_decode_first_hevc_au_readback() {
            let clip =
                crate::mp4::read(crate::latency_bench::HEVC_CLIP).expect("bundled HEVC clip");
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::HevcParser::new();
            let info = parser.parse_access_unit(au).expect("first AU parses");
            let start = std::time::Instant::now();
            let mut session =
                Session::open_hevc(&info.params).expect("adapter 0 D3D12VA HEVC session");
            let lease = session
                .decode_picture_hevc(au, &info)
                .expect("decode first AU")
                .expect("the IDR is marked for output");
            session.wait(lease.fence_value()).expect("decode fence");
            eprintln!("synchronous first decode {:?}", start.elapsed());
            assert_lease_readback(&session, &lease);
        }

        #[test]
        #[ignore = "requires D3D12VA HEVC and D3D11 shared NV12 on adapter 0"]
        fn gpu_hevc_d3d11_shared_output() {
            use windows::Win32::Graphics::Direct3D11::{ID3D11Device1, ID3D11Texture2D};
            let clip = crate::mp4::read(crate::latency_bench::HEVC_CLIP).unwrap();
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::HevcParser::new();
            let info = parser.parse_access_unit(au).unwrap();
            let session = Session::open_hevc(&info.params).unwrap();
            let device = transient_d3d11_device(&session.device).unwrap();
            let first = session.resources[session.state.capacity()].clone();
            let works = check_import(&device, &session.device, &first).unwrap();
            let mut session = session.prepare_output(&device).unwrap();
            assert_eq!(session.transient_d3d11.is_none(), works);
            assert_eq!(first == session.resources[session.state.capacity()], works);
            let presenter: ID3D11Device1 = device.cast().unwrap();
            let lease = session.decode_picture_hevc(au, &info).unwrap().unwrap();
            lease.wait().unwrap();
            let handle = lease.shared_handle().unwrap();
            // SAFETY: the lease owns the texture and we own the exported NT handle.
            let opened = unsafe {
                let result = presenter.OpenSharedResource1::<ID3D11Texture2D>(handle);
                let _ = CloseHandle(handle);
                result
            };
            let _texture = opened.expect("presenter must open the re-exported NV12 texture");
            assert_lease_readback(&session, &lease);

            // Model a texture reset after the first read. Complete only that
            // read, then drive the slot's next copy before the retry finishes.
            let slot = session.state.capacity();
            assert_eq!(lease.resource(), &session.resources[slot]);
            let source = lease.source_index;
            let fence = lease.presenter_fence.clone();
            let first = lease.reserve_presenter_read().unwrap();
            let retry = lease.reserve_presenter_read().unwrap();
            drop(lease);
            // SAFETY: this test is the only producer on the slot's fence.
            unsafe { fence.Signal(first) }.unwrap();
            let next = session.copy_slot_to_transient(source, slot).unwrap();
            let pending = next.finish().wait(std::time::Duration::from_millis(25));
            // Release the queue before any assertion, even if the wait failed.
            unsafe { fence.Signal(retry) }.unwrap();
            assert_eq!(pending, Finished::NotYet);
            next.wait().unwrap();
            assert_lease_readback(&session, &next);
        }

        #[test]
        #[ignore = "requires D3D12VA HEVC and D3D11 shared NV12 on adapter 0"]
        fn gpu_hevc_d3d11_shared_output_grows_to_limit() {
            let clip = crate::mp4::read(crate::latency_bench::HEVC_CLIP).unwrap();
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::HevcParser::new();
            let info = parser.parse_access_unit(au).unwrap();
            let session = Session::open_hevc(&info.params).unwrap();
            let device = transient_d3d11_device(&session.device).unwrap();
            let mut session = session.prepare_output(&device).unwrap();
            let capacity = session.state.capacity();
            assert_eq!(session.transient_count, STAGING_RING_DEPTH);
            assert_eq!(session.transient_limit, capacity + 2);

            // Hold the 60 fps pacer's whole allowance, including the output
            // being decoded. Every lease must stay distinct and importable.
            session.keep_waiting(13);
            let limit = (capacity + 2).max(13 + crate::media::HELD_BEYOND_WAITING + 1);
            let first = session.decode_picture_hevc(au, &info).unwrap().unwrap();
            first.wait().unwrap();
            let source = first.source_index;
            let mut held = vec![first];
            for index in 1..limit {
                let slot = session
                    .pick_transient()
                    .unwrap()
                    .expect("ran out of output textures");
                assert_eq!(slot, capacity + index);
                let lease = session.copy_slot_to_transient(source, slot).unwrap();
                lease.wait().unwrap();
                assert!(check_import(&device, &session.device, lease.resource()).unwrap());
                held.push(lease);
            }
            assert_eq!(session.pick_transient().unwrap(), None);
            drop(held.pop().unwrap());
            let slot = session.pick_transient().unwrap().unwrap();
            assert_eq!(slot, capacity + limit - 1);
            let reused = session.copy_slot_to_transient(source, slot).unwrap();
            reused.wait().unwrap();
            assert_lease_readback(&session, &reused);
        }

        /// Median/p95/mean of bench durations (p95 nearest-rank:
        /// `ceil(0.95 * n)`th smallest). Empty input reads as zero so a
        /// degenerate clip cannot panic the timing print.
        fn bench_stats(
            durations: &[std::time::Duration],
        ) -> (
            std::time::Duration,
            std::time::Duration,
            std::time::Duration,
        ) {
            use std::time::Duration;
            if durations.is_empty() {
                return (Duration::ZERO, Duration::ZERO, Duration::ZERO);
            }
            let mut sorted = durations.to_vec();
            sorted.sort();
            let median = if sorted.len() % 2 == 1 {
                sorted[sorted.len() / 2]
            } else {
                (sorted[sorted.len() / 2 - 1] + sorted[sorted.len() / 2]) / 2
            };
            let p95 = sorted[(sorted.len() * 95).div_ceil(100).saturating_sub(1)];
            let mean = durations.iter().copied().sum::<Duration>()
                / u32::try_from(durations.len()).unwrap_or(u32::MAX);
            (median, p95, mean)
        }

        /// Decode-latency bench (timing only, no pixel assertion): opens the
        /// adapter-0 HEVC session exactly like `gpu_decode_first_hevc_au_readback`
        /// above (`Session::open_hevc`), runs one untimed full-clip warmup pass,
        /// then times five full-clip passes. Per timed AU it reports both
        /// halves of the asynchronous submit: `submit_us` is the interval
        /// `Instant` immediately before `Session::decode_picture_hevc` to
        /// immediately after it returns — parameter/poison checks, slice
        /// packing, reference resolution, pic-params/qmatrix/slice-control
        /// building, staging-ring claim (bounded wait only at buffer reuse),
        /// the video-decode submit, and — for a for-output picture —
        /// recording/queueing the GPU-ordered DPB-to-transient copy on the
        /// direct queue (no CPU fence wait any more) — and `ready_us` extends
        /// the same start to an explicit bench-only wait for GPU completion:
        /// the lease's fence for a for-output picture, the session's last
        /// signalled fence value for a not-for-output `Ok(None)` picture (no
        /// copy at all). `throughput_au_s` is the timed AUs over the wall
        /// clock of the five timed passes. It excludes the Phase-1 parse
        /// (before the interval opens) and the lease drop (elapsed is taken
        /// before the drop, which only then releases the transient). A fresh
        /// parser per pass replays the gate's parse sequence identically; the
        /// first AU's IDR clears the session POC table.
        /// NEVER RUN on this host (see the H.264 gate).
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_bench_hevc_d3d12_decode_latency() {
            use std::time::Instant;
            let clip =
                crate::mp4::read(crate::latency_bench::HEVC_CLIP).expect("bundled HEVC clip");
            let mut parser = crate::native_decode::HevcParser::new();
            let info = parser
                .parse_access_unit(&clip.samples[0])
                .expect("first AU parses");
            let mut session =
                Session::open_hevc(&info.params).expect("adapter 0 D3D12VA HEVC session");
            // Warmup: one full untimed pass (fresh parser, like each timed pass).
            {
                let mut parser = crate::native_decode::HevcParser::new();
                for (index, au) in clip.samples.iter().enumerate() {
                    let info = parser
                        .parse_access_unit(au)
                        .unwrap_or_else(|e| panic!("AU {index}: {e}"));
                    let lease = session
                        .decode_picture_hevc(au, &info)
                        .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"));
                    drop(lease);
                }
            }
            let mut submit_all = Vec::new();
            let mut submit_no_first = Vec::new();
            let mut ready_all = Vec::new();
            let timed_start = Instant::now();
            for _pass in 0..5 {
                let mut parser = crate::native_decode::HevcParser::new();
                for (index, au) in clip.samples.iter().enumerate() {
                    let info = parser
                        .parse_access_unit(au)
                        .unwrap_or_else(|e| panic!("AU {index}: {e}"));
                    let start = Instant::now();
                    let lease = session
                        .decode_picture_hevc(au, &info)
                        .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"));
                    // submit_us: `decode_picture_hevc` return (async ack).
                    let submit_elapsed = start.elapsed();
                    // ready_us: explicit bench-only wait for GPU completion.
                    match &lease {
                        Some(lease) => lease
                            .wait()
                            .unwrap_or_else(|e| panic!("bench ready wait AU {index}: {e}")),
                        None => Session::wait_fence(
                            &session.decode_fence,
                            session.timeline.decode.submitted,
                        )
                        .unwrap_or_else(|e| panic!("bench ready wait AU {index}: {e}")),
                    }
                    let ready_elapsed = start.elapsed();
                    drop(lease);
                    submit_all.push(submit_elapsed);
                    ready_all.push(ready_elapsed);
                    if index > 0 {
                        submit_no_first.push(submit_elapsed);
                    }
                }
            }
            let timed_wall = timed_start.elapsed();
            let (median, p95, mean) = bench_stats(&submit_all);
            let (median_no_first, ..) = bench_stats(&submit_no_first);
            let (ready_median, ready_p95, ready_mean) = bench_stats(&ready_all);
            let throughput = submit_all.len() as f64 / timed_wall.as_secs_f64();
            eprintln!(
                "BENCH gpu_bench_hevc_d3d12_decode_latency codec=hevc api=d3d12 \
                 au_per_pass={} passes=5 au_timed={} median_ms={:.3} p95_ms={:.3} \
                 mean_ms={:.3} median_no_first_ms={:.3} ready_median_ms={:.3} \
                 ready_p95_ms={:.3} ready_mean_ms={:.3} throughput_au_s={throughput:.1}",
                clip.samples.len(),
                submit_all.len(),
                median.as_secs_f64() * 1_000.0,
                p95.as_secs_f64() * 1_000.0,
                mean.as_secs_f64() * 1_000.0,
                median_no_first.as_secs_f64() * 1_000.0,
                ready_median.as_secs_f64() * 1_000.0,
                ready_p95.as_secs_f64() * 1_000.0,
                ready_mean.as_secs_f64() * 1_000.0,
            );
        }

        #[test]
        fn hevc_open_admits_8_and_10_bit_and_refuses_12_bit() {
            let clip =
                crate::mp4::read(crate::latency_bench::HEVC_CLIP).expect("bundled HEVC clip");
            let mut parser = crate::native_decode::HevcParser::new();
            let info = parser
                .parse_access_unit(&clip.samples[0])
                .expect("first AU parses");
            assert!(
                hevc_capacity(&info.params).is_ok(),
                "the bundled clip opens"
            );
            let mut ten_bit = info.params.clone();
            ten_bit.bit_depth_luma_minus8 = 2;
            ten_bit.bit_depth_chroma_minus8 = 2;
            assert!(
                hevc_capacity(&ten_bit).is_ok(),
                "10-bit Main10 (P010) opens"
            );
            let mut twelve_bit = info.params.clone();
            twelve_bit.bit_depth_luma_minus8 = 4;
            twelve_bit.bit_depth_chroma_minus8 = 4;
            assert!(
                matches!(
                    hevc_capacity(&twelve_bit),
                    Err(D3d12DecodeError::BadParams(_))
                ),
                "12-bit HEVC refuses visibly"
            );
            let mut mismatched = info.params.clone();
            mismatched.bit_depth_luma_minus8 = 2;
            assert!(
                hevc_capacity(&mismatched).is_err(),
                "luma/chroma depth mismatch refuses (no single heap format)"
            );
            // Packed 4:4:4 (chroma_format_idc 3) opens at both depths; 4:2:2 (2),
            // mono (0) and separate colour planes refuse.
            for depth_minus8 in [0u8, 2] {
                let mut packed444 = info.params.clone();
                packed444.chroma_format_idc = 3;
                packed444.bit_depth_luma_minus8 = depth_minus8;
                packed444.bit_depth_chroma_minus8 = depth_minus8;
                assert!(
                    hevc_capacity(&packed444).is_ok(),
                    "HEVC packed 4:4:4 at {} bits opens (AYUV/Y410)",
                    depth_minus8 + 8
                );
            }
            for chroma in [0u8, 2] {
                let mut refused = info.params.clone();
                refused.chroma_format_idc = chroma;
                assert!(
                    hevc_capacity(&refused).is_err(),
                    "HEVC chroma_format_idc {chroma} refuses (mono/4:2:2 stay refused)"
                );
            }
            let mut separate = info.params.clone();
            separate.chroma_format_idc = 3;
            separate.separate_colour_plane_flag = true;
            assert!(
                hevc_capacity(&separate).is_err(),
                "separate colour planes refuse even at 4:4:4"
            );
        }

        /// Keep three displays in flight, including hidden decodes and repeated
        /// displays. Read back once, then time the same queue depth without the
        /// readback. The reference is SHA-256 over libdav1d's 24 visible NV12
        /// or P010 frames in order, Y then interleaved UV with no pitch padding.
        #[test]
        #[ignore = "GPU decode: known-good Windows 780M only, never the AMD Windows build host"]
        fn gpu_bench_av1_d3d12_pipeline() {
            use sha2::{Digest, Sha256};
            for (bytes, sample_size, expected) in [
                (
                    crate::latency_bench::AV1_CLIP,
                    1,
                    "a1344506f99ba6bf226877a0dfe827c1dbf554cb018dbc2b23aa75a26403a97d",
                ),
                (
                    AV1_PROFILE0_10BIT_CLIP,
                    2,
                    "fd6c16c05fdc7a4d01827a339ec53d29f9f0a87f110c4da1352d5e7c95500b87",
                ),
            ] {
                let clip = crate::mp4::read(bytes).unwrap();
                let mut parser = crate::native_decode::Av1Parser::new();
                let mut pictures = Vec::new();
                for au in &clip.samples {
                    for info in parser.parse_access_unit_multi(au).unwrap() {
                        pictures.push((au, info));
                    }
                }
                let mut session = Session::open_av1(&pictures[0].1.params).unwrap();
                let mut held = VecDeque::with_capacity(3);
                let mut times = Vec::new();
                for pass in 0..=7 {
                    let mut digest = Sha256::new();
                    let mut shown = 0;
                    let mut present = |session: &Session, lease: OutputLease| {
                        lease.wait().unwrap();
                        if pass == 0 {
                            let planes = read_planes(session, lease.resource()).unwrap();
                            assert_eq!(planes.len(), 2);
                            for (plane, rows) in planes.iter().zip([1080, 540]) {
                                let stride = lease.width() as usize * sample_size;
                                for row in plane.chunks_exact(stride).take(rows) {
                                    digest.update(&row[..1920 * sample_size]);
                                }
                            }
                        }
                        shown += 1;
                    };
                    let start = std::time::Instant::now();
                    for (au, info) in &pictures {
                        if let Some(lease) = session.decode_picture_av1(au, info).unwrap() {
                            held.push_back(lease);
                            if held.len() == 3 {
                                present(&session, held.pop_front().unwrap());
                            }
                        }
                    }
                    for lease in held.drain(..) {
                        present(&session, lease);
                    }
                    let elapsed = start.elapsed();
                    assert_eq!(shown, clip.samples.len());
                    assert_eq!(
                        session.confirmed_decoded(),
                        (pass + 1) * pictures.len() as u64
                    );
                    if pass == 0 {
                        assert_eq!(format!("{:x}", digest.finalize()), expected);
                    } else {
                        times.push(elapsed / shown as u32);
                    }
                }
                let (median, _, _) = bench_stats(&times);
                let worst = times.iter().max().expect("seven measured passes");
                eprintln!(
                    "AV1 D3D12 depth 3, {}-bit, shadows={}, per-pass mean/display: median {median:?}, worst {worst:?}",
                    pictures[0].1.params.bit_depth, session.reference_only
                );
            }
        }

        /// NEVER RUN on this host (see the H.264 gate): the AV1 equivalent for the
        /// bundled clip's first access unit.
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_decode_first_av1_au_readback() {
            let clip = crate::mp4::read(crate::latency_bench::AV1_CLIP).expect("bundled AV1 clip");
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::Av1Parser::new();
            let info = parser.parse_access_unit(au).expect("first AU parses");
            let mut session =
                Session::open_av1(&info.params).expect("adapter 0 D3D12VA AV1 session");
            let lease = session
                .decode_picture_av1(au, &info)
                .expect("decode first AU")
                .expect("the first AU is shown");
            session.wait(lease.fence_value()).expect("decode fence");
            assert_lease_readback(&session, &lease);
        }

        /// NEVER RUN on this host (see the H.264 gate): the 10-bit HEVC equivalent
        /// for the Main10 fixture's first (IDR) access unit. The session must lease
        /// P010 (asserted — never an 8-bit NV12 fall-through) and the readback at
        /// the coded extent must be non-zero.
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_decode_first_hevc_main10_au_readback() {
            use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_P010;
            let clip = crate::mp4::read(HEVC_MAIN10_CLIP).expect("Main10 HEVC clip");
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::HevcParser::new();
            let info = parser.parse_access_unit(au).expect("first AU parses");
            assert_eq!(
                info.params.profile_tier_level.general_profile_idc, 2,
                "Main10 fixture"
            );
            assert_eq!(
                (
                    info.params.bit_depth_luma_minus8,
                    info.params.bit_depth_chroma_minus8
                ),
                (2, 2),
                "10-bit fixture"
            );
            let mut session =
                Session::open_hevc(&info.params).expect("adapter 0 D3D12VA HEVC session");
            let lease = session
                .decode_picture_hevc(au, &info)
                .expect("decode first AU")
                .expect("the IDR is marked for output");
            assert_eq!(
                lease.format().0,
                DXGI_FORMAT_P010.0,
                "10-bit HEVC leases P010, never NV12"
            );
            session.wait(lease.fence_value()).expect("decode fence");
            assert_lease_readback(&session, &lease);
        }

        /// NEVER RUN on this host (see the H.264 gate): the 10-bit AV1 equivalent
        /// for the Profile 0 fixture's first access unit. The session must lease
        /// P010 (asserted — never an 8-bit NV12 fall-through) and the readback at
        /// the coded extent must be non-zero.
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_decode_first_av1_profile0_10bit_au_readback() {
            use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_P010;
            let clip = crate::mp4::read(AV1_PROFILE0_10BIT_CLIP).expect("Profile 0 AV1 clip");
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::Av1Parser::new();
            let info = parser.parse_access_unit(au).expect("first AU parses");
            assert_eq!(info.params.seq_profile, 0, "Profile 0 fixture");
            assert_eq!(info.params.bit_depth, 10, "10-bit fixture");
            let mut session =
                Session::open_av1(&info.params).expect("adapter 0 D3D12VA AV1 session");
            let lease = session
                .decode_picture_av1(au, &info)
                .expect("decode first AU")
                .expect("the first AU is shown");
            assert_eq!(
                lease.format().0,
                DXGI_FORMAT_P010.0,
                "10-bit AV1 leases P010, never NV12"
            );
            session.wait(lease.fence_value()).expect("decode fence");
            assert_lease_readback(&session, &lease);
        }

        /// The packed-4:4:4 fixtures parse as their claimed shapes and pass the
        /// pure open checks (capacity + format selection) — the CPU half of the
        /// ignored GPU gates below, run everywhere so a stale fixture fails fast.
        #[test]
        fn packed444_fixtures_parse_as_packed_444_and_admit() {
            for (clip_bytes, depth_minus8, depth, format) in [
                (HEVC_MAIN444_CLIP, 0u8, 8u8, DECODE_FORMAT_AYUV),
                (HEVC_MAIN444_10BIT_CLIP, 2, 10, DECODE_FORMAT_Y410),
            ] {
                let clip = crate::mp4::read(clip_bytes).expect("HEVC 444 clip");
                let mut parser = crate::native_decode::HevcParser::new();
                let info = parser
                    .parse_access_unit(&clip.samples[0])
                    .expect("first AU parses");
                assert_eq!(info.params.chroma_format_idc, 3, "HEVC 4:4:4 fixture");
                assert_eq!(
                    (
                        info.params.bit_depth_luma_minus8,
                        info.params.bit_depth_chroma_minus8
                    ),
                    (depth_minus8, depth_minus8),
                    "HEVC 444 fixture depth"
                );
                assert!(
                    hevc_capacity(&info.params).is_ok(),
                    "HEVC packed 4:4:4 admits at session open"
                );
                assert_eq!(
                    decode_output_format(Codec::Hevc, depth, true).ok(),
                    Some(format),
                    "HEVC packed 4:4:4 heap format by depth"
                );
            }
            for (clip_bytes, depth, format) in [
                (AV1_PROFILE1_CLIP, 8u8, DECODE_FORMAT_AYUV),
                (AV1_PROFILE1_10BIT_CLIP, 10, DECODE_FORMAT_Y410),
            ] {
                let clip = crate::mp4::read(clip_bytes).expect("AV1 Profile 1 clip");
                let mut parser = crate::native_decode::Av1Parser::new();
                let info = parser
                    .parse_access_unit(&clip.samples[0])
                    .expect("first AU parses");
                assert_eq!(info.params.seq_profile, 1, "AV1 Profile 1 fixture");
                assert_eq!(info.params.bit_depth, u32::from(depth), "AV1 fixture depth");
                assert!(
                    !info.params.mono_chrome
                        && !info.params.chroma_subsampling_x
                        && !info.params.chroma_subsampling_y,
                    "AV1 Profile 1 fixture is 4:4:4"
                );
                assert!(
                    av1_capacity(&info.params).is_ok(),
                    "AV1 Profile 1 packed 4:4:4 admits at session open"
                );
                assert_eq!(
                    decode_output_format(Codec::Av1, depth, true).ok(),
                    Some(format),
                    "AV1 Profile 1 heap format by depth"
                );
            }
        }

        /// NEVER RUN on this host (see the H.264 gate): the packed 4:4:4 HEVC
        /// equivalent for the Main-444 fixture's first access unit. The session
        /// must lease AYUV (asserted — never NV12) and the readback at the coded
        /// extent must be non-zero.
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_decode_first_hevc_main444_au_readback() {
            use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_AYUV;
            let clip = crate::mp4::read(HEVC_MAIN444_CLIP).expect("Main-444 HEVC clip");
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::HevcParser::new();
            let info = parser.parse_access_unit(au).expect("first AU parses");
            assert_eq!(info.params.chroma_format_idc, 3, "Main-444 fixture");
            assert_eq!(
                (
                    info.params.bit_depth_luma_minus8,
                    info.params.bit_depth_chroma_minus8
                ),
                (0, 0),
                "8-bit fixture"
            );
            let mut session =
                Session::open_hevc(&info.params).expect("adapter 0 D3D12VA HEVC session");
            let lease = session
                .decode_picture_hevc(au, &info)
                .expect("decode first AU")
                .expect("the IDR is marked for output");
            assert_eq!(
                lease.format().0,
                DXGI_FORMAT_AYUV.0,
                "8-bit HEVC 444 leases AYUV, never NV12"
            );
            session.wait(lease.fence_value()).expect("decode fence");
            assert_lease_readback(&session, &lease);
        }

        /// NEVER RUN on this host (see the H.264 gate): the packed 4:4:4 10-bit
        /// HEVC equivalent for the Main10-444 fixture's first access unit. The
        /// session must lease Y410 (asserted — never P010/NV12).
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_decode_first_hevc_main444_10bit_au_readback() {
            use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_Y410;
            let clip = crate::mp4::read(HEVC_MAIN444_10BIT_CLIP).expect("Main10-444 HEVC clip");
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::HevcParser::new();
            let info = parser.parse_access_unit(au).expect("first AU parses");
            assert_eq!(info.params.chroma_format_idc, 3, "Main10-444 fixture");
            assert_eq!(
                (
                    info.params.bit_depth_luma_minus8,
                    info.params.bit_depth_chroma_minus8
                ),
                (2, 2),
                "10-bit fixture"
            );
            let mut session =
                Session::open_hevc(&info.params).expect("adapter 0 D3D12VA HEVC session");
            let lease = session
                .decode_picture_hevc(au, &info)
                .expect("decode first AU")
                .expect("the IDR is marked for output");
            assert_eq!(
                lease.format().0,
                DXGI_FORMAT_Y410.0,
                "10-bit HEVC 444 leases Y410, never P010"
            );
            session.wait(lease.fence_value()).expect("decode fence");
            assert_lease_readback(&session, &lease);
        }

        /// NEVER RUN on this host (see the H.264 gate): the AV1 Profile 1 packed
        /// 4:4:4 equivalent for the fixture's first access unit. The session must
        /// lease AYUV (asserted — never NV12).
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_decode_first_av1_profile1_au_readback() {
            use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_AYUV;
            let clip = crate::mp4::read(AV1_PROFILE1_CLIP).expect("Profile 1 AV1 clip");
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::Av1Parser::new();
            let info = parser.parse_access_unit(au).expect("first AU parses");
            assert_eq!(info.params.seq_profile, 1, "Profile 1 fixture");
            assert_eq!(info.params.bit_depth, 8, "8-bit fixture");
            let mut session =
                Session::open_av1(&info.params).expect("adapter 0 D3D12VA AV1 session");
            let lease = session
                .decode_picture_av1(au, &info)
                .expect("decode first AU")
                .expect("the first AU is shown");
            assert_eq!(
                lease.format().0,
                DXGI_FORMAT_AYUV.0,
                "8-bit AV1 Profile 1 leases AYUV, never NV12"
            );
            session.wait(lease.fence_value()).expect("decode fence");
            assert_lease_readback(&session, &lease);
        }

        /// NEVER RUN on this host (see the H.264 gate): the AV1 Profile 1 packed
        /// 4:4:4 10-bit equivalent. The session must lease Y410 (asserted).
        #[test]
        #[ignore = "GPU decode: run only on a known-good host, never the AMD Windows build host"]
        fn gpu_decode_first_av1_profile1_10bit_au_readback() {
            use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_Y410;
            let clip = crate::mp4::read(AV1_PROFILE1_10BIT_CLIP).expect("Profile 1 AV1 clip");
            let au = &clip.samples[0];
            let mut parser = crate::native_decode::Av1Parser::new();
            let info = parser.parse_access_unit(au).expect("first AU parses");
            assert_eq!(info.params.seq_profile, 1, "Profile 1 fixture");
            assert_eq!(info.params.bit_depth, 10, "10-bit fixture");
            let mut session =
                Session::open_av1(&info.params).expect("adapter 0 D3D12VA AV1 session");
            let lease = session
                .decode_picture_av1(au, &info)
                .expect("decode first AU")
                .expect("the first AU is shown");
            assert_eq!(
                lease.format().0,
                DXGI_FORMAT_Y410.0,
                "10-bit AV1 Profile 1 leases Y410, never P010"
            );
            session.wait(lease.fence_value()).expect("decode fence");
            assert_lease_readback(&session, &lease);
        }
    }
}

#[cfg(windows)]
pub use session_impl::SessionDevice;
#[cfg(all(windows, test))]
pub(crate) use session_impl::read_planes;
#[cfg(windows)]
pub use session_impl::{OutputLease, Probe, Session, probe_support};

#[cfg(test)]
#[path = "d3d12_decode_tests.rs"]
mod tests;

#[cfg(test)]
mod cdef_and_barrier_tests {
    use super::*;

    #[test]
    fn av1_cdef_unexpands_cros_codecs_secondary_strength_four_to_coded_three() {
        let clip = crate::mp4::read(crate::latency_bench::AV1_CLIP).expect("bundled AV1 clip");
        let mut parser = crate::native_decode::Av1Parser::new();
        let mut info = parser
            .parse_access_unit(&clip.samples[0])
            .expect("first AV1 AU parses");
        info.frame.cdef.cdef_damping = 5;
        info.frame.cdef.cdef_bits = 2;
        info.frame.cdef.cdef_y_pri_strength = [15, 7, 3, 0, 12, 1, 2, 4];
        info.frame.cdef.cdef_y_sec_strength = [4, 2, 1, 0, 4, 3, 0, 4];
        info.frame.cdef.cdef_uv_pri_strength = [8, 6, 4, 2, 1, 0, 9, 10];
        info.frame.cdef.cdef_uv_sec_strength = [4, 4, 2, 1, 0, 4, 1, 2];

        let mirror = Av1SlotMirror::new(8);
        let ref_sizes = vec![(info.frame.frame_width, info.frame.frame_height); 8];
        let pic = build_av1_pic_params(&info, &mirror, &ref_sizes, 0)
            .expect("expanded secondary CDEF strength 4 must pack as coded 3");
        let y_strengths = pic.cdef.y_strengths;
        let uv_strengths = pic.cdef.uv_strengths;
        assert_eq!(y_strengths[0], 15 | (3 << 6));
        assert_eq!(y_strengths[1], 7 | (2 << 6));
        assert_eq!(y_strengths[2], 3 | (1 << 6));
        assert_eq!(y_strengths[3], 0);
        assert_eq!(y_strengths[4], 12 | (3 << 6));
        assert_eq!(y_strengths[5], 1 | (3 << 6));
        assert_eq!(uv_strengths[0], 8 | (3 << 6));
        assert_eq!(uv_strengths[1], 6 | (3 << 6));
        assert_eq!(uv_strengths[5], 3 << 6);

        // Out-of-range secondary (> 4) and primary (> 0x3F) still fail visibly.
        let mut bad_sec = info.clone();
        bad_sec.frame.cdef.cdef_y_sec_strength[0] = 5;
        assert!(matches!(
            build_av1_pic_params(&bad_sec, &mirror, &ref_sizes, 0),
            Err(D3d12DecodeError::BadParams(_))
        ));
        let mut bad_pri = info;
        bad_pri.frame.cdef.cdef_uv_pri_strength[0] = 0x40;
        assert!(matches!(
            build_av1_pic_params(&bad_pri, &mirror, &ref_sizes, 0),
            Err(D3d12DecodeError::BadParams(_))
        ));
    }

    #[test]
    fn barrier_slot_planner_deduplicates_skips_output_and_omits_pool_refs_in_reference_only_mode() {
        let mut out = Vec::new();
        // Repeated AV1 reference slots and a self-reference to `output_index` (2) collapse cleanly.
        pool_reference_barrier_slots(&[0, 2, 0, 5, 5, 1, 2], 2, false, &mut out);
        assert_eq!(out, vec![0, 5, 1]);

        // In reference-only mode, `resources[slot]` has zero reference barriers (only `output_index`
        // is transitioned as pOutputTexture2D); shadow textures still take the deduplicated list.
        pool_reference_barrier_slots(&[0, 2, 0, 5, 5, 1, 2], 2, true, &mut out);
        assert!(out.is_empty());

        unique_reference_slots(&[0, 2, 0, 5, 5, 1, 2], 2, &mut out);
        assert_eq!(out, vec![0, 5, 1]);
    }
}
