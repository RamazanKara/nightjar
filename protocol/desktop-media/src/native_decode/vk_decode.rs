//! Phase 2 of the native FFmpeg-free desktop decoders (`docs/designs/30-native-desktop-decoders.md`):
//! a standalone native H.264 Vulkan Video decode session (`VK_KHR_video_decode_queue` +
//! `VK_KHR_video_decode_h264`) fed by Phase 1's `native_decode` parser/DPB. It proves the
//! zero-copy shape — DPB images plus distinct output images (or coincident DPB output) created
//! `MUTABLE_FORMAT | EXTENDED_USAGE` with `VIDEO_DECODE_DST | SAMPLED` usage, sampled in place
//! by the presenter's Vulkan sampling — and decodes the bundled clip's access units through
//! timeline-semaphore submits on the video queue.
//!
//! The pipeline rung (`stream::pipeline::vk_direct`) opens sessions on the renderer's own
//! device through [`Session::open_on_device`] (the presenter samples the leased images
//! there); [`Session::open`] (a session-owned device) remains for the `#[ignore]` GPU
//! verification test at the bottom of this file. WARNING: that test crashed the HOMEPC (7900 XT,
//! Windows Vulkan) host repeatedly on 2026-12-11 (machine restarts during the run) — do not
//! run it there until the driver is fixed; prefer a Linux RADV host (NUC) for the first run.
//! Unsupported extensions/capabilities are typed
//! [`VkDecodeError::Unsupported`] values with the reason (and, for capability queries, the
//! verbatim caps) in the message — never a silent fall-through to a CPU decoder.

use std::ffi::CStr;
use std::fmt;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ash::vk::{self};
use vk::native::{
    StdVideoDecodeH264PictureInfo, StdVideoDecodeH264PictureInfoFlags,
    StdVideoDecodeH264ReferenceInfo, StdVideoDecodeH264ReferenceInfoFlags, StdVideoH264PpsFlags,
    StdVideoH264ScalingLists, StdVideoH264SequenceParameterSet,
    StdVideoH264SequenceParameterSetVui, StdVideoH264SpsFlags, StdVideoH264SpsVuiFlags,
};

use super::dpb::{Dpb, DpbError, RefFrame, RefList};
use super::types::{CodecParams, ParseError, PictureInfo, SliceKind};
use super::vk_common::{
    self, OpenedSource, OpenedVideoDevice, OwnedOpenGuard, SessionCore, SessionOpenCoreSpec,
    SubmitScratch,
};
use crate::media::{Finish, Finished};

/// Device extensions the probe requires, in `vk::String` order of the enable list.
const EXTENSIONS: [&CStr; 3] = [
    c"VK_KHR_video_queue",
    c"VK_KHR_video_decode_queue",
    c"VK_KHR_video_decode_h264",
];
/// The two-plane 8-bit 4:2:0 format FFmpeg's Vulkan pictures use and the presenter samples.
pub(super) const PREFERRED_FORMAT: vk::Format = vk::Format::G8_B8R8_2PLANE_420_UNORM;
/// The two-plane 10-bit 4:2:0 format of the parameters' depth: the same constant FFmpeg's
/// Vulkan pictures use (`vulkan_video::device::picture_format(true, false)`) and the
/// presenter samples as `R16`/`R16G16` planes.
pub(super) const PREFERRED_FORMAT_10BIT: vk::Format =
    vk::Format::G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16;
/// The two-plane 8-bit 4:4:4 format (`VK_EXT_ycbcr_2plane_444_formats`, folded into
/// Vulkan core and ash 0.38 as `G8_B8R8_2PLANE_444_UNORM`): the same constant FFmpeg's
/// Vulkan pictures use (`vulkan_video::device::picture_format(false, true)`) and the
/// presenter samples as full-resolution `R8`/`R8G8` planes. HEVC/AV1 4:4:4 sessions
/// pick it when the probed profile says 4:4:4; true 3-plane 4:4:4 driver formats are
/// never picked (the presenter has no third plane to sample them through).
pub(super) const PREFERRED_FORMAT_444: vk::Format = vk::Format::G8_B8R8_2PLANE_444_UNORM;
/// The two-plane 10-bit 4:4:4 format (`G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16`, the
/// presenter-side `picture_format(true, true)` constant), sampled as `R16`/`R16G16`.
pub(super) const PREFERRED_FORMAT_444_10BIT: vk::Format =
    vk::Format::G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16;

/// Cap on DPB slots an H.264/AV1 session opens with, below any driver's advertised
/// maximum: distinct output images are `slots + 2`, and the presenter's texture wrap
/// cache holds at most 64 images (`WRAPPED_LIMIT` in `vulkan_video/sample.rs`) with
/// native cache entries never evicted, so 60 slots leave outputs at 62 — strictly
/// below the wrap limit instead of exactly at it.
pub(super) const MAX_DPB_SLOTS: u32 = 60;

/// The session slot count a driver advertising `probe_max` DPB slots permits:
/// at least one, at most [`MAX_DPB_SLOTS`].
pub(super) fn dpb_slot_cap(probe_max: u32) -> u32 {
    probe_max.clamp(1, MAX_DPB_SLOTS)
}

/// Distinct output images a `slots`-slot session creates while `held` pictures may be outside
/// the decoder, waiting to be shown or on the screen: those and the one being decoded, at least
/// `slots + 2`, and never more than the presenter wraps (see [`MAX_DPB_SLOTS`]).
pub(super) fn output_image_count(slots: u32, held: u32) -> u32 {
    (slots + 2)
        .max(held.saturating_add(1))
        .min(MAX_DPB_SLOTS + 2)
}

/// Whether the DPB must be one layered image (`arrayLayers = maxDpbSlots`, one
/// 2D-array view, `baseArrayLayer = slot` per picture resource): exactly
/// FFmpeg's `layered_dpb` decision (`libavcodec/vulkan_decode.c:1046-1048` in
/// master: a dedicated DPB (`DPB_AND_OUTPUT_DISTINCT`) without
/// `VK_VIDEO_CAPABILITY_SEPARATE_REFERENCE_IMAGES_BIT_KHR`). A coincide-only
/// device never layers (FFmpeg forces `layered_dpb = 0` there).
pub(super) fn layered_dpb_required(
    capability_flags: vk::VideoCapabilityFlagsKHR,
    decode_flags: vk::VideoDecodeCapabilityFlagsKHR,
) -> bool {
    decode_flags.contains(vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_DISTINCT)
        && !capability_flags.contains(vk::VideoCapabilityFlagsKHR::SEPARATE_REFERENCE_IMAGES)
}

/// `value` rounded up to `alignment` (alignment 0 reads as 1), for sizing the
/// bitstream allocation to `minBitstreamBufferSizeAlignment` (FFmpeg aligns
/// the range the same way, `libavcodec/vulkan_decode.c:461-462`).
pub(super) fn align_up_usize(value: usize, alignment: usize) -> Option<usize> {
    let alignment = alignment.max(1);
    value
        .checked_add(alignment - 1)
        .map(|padded| padded / alignment * alignment)
}

/// Whether the SPS `level_idc` (in `StdVideo` units) exceeds the decoder
/// caps' `codec_max_level_idc` (FFmpeg refuses the same comparison,
/// `libavcodec/vulkan_decode.c:1026-1028`). An unmapped level reports false
/// here: `OwnedStdParams::build` refuses it as `BadParams` instead.
pub(super) fn h264_level_exceeds_caps(level_idc: u32, codec_max_level_idc: u32) -> bool {
    std_level_idc(level_idc).is_some_and(|level| level > codec_max_level_idc)
}

/// The POC-cycle contract the SPS std struct needs: when the cycle length is
/// nonzero, exactly that many `offset_for_ref_frame` entries must ride along
/// (a null/short array with a nonzero cycle is invalid input to the driver).
pub(super) fn poc_offsets_valid(cycle: u32, poc_offsets_len: usize) -> bool {
    cycle == 0 || poc_offsets_len == cycle as usize
}

/// Whether a distinct DPB format's optimal-tiling features carry
/// `VIDEO_DECODE_DPB_KHR`. Distinct-mode DPB images are created with
/// `VK_IMAGE_USAGE_VIDEO_DECODE_DPB_BIT_KHR` only (never `VIDEO_DECODE_DST`,
/// since `OutputMode::Coincide` is refused before this check), so Vulkan
/// VUID-08333 / VUID-08334 requires only `VIDEO_DECODE_DPB_KHR` here.
pub(super) fn dpb_format_features_ok(features: vk::FormatFeatureFlags) -> bool {
    features.contains(vk::FormatFeatureFlags::VIDEO_DECODE_DPB_KHR)
}

/// Whether an output format's optimal-tiling features carry the decode
/// output feature every distinct output image is created with.
pub(super) fn output_format_features_ok(features: vk::FormatFeatureFlags) -> bool {
    features.contains(vk::FormatFeatureFlags::VIDEO_DECODE_OUTPUT_KHR)
}

/// Output image usage with `STORAGE` added when the picked format's features
/// allow it (FFmpeg always sets `VK_IMAGE_USAGE_STORAGE_BIT` on its decode
/// output usage, `libavcodec/vulkan_decode.c:1241-1243`).
pub(super) fn output_usage_with_storage(
    base: vk::ImageUsageFlags,
    features: vk::FormatFeatureFlags,
) -> vk::ImageUsageFlags {
    if features.contains(vk::FormatFeatureFlags::STORAGE_IMAGE) {
        base | vk::ImageUsageFlags::STORAGE
    } else {
        base
    }
}

/// Image usage the DPB format probe asks for: `VIDEO_DECODE_DPB` alone.
/// FFmpeg probes its dedicated-DPB format with exactly this usage
/// (`libavcodec/vulkan_decode.c:1050-1051` in master) and creates the DPB
/// images with it (`libavcodec/vulkan_decode.c:1406-1407`); a combined
/// `DPB | DST` query is refused with
/// `ERROR_IMAGE_USAGE_NOT_SUPPORTED_KHR` by drivers whose formats support
/// the two usages individually (observed on AMD). Distinct DPB images only
/// require `VIDEO_DECODE_DPB_KHR` (see [`dpb_format_features_ok`]).
pub(super) fn dpb_format_query_usage() -> vk::ImageUsageFlags {
    vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR
}

/// Image usage the distinct-output format probe asks for: the decode
/// destination plus the transfer-out and sampled bits the output images are
/// created with and sampled through. Queried separately from the DPB usage
/// (see [`dpb_format_query_usage`]); `STORAGE` joins the output image usage
/// only when the picked format's features allow it
/// ([`output_usage_with_storage`]), never via this query.
pub(super) fn output_format_query_usage() -> vk::ImageUsageFlags {
    vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::SAMPLED
}

/// Image usage the coincident format probe asks for: one image serves as
/// DPB, decode destination, transfer source and sampled picture at once —
/// exactly FFmpeg's non-dedicated probe query
/// (`libavcodec/vulkan_decode.c:1052-1056` in master).
pub(super) fn coincide_format_query_usage() -> vk::ImageUsageFlags {
    dpb_format_query_usage() | output_format_query_usage()
}

/// Whether a format-query failure is the driver's refusal of the requested
/// image usage for this profile: it degrades to "no format for that role"
/// (the role stays unfilled and the mode is refused as unsupported when the
/// role is required), instead of aborting the whole probe. Every other
/// error still surfaces verbatim.
pub(super) fn format_query_usage_not_supported(error: &VkDecodeError) -> bool {
    matches!(
        error,
        VkDecodeError::Vulkan(vk::Result::ERROR_IMAGE_USAGE_NOT_SUPPORTED_KHR)
    )
}

/// Picks the first video-decode queue family that supports `operation`, has `queueCount > 0`,
/// and is present in SDL's created `enabled_mask` bitmask (`1 << family_index`), avoiding
/// `VUID-vkGetDeviceQueue-queueFamilyIndex-00384` on devices with multiple video families.
///
/// # Safety
/// `physical` must belong to `instance`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) unsafe fn pick_enabled_decode_family(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    operation: vk::VideoCodecOperationFlagsKHR,
    enabled_mask: u32,
) -> Option<u32> {
    // SAFETY: Caller guarantees `physical` belongs to `instance`.
    let families = unsafe { queue_families(instance, physical) };
    families
        .iter()
        .enumerate()
        .find(|&(index, &(flags, caps, count))| {
            index < 32
                && (enabled_mask & (1u32 << index)) != 0
                && count > 0
                && flags.contains(vk::QueueFlags::VIDEO_DECODE_KHR)
                && caps.contains(operation)
        })
        .map(|(index, _)| index as u32)
}

/// The first queue family decoding `operation` with a nonzero queue count
/// (a family advertising zero queues can never carry a submit). Pure over
/// the `(flags, operations, queue_count)` triples `queue_families` returns.
pub(super) fn pick_decode_family(
    families: &[(vk::QueueFlags, vk::VideoCodecOperationFlagsKHR, u32)],
    operation: vk::VideoCodecOperationFlagsKHR,
) -> Option<u32> {
    families
        .iter()
        .enumerate()
        .find_map(|(index, &(flags, caps, count))| {
            (count > 0
                && flags.contains(vk::QueueFlags::VIDEO_DECODE_KHR)
                && caps.contains(operation))
            .then_some(index as u32)
        })
}

/// Rounds `coded` UP to the driver's `pictureAccessGranularity` per dimension
/// (granularity 0 reads as 1) and verifies the result lies within the probed
/// coded-extent range, refusing visibly otherwise. The session's
/// `maxCodedExtent`, every picture image extent and every picture resource's
/// `codedExtent` use this rounded extent (see `Session::coded`); the display
/// size (after SPS cropping) is untouched.
fn align_coded_extent(
    coded: &vk::Extent2D,
    granularity: &vk::Extent2D,
    min_coded: &vk::Extent2D,
    max_coded: &vk::Extent2D,
) -> Result<vk::Extent2D> {
    let round_up = |dimension: u32, step: u32| -> Result<u32> {
        let step = step.max(1);
        let padded = dimension
            .checked_add(step - 1)
            .ok_or(VkDecodeError::Overflow)?;
        Ok(padded / step * step)
    };
    let aligned = vk::Extent2D {
        width: round_up(coded.width, granularity.width)?,
        height: round_up(coded.height, granularity.height)?,
    };
    if aligned.width < min_coded.width
        || aligned.height < min_coded.height
        || aligned.width > max_coded.width
        || aligned.height > max_coded.height
    {
        return unsupported(format!(
            "coded extent {}x{} aligned up to the driver's {}x{} granularity is {}x{}, \
             outside its coded extent range {}x{}..{}x{}",
            coded.width,
            coded.height,
            granularity.width.max(1),
            granularity.height.max(1),
            aligned.width,
            aligned.height,
            min_coded.width,
            min_coded.height,
            max_coded.width,
            max_coded.height,
        ));
    }
    Ok(aligned)
}

/// Whether `format` is a 10-bit two-plane format ([`PREFERRED_FORMAT_10BIT`] 4:2:0 or
/// [`PREFERRED_FORMAT_444_10BIT`] 4:4:4): both store 10-bit samples in the high bits of
/// 16-bit words, so the plane-0 staging helpers below treat them alike.
pub(super) fn ten_bit_two_plane_format(format: vk::Format) -> bool {
    format == PREFERRED_FORMAT_10BIT || format == PREFERRED_FORMAT_444_10BIT
}

/// Bytes per luma sample of a two-plane 4:2:0 picture of `format`'s depth (16-bit words,
/// samples in the high bits, for the 10-bit format; bytes for the 8-bit one).
pub(super) fn plane0_bytes_per_sample(format: vk::Format) -> usize {
    if ten_bit_two_plane_format(format) {
        2
    } else {
        1
    }
}

/// The single-plane staging format a copy of `plane` of a 4:2:0 picture of `format`'s depth
/// lands in: 16-bit samples for 10-bit, bytes for 8-bit, one for luma and a pair for chroma
/// (the plane formats the copy path and the presenter's probe use).
pub(super) fn plane_staging_format(format: vk::Format, plane: usize) -> vk::Format {
    match (ten_bit_two_plane_format(format), plane) {
        (true, 0) => vk::Format::R16_UNORM,
        (true, _) => vk::Format::R16G16_UNORM,
        (false, 0) => vk::Format::R8_UNORM,
        (false, _) => vk::Format::R8G8_UNORM,
    }
}
/// Per-picture timeline wait, matching the verification gate's bound.
pub(super) const WAIT: Duration = Duration::from_secs(5);

/// Depth of the fully-async decode ring: command buffer + fence + bitstream
/// buffer per slot, so up to this many decode submits may be in flight on the
/// GPU while the CPU acknowledges each submit and moves on. A slot is only
/// re-recorded (or its bitstream buffer overwritten) after its fence has been
/// waited at ring wrap — the single bounded CPU wait left on the submit path.
pub(super) const DECODE_RING_DEPTH: usize = 3;

/// One slot of the async decode ring: everything one in-flight decode submit
/// touches that the next submit must not overwrite until its fence signals —
/// the recorded command buffer, its submission fence, and the mapped
/// bitstream staging buffer the GPU reads while decoding.
pub(super) struct DecodeRingSlot {
    pub(super) commands: vk::CommandBuffer,
    pub(super) fence: vk::Fence,
    pub(super) bitstream_buffer: vk::Buffer,
    pub(super) bitstream_memory: vk::DeviceMemory,
    pub(super) bitstream_mapped: *mut u8,
}

/// Pure in-flight accounting for the async decode ring, shared by the three
/// codec sessions (their submit plumbing mirrors each other): which ring slot
/// the next submit takes, which submits are still outstanding (oldest first,
/// with the slot each used), and how many submits the GPU has *confirmed*
/// complete (their fences signalled, probed non-blockingly at submit entry).
/// `confirmed` is what pipeline stall accounting keys off: a submit returning
/// no longer proves the GPU finished anything.
#[derive(Debug, Default)]
pub(super) struct RingTracker {
    next_slot: usize,
    confirmed: u64,
    outstanding: std::collections::VecDeque<(u64, usize)>,
}

impl RingTracker {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Submits the GPU has confirmed complete so far.
    pub(super) fn confirmed(&self) -> u64 {
        self.confirmed
    }

    /// Submits recorded but not yet fence-confirmed.
    pub(super) fn outstanding_len(&self) -> usize {
        self.outstanding.len()
    }

    /// Whether `Session::drop` must wait on the timeline semaphore or auxiliary fence.
    pub(super) fn drop_should_wait_timeline(signalled: u64) -> bool {
        signalled > 0
    }

    /// The ring slot the next submit takes.
    pub(super) fn next_slot(&self) -> usize {
        self.next_slot
    }

    /// The oldest outstanding `(timeline value, ring slot)`, if any.
    pub(super) fn front(&self) -> Option<(u64, usize)> {
        self.outstanding.front().copied()
    }

    /// Zero-allocation iterator over the ring slots of every outstanding submit, oldest first
    /// (the order their fences must be probed in).
    pub(super) fn outstanding_slots_iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.outstanding.iter().map(|&(_, slot)| slot)
    }

    /// The ring slots of every outstanding submit, oldest first (the order
    /// their fences must be probed in).
    #[cfg(test)]
    pub(super) fn outstanding_slots(&self) -> Vec<usize> {
        self.outstanding_slots_iter().collect()
    }

    /// Records one acknowledged submit (its timeline `value` on ring `slot`):
    /// the ring advances to the following slot.
    pub(super) fn record_submit(&mut self, value: u64, slot: usize) {
        self.outstanding.push_back((value, slot));
        self.next_slot = (slot + 1) % DECODE_RING_DEPTH;
    }

    /// Advances the confirmed count over the longest signalled prefix of
    /// `statuses` (one entry per outstanding submit, oldest first): an
    /// un-signalled fence stops the advance even if a later fence already
    /// signalled, because submits on one queue complete in order and anything
    /// past the gap is not yet provably finished. Returns the new count.
    pub(super) fn advance(&mut self, statuses: &[bool]) -> u64 {
        for &signalled in statuses {
            if !signalled {
                break;
            }
            self.outstanding.pop_front();
            self.confirmed += 1;
        }
        self.confirmed
    }
}

/// Allocates the async decode ring on `pool`: `DECODE_RING_DEPTH` command
/// buffers and fences plus one bitstream buffer per slot (slot 0 reuses
/// `legacy_bitstream`, made at open). On any failure every handle allocated
/// here — the legacy bitstream included — is destroyed before the error
/// returns, so the caller retains nothing it cannot account for.
///
/// # Safety
/// `device`/`pool`/`mem_props` must belong together; the returned slots are
/// freed by the owning session's `Drop`.
pub(super) unsafe fn make_decode_ring(
    device: &ash::Device,
    pool: vk::CommandPool,
    mem_props: &vk::PhysicalDeviceMemoryProperties,
    profile: &vk::VideoProfileInfoKHR<'_>,
    bitstream_capacity: usize,
    legacy_bitstream: (vk::Buffer, vk::DeviceMemory, *mut u8),
) -> Result<Vec<DecodeRingSlot>> {
    // SAFETY: Caller guarantees the device/pool/mem_props pairing.
    unsafe {
        let destroy_bitstream = |buffer: vk::Buffer, memory: vk::DeviceMemory, mapped: *mut u8| {
            if !mapped.is_null() {
                device.unmap_memory(memory);
            }
            if buffer != vk::Buffer::null() {
                device.destroy_buffer(buffer, None);
            }
            if memory != vk::DeviceMemory::null() {
                device.free_memory(memory, None);
            }
        };
        let commands = match device.allocate_command_buffers(
            &vk::CommandBufferAllocateInfo::default()
                .command_pool(pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(DECODE_RING_DEPTH as u32),
        ) {
            Ok(buffers) if buffers.len() == DECODE_RING_DEPTH => buffers,
            Ok(_) => {
                let (buffer, memory, mapped) = legacy_bitstream;
                destroy_bitstream(buffer, memory, mapped);
                return Err(VkDecodeError::Unsupported(
                    "the driver allocated fewer command buffers than the decode ring needs".into(),
                ));
            }
            Err(e) => {
                let (buffer, memory, mapped) = legacy_bitstream;
                destroy_bitstream(buffer, memory, mapped);
                return Err(VkDecodeError::Vulkan(e));
            }
        };
        let mut fences: Vec<vk::Fence> = Vec::with_capacity(DECODE_RING_DEPTH);
        let mut failure: Option<VkDecodeError> = None;
        for _ in 0..DECODE_RING_DEPTH {
            match device.create_fence(&vk::FenceCreateInfo::default(), None) {
                Ok(fence) => fences.push(fence),
                Err(e) => {
                    failure = Some(VkDecodeError::Vulkan(e));
                    break;
                }
            }
        }
        let mut bitstreams: Vec<(vk::Buffer, vk::DeviceMemory, *mut u8)> =
            Vec::with_capacity(DECODE_RING_DEPTH - 1);
        if failure.is_none() {
            for _ in 1..DECODE_RING_DEPTH {
                match make_bitstream_buffer(device, mem_props, profile, bitstream_capacity) {
                    Ok(bitstream) => bitstreams.push(bitstream),
                    Err(e) => {
                        failure = Some(e);
                        break;
                    }
                }
            }
        }
        if let Some(error) = failure {
            for (buffer, memory, mapped) in bitstreams {
                destroy_bitstream(buffer, memory, mapped);
            }
            let (buffer, memory, mapped) = legacy_bitstream;
            destroy_bitstream(buffer, memory, mapped);
            for fence in fences {
                device.destroy_fence(fence, None);
            }
            device.free_command_buffers(pool, &commands);
            return Err(error);
        }
        let (buffer0, memory0, mapped0) = legacy_bitstream;
        let mut slots = Vec::with_capacity(DECODE_RING_DEPTH);
        slots.push(DecodeRingSlot {
            commands: commands[0],
            fence: fences[0],
            bitstream_buffer: buffer0,
            bitstream_memory: memory0,
            bitstream_mapped: mapped0,
        });
        for index in 1..DECODE_RING_DEPTH {
            let (buffer, memory, mapped) = bitstreams[index - 1];
            slots.push(DecodeRingSlot {
                commands: commands[index],
                fence: fences[index],
                bitstream_buffer: buffer,
                bitstream_memory: memory,
                bitstream_mapped: mapped,
            });
        }
        Ok(slots)
    }
}

/// Why a Vulkan Video session could not be opened or a picture could not be decoded.
#[derive(Debug)]
pub enum VkDecodeError {
    /// The loader, device, extension set or capability flags do not offer this session; the
    /// message names what is missing (capability lines are logged verbatim by the probe).
    Unsupported(String),
    /// A Vulkan call failed.
    Vulkan(vk::Result),
    /// The access unit did not parse (Phase 1 parser).
    Parse(ParseError),
    /// The software DPB could not place the picture.
    Dpb(DpbError),
    /// Session parameters this phase refuses (non-H.264, not 8-/10-bit 4:2:0).
    BadParams(&'static str),
    /// The picture's parameter-set identity differs from the session's open-time
    /// set (new SPS/PPS ids, or new contents under the same ids): a fresh session
    /// would accept this picture. Kept distinct from [`Self::BadParams`] so the
    /// pipeline can classify a rebuild without matching on the message text;
    /// the Display text is the same refusal wording `BadParams` carried.
    ParameterChange(&'static str),
    /// Every output image is leased to a presenter-held picture: decoding this access unit
    /// would overwrite a picture still on screen, so the caller drops it and retries with the
    /// next one (the pipeline's replaced-count semantics). Nothing was decoded or marked in
    /// the DPB.
    PipelineFull,
    /// The timeline semaphore did not reach the picture's value within [`WAIT`].
    Timeout,
    /// The submission fence did not signal within [`WAIT`] (the GPU work itself stalled).
    FenceTimeout,
    /// A size computation overflowed.
    Overflow,
    /// The DPB's protected allocation found no safe victim for the current
    /// picture (every slot is a listed, long-term or MMCO-named reference, or
    /// the pool is pinned): `apply_picture` refused with `Exhausted` before
    /// mutating anything, so this is fatal to the session (the pipeline falls
    /// back visibly) and is returned before any DPB mutation or GPU submit;
    /// see `apply_picture_guarded`.
    ReferenceEvicted,
}

impl fmt::Display for VkDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(why) => write!(f, "unsupported: {why}"),
            Self::Vulkan(result) => write!(f, "Vulkan call failed: {result}"),
            Self::Parse(error) => write!(f, "access unit parse failed: {error}"),
            Self::Dpb(error) => write!(f, "DPB placement failed: {error}"),
            Self::BadParams(why) | Self::ParameterChange(why) => {
                write!(f, "session parameters refused: {why}")
            }
            Self::PipelineFull => {
                write!(f, "every output image is leased to a shown picture")
            }
            Self::Timeout => write!(f, "timeline semaphore wait timed out after {WAIT:?}"),
            Self::FenceTimeout => write!(f, "submission fence wait timed out after {WAIT:?}"),
            Self::Overflow => write!(f, "size computation overflowed"),
            Self::ReferenceEvicted => write!(
                f,
                "DPB allocation has no safe victim for the current picture \
                 (refusing before any mutation or submission)"
            ),
        }
    }
}

impl std::error::Error for VkDecodeError {}

impl From<vk::Result> for VkDecodeError {
    fn from(result: vk::Result) -> Self {
        Self::Vulkan(result)
    }
}

impl From<ParseError> for VkDecodeError {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

impl From<DpbError> for VkDecodeError {
    fn from(error: DpbError) -> Self {
        Self::Dpb(error)
    }
}

type Result<T> = std::result::Result<T, VkDecodeError>;

pub(super) fn unsupported<T>(why: impl Into<String>) -> Result<T> {
    Err(VkDecodeError::Unsupported(why.into()))
}

/// The session parameters every open checks first: H.264, 8- or 10-bit 4:2:0 at one depth
/// for luma and chroma, the SPS/PPS ids the session parameters carry, the coded extent the
/// picture pools are made at, and the frame-number width the software DPB is sized with.
fn open_params(params: &CodecParams) -> Result<(u8, u8, vk::Extent2D, u32)> {
    if params.codec != super::types::Codec::H264 {
        return Err(VkDecodeError::BadParams(
            "only H.264 sessions open in Phase 2",
        ));
    }
    let depth_ok = matches!(
        (params.bit_depth_luma, params.bit_depth_chroma),
        (8, 8) | (10, 10)
    );
    if params.chroma_format_idc != 1 || !depth_ok {
        return Err(VkDecodeError::BadParams(
            "only 8- or 10-bit 4:2:0 H.264 opens in Phase 2 \
             (one depth for luma and chroma; other depths and chroma are refused here)",
        ));
    }
    let h264 = params.h264.as_ref().ok_or(VkDecodeError::BadParams(
        "H.264 session parameters are missing",
    ))?;
    // The picture info this session builds carries no field flags (a progressive
    // frame picture has both clear), so field-coded streams are refused visibly
    // rather than decoded with frame semantics.
    if !h264.frame_mbs_only_flag || h264.mb_adaptive_frame_field_flag {
        return Err(VkDecodeError::BadParams(
            "only progressive frame H.264 opens in Phase 2 (field/MBAFF coding is refused)",
        ));
    }
    if params.is_full_baseline() {
        return Err(VkDecodeError::BadParams(
            "of H.264 Baseline only the constrained subset opens",
        ));
    }
    Ok((
        h264.sps_id,
        h264.pps_id,
        vk::Extent2D {
            width: params.coded_width,
            height: params.coded_height,
        },
        u32::from(h264.log2_max_frame_num_minus4),
    ))
}

/// Whether decoded pictures land in their own images (`Distinct`) or in their DPB slot image
/// (`Coincide`, `VK_VIDEO_DECODE_CAPABILITY_DPB_AND_OUTPUT_COINCIDE_BIT_KHR`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputMode {
    /// `dstPictureResource` is a separate output image; the DPB slot holds the reference copy.
    Distinct,
    /// `dstPictureResource` is the picture's DPB slot image itself.
    Coincide,
}

impl fmt::Display for OutputMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Distinct => write!(f, "distinct output images"),
            Self::Coincide => write!(f, "DPB-and-output coincide"),
        }
    }
}

/// Who owns the Vulkan instance and logical device a [`Session`] decodes on: its own
/// (created by [`Session::open`], destroyed in `Drop`) or the caller's renderer device
/// (shared via [`Session::open_on_device`], never destroyed by the session).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeviceOwnership {
    /// The session created the instance and device and destroys both in `Drop`.
    Owned,
    /// The caller lent its instance and device; the session destroys neither.
    Shared,
}

impl DeviceOwnership {
    /// Whether dropping a session destroys the instance and logical device.
    pub(super) fn destroys_instance_device(self) -> bool {
        matches!(self, Self::Owned)
    }
}

/// A Vulkan instance/device pair lent to [`Session::open_on_device`] — the SDL renderer's
/// device, so the session's pictures can be sampled by the presenter on that same device.
/// The handles are clones of the caller's wrappers (both are handle wrappers whose clone
/// does not take ownership); the caller keeps the originals alive for the session's life.
/// The device must have been created with the video extensions in [`EXTENSIONS`] plus the
/// timeline-semaphore and synchronization2 features the session submits with, and with a
/// queue in its H.264 decode family; `open_on_device` refuses visibly otherwise. Submits
/// on a shared device take `queue_lock` (the renderer's SDL queue mutex, null for none),
/// as every other submitter on that device does.
#[derive(Clone)]
pub struct SharedDevice {
    /// The instance the physical device belongs to.
    pub instance: ash::Instance,
    /// The logical device to create the video session and picture images on.
    pub device: ash::Device,
    /// The physical device of `instance`/`device`.
    pub physical_device: vk::PhysicalDevice,
    /// The decode queue family to use, when the caller already knows it; the session
    /// probes the family itself and refuses when this disagrees with the probe.
    pub video_queue_family: Option<u32>,
    /// The copy queue family to use, when the caller has a preference; otherwise the
    /// session picks the first graphics/transfer family (or the decode family).
    pub copy_queue_family: Option<u32>,
    /// The SDL mutex held around every queue submit on the shared device, as a raw
    /// `*mut SDL_Mutex`; null when the device has no such lock (an owned session).
    pub queue_lock: *mut std::ffi::c_void,
    /// Pictures the lender may have waiting or on the screen at once.
    pub held: u32,
    /// The `vkGetInstanceProcAddr` the lender's instance was loaded with (SDL's, for a
    /// renderer device): the session loads its instance-level video entry points
    /// through it, as an owned open loads them through its entry's static fn.
    pub get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
}

/// Monotonic session generation: bumped per [`Session::open`], stamped on every
/// [`OutputLease`] so a presenter can tell a stale picture of a dead session from a live one.
static SESSION_GENERATION: AtomicU64 = AtomicU64::new(0);

pub(super) fn next_session_generation() -> u64 {
    SESSION_GENERATION.fetch_add(1, Ordering::AcqRel) + 1
}

/// Last-owner destructor for a session's logical device (and, for an owned session, its
/// instance and loader entry). Output slots and the timeline semaphore each hold an `Arc`
/// clone, so the device outlives the [`Session`] whenever a presenter still holds a leased
/// picture: the session drops its own `Arc` at teardown, but `vkDestroyDevice` runs only
/// when the last slot/semaphore guard drops — never under a live lease. A shared device
/// ([`DeviceOwnership::Shared`]) is never destroyed here; the lender (the SDL renderer)
/// owns it and destroys it itself. Field drops run after this `Drop` body, so the loader
/// `Entry` (whose unload could unmap the entry points `destroy_device` calls through) is
/// released last.
pub(super) struct DeviceGuard {
    /// Held for its lifetime only: dropping it unloads the Vulkan loader, which must
    /// outlive `destroy_device` in the `Drop` body below (fields drop after the body).
    #[allow(dead_code)]
    entry: Option<ash::Entry>,
    instance: Option<ash::Instance>,
    device: ash::Device,
    ownership: DeviceOwnership,
    /// The owned open's validation messenger, when `NIGHTJAR_VK_VALIDATION=1`
    /// installed one; destroyed in the `Drop` body before the instance.
    validation: Option<ValidationDiagnostic>,
}

impl DeviceGuard {
    pub(super) fn new(
        entry: Option<ash::Entry>,
        instance: Option<ash::Instance>,
        device: ash::Device,
        ownership: DeviceOwnership,
        validation: Option<ValidationDiagnostic>,
    ) -> Self {
        Self {
            entry,
            instance,
            device,
            ownership,
            validation,
        }
    }

    pub(super) fn handle(&self) -> vk::Device {
        self.device.handle()
    }
}

impl Drop for DeviceGuard {
    fn drop(&mut self) {
        // The messenger must die before its instance (and before the device
        // destroy below); a shared guard never carries one.
        if let Some(mut diagnostic) = self.validation.take() {
            // SAFETY: the instance is still alive in this body.
            unsafe {
                diagnostic.destroy();
            }
        }
        if self.ownership.destroys_instance_device() {
            // SAFETY: this guard is the device's last owner (every slot/semaphore
            // destructor that needs the device holds an `Arc` clone and has already
            // run), and `entry`/`instance` are still alive as fields.
            unsafe {
                self.device.destroy_device(None);
                if let Some(instance) = &self.instance {
                    instance.destroy_instance(None);
                }
            }
        }
    }
}

/// Last-owner destructor for a session's timeline semaphore: every output slot of the
/// session shares one `Arc` clone, so the semaphore is destroyed exactly once, after the
/// last output image that could still be sampled against it is gone, and while the
/// [`DeviceGuard`] it holds keeps the device alive for the destroy call.
pub(super) struct SemaphoreGuard {
    semaphore: vk::Semaphore,
    device_guard: Arc<DeviceGuard>,
}

impl SemaphoreGuard {
    pub(super) fn new(semaphore: vk::Semaphore, device_guard: Arc<DeviceGuard>) -> Self {
        Self {
            semaphore,
            device_guard,
        }
    }

    pub(super) fn semaphore(&self) -> vk::Semaphore {
        self.semaphore
    }
}

impl Drop for SemaphoreGuard {
    fn drop(&mut self) {
        if self.semaphore != vk::Semaphore::null() {
            // SAFETY: the semaphore was created on `device_guard`'s device, which the
            // guard's `Arc` keeps alive until after this body; runs exactly once.
            unsafe {
                self.device_guard
                    .device
                    .destroy_semaphore(self.semaphore, None);
            }
        }
    }
}

/// A mutex-guarded free list: the decode thread takes slots under `&mut Session`, while a
/// lease drops on whichever thread last releases the picture (usually the presenter), so
/// the return path needs interior mutability. Generic over the slot type so the
/// take/return/exhaustion logic is host-testable with dummy slots.
pub(super) struct FreeList<T> {
    free: Mutex<Vec<T>>,
}

impl<T> FreeList<T> {
    pub(super) fn new(items: Vec<T>) -> Self {
        Self {
            free: Mutex::new(items),
        }
    }

    fn lock_free(&self) -> MutexGuard<'_, Vec<T>> {
        self.free
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Pops one free slot, or `None` when the pool is exhausted (every slot leased).
    pub(super) fn take(&self) -> Option<T> {
        self.lock_free().pop()
    }

    /// Returns one slot to the pool.
    pub(super) fn give_back(&self, item: T) {
        self.lock_free().push(item);
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.lock_free().len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.lock_free().is_empty()
    }

    /// Drops every currently-free slot (leased slots are not in the list and survive).
    pub(super) fn clear(&self) {
        let items = std::mem::take(&mut *self.lock_free());
        drop(items);
    }
}

/// The output-slot pool every Vulkan codec session shares: free slots are
/// `Arc<PictureSlot>`s. A taken slot is owned by the picture's lease; dropping the lease
/// returns it here. The pool itself is shared by `Arc` between the session and every
/// lease it has handed out, so it (and the slots in it) outlive the session when a
/// presenter still holds a picture.
pub(super) type SlotPool = FreeList<Arc<PictureSlot>>;

/// A presenter's lease on one output image: while a lease of an image is alive the decode
/// side never reuses that image, so a picture on screen cannot be overwritten under it.
/// Dropping the lease returns its slot to the session's [`SlotPool`] (which may then
/// destroy the slot if the session itself is already gone). The semaphore is the session
/// timeline semaphore held by the slot's [`SemaphoreGuard`] and `semaphore_value` the
/// value its decode submit signalled (already waited on by the decode side).
pub struct OutputLease {
    /// The owned output slot this lease holds out of the pool; taken back on drop so
    /// `Drop` can return it to `pool`. `None` only while that drop is running.
    slot: Option<Arc<PictureSlot>>,
    /// The pool `slot` returns to on drop, shared by `Arc` so it outlives the session
    /// whenever a lease does: a lease dropped after its session pushes the slot into a
    /// pool nobody will take from again, and the slot is destroyed when the pool's last
    /// `Arc` (this lease's, dropped right after the push) goes away.
    pool: Arc<SlotPool>,
    semaphore_value: u64,
    queue_family: u32,
    format: vk::Format,
    generation: u64,
}

impl OutputLease {
    /// Mints a lease on one pooled output slot (already taken from `pool` by the caller):
    /// the sibling codec sessions (`vk_decode_hevc`/`vk_decode_av1`) decode into their own
    /// pools on the same lease contract, so the presenter cannot tell the codecs' pictures
    /// apart beyond the format stamp.
    pub(super) fn new(
        slot: Arc<PictureSlot>,
        semaphore_value: u64,
        queue_family: u32,
        format: vk::Format,
        generation: u64,
        pool: Arc<SlotPool>,
    ) -> Self {
        Self {
            slot: Some(slot),
            pool,
            semaphore_value,
            queue_family,
            format,
            generation,
        }
    }

    /// The leased output image (its pixels are final at `semaphore_value`).
    pub fn image(&self) -> vk::Image {
        self.slot
            .as_ref()
            .map_or(vk::Image::null(), |slot| slot.image)
    }

    /// Width and height of the leased image, which the picture need not fill.
    pub fn extent(&self) -> (u32, u32) {
        let extent = self.slot.as_ref().map(|slot| slot.extent);
        extent.map_or((0, 0), |extent| (extent.width, extent.height))
    }

    /// The session timeline semaphore signalling this picture (owned by the slot's
    /// [`SemaphoreGuard`], so it stays alive for exactly as long as the picture can be
    /// sampled).
    pub fn semaphore(&self) -> vk::Semaphore {
        self.slot
            .as_ref()
            .and_then(|slot| slot.semaphore_guard.as_ref())
            .map_or(vk::Semaphore::null(), |guard| guard.semaphore())
    }

    /// The timeline value this picture's decode submit signalled.
    pub fn semaphore_value(&self) -> u64 {
        self.semaphore_value
    }

    /// When the chip has finished this picture. It keeps the session's semaphore, not the image,
    /// which goes back to the pool as if nobody waited.
    pub fn finish(&self) -> Option<Box<dyn Finish>> {
        let guard = self.slot.as_ref()?.semaphore_guard.clone()?;
        Some(Box::new(TimelineFinish {
            guard,
            value: self.semaphore_value,
        }))
    }

    /// The decode queue family of the producing session.
    pub fn queue_family(&self) -> u32 {
        self.queue_family
    }

    /// The Vulkan sharing mode the leased output image was created with
    /// (`CONCURRENT` when decode and consumer queue families differ, `EXCLUSIVE`
    /// when every consumer shares the decode family).
    pub fn sharing_mode(&self) -> vk::SharingMode {
        self.slot
            .as_ref()
            .map_or(vk::SharingMode::EXCLUSIVE, |slot| slot.sharing_mode)
    }

    /// Whether `queue_family` may access the leased output image without a
    /// queue-family ownership transfer: either it is the producing decode family,
    /// or the image was created `CONCURRENT` listing `queue_family`.
    pub fn shared_with(&self, queue_family: u32) -> bool {
        self.queue_family == queue_family
            || self.slot.as_ref().is_some_and(|slot| {
                slot.sharing_mode == vk::SharingMode::CONCURRENT
                    && slot.shared_families.contains(&queue_family)
            })
    }

    /// The whole-picture format of the leased image.
    pub fn format(&self) -> vk::Format {
        self.format
    }

    /// The generation of the session that decoded this picture.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The logical device the leased image and semaphore belong to (the slot's
    /// [`DeviceGuard`]'s device): a presenter may sample the picture only when this is
    /// its own device (images cannot cross devices).
    pub fn device(&self) -> vk::Device {
        self.slot
            .as_ref()
            .map_or(vk::Device::null(), |slot| slot.device_guard.handle())
    }

    /// The owned slot behind this lease, for presenters caching per-image resources
    /// (SDL textures keyed by image): holding the slot keeps image/memory/semaphore
    /// alive without holding the lease itself — pool return stays driven by this
    /// lease's `Drop`, so a cached entry never starves the session's output pool.
    pub fn slot_handle(&self) -> Option<Arc<PictureSlot>> {
        self.slot.clone()
    }
}

struct TimelineFinish {
    guard: Arc<SemaphoreGuard>,
    value: u64,
}

impl Finish for TimelineFinish {
    fn wait(&self, limit: std::time::Duration) -> Finished {
        let (semaphores, values) = ([self.guard.semaphore()], [self.value]);
        let wait = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&values);
        // SAFETY: the guard keeps the timeline semaphore and its device alive; any thread may wait.
        let done = unsafe {
            let device = &self.guard.device_guard.device;
            device.wait_semaphores(&wait, limit.as_nanos() as u64)
        };
        match done {
            Ok(()) => Finished::Yes,
            Err(vk::Result::TIMEOUT) => Finished::NotYet,
            Err(_) => Finished::Unknown,
        }
    }
}

impl fmt::Debug for OutputLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutputLease")
            .field("image", &self.image())
            .field("semaphore_value", &self.semaphore_value)
            .field("queue_family", &self.queue_family)
            .field("format", &self.format.as_raw())
            .field("generation", &self.generation)
            .field("device", &self.device())
            .finish()
    }
}

impl Drop for OutputLease {
    fn drop(&mut self) {
        // Return the slot to the pool: if the session is alive it becomes the next
        // decode target once taken again; if the session is gone the push is the
        // slot's last keep-alive and it is destroyed when this lease's own `pool`
        // `Arc` drops right after this body.
        if let Some(slot) = self.slot.take() {
            self.pool.give_back(slot);
        }
    }
}

/// Inserts `info` through the DPB's protected allocation, mapping its
/// no-safe-victim outcome to this session's fatal reference-eviction refusal:
/// `Dpb::apply_picture` protects every slot in `info`'s spec reference lists,
/// every long-term slot and every MMCO-named slot, evicts transient-first, and
/// returns `DpbError::Exhausted` without mutating the DPB when no safe victim
/// exists. Exhausted surfaces as [`VkDecodeError::ReferenceEvicted`] (fatal:
/// the pipeline falls back visibly, and nothing is submitted); any other DPB
/// error keeps its `Dpb` variant. Pure bookkeeping, no GPU work. (Mirrors the
/// D3D12 session's `apply_picture_guarded`.)
fn apply_picture_guarded(dpb: &mut Dpb, info: &PictureInfo) -> Result<usize> {
    dpb.apply_picture(info).map_err(|error| {
        if error == DpbError::Exhausted {
            VkDecodeError::ReferenceEvicted
        } else {
            VkDecodeError::from(error)
        }
    })
}

/// The reference slots bound at `vkCmdBeginVideoCodingKHR`: the decode's active
/// references plus, unless the reconstructed picture's DPB slot is already active,
/// that slot bound inactive (`slotIndex` -1) so its resource is in the coding scope
/// before the decode activates it inside the scope. FFmpeg binds the
/// reconstructed picture exactly this way (`libavcodec/vulkan_decode.c:466-478`
/// in master: the current picture's ref slot copied with `slotIndex = -1` and
/// appended) and — crucially — keeps the copy's codec DPB-slot-info `pNext`
/// chain (`libavcodec/vulkan_h264.c:146-152`, `ref_slot.pNext = vkh264_ref`;
/// the setup slot carrying the same chain is `vulkan_h264.c:492`). The chain
/// is therefore never nulled here: an inactive entry presents the same valid
/// chain as the setup entry, exactly as FFmpeg submits it. The active list
/// itself is unchanged: an already-active setup slot is not duplicated.
pub(super) fn fill_begin_reference_slots<'a>(
    slots: &mut Vec<vk::VideoReferenceSlotInfoKHR<'a>>,
    reference_slots: &[vk::VideoReferenceSlotInfoKHR<'a>],
    setup_slot: vk::VideoReferenceSlotInfoKHR<'a>,
) {
    slots.clear();
    slots.extend_from_slice(reference_slots);
    if !slots
        .iter()
        .any(|slot| slot.slot_index == setup_slot.slot_index)
    {
        let mut inactive = setup_slot;
        inactive.slot_index = -1;
        slots.push(inactive);
    }
}

#[cfg(test)]
pub(super) fn begin_reference_slots<'a>(
    reference_slots: &[vk::VideoReferenceSlotInfoKHR<'a>],
    setup_slot: vk::VideoReferenceSlotInfoKHR<'a>,
) -> Vec<vk::VideoReferenceSlotInfoKHR<'a>> {
    let mut slots = Vec::with_capacity(reference_slots.len() + 1);
    fill_begin_reference_slots(&mut slots, reference_slots, setup_slot);
    slots
}

/// All active DPB reference pictures submitted in `pReferenceSlots` for `info`:
/// an IDR clears the DPB and binds no prior references, while any non-IDR
/// binds every live short- and long-term reference slot regardless of
/// `num_ref_idx_l0/l1_active`, because `ref_pic_list_modification` (Moonlight
/// RFI / LTR) can select any retained DPB slot.
fn active_h264_references(dpb: &Dpb, info: &PictureInfo) -> RefList {
    if info.is_idr {
        RefList::new()
    } else {
        dpb.references().collect()
    }
}

/// Builds `StdVideoDecodeH264ReferenceInfo` for one active DPB reference slot:
/// per Vulkan Video H.264, `FrameNum` carries `long_term_frame_idx` for long-term
/// references and `frame_num` for short-term references.
fn build_h264_reference_info(
    reference: &RefFrame,
    delta_poc_bottom: i32,
) -> StdVideoDecodeH264ReferenceInfo {
    build_setup_reference_info(
        reference.long_term_frame_idx.unwrap_or(reference.frame_num),
        reference.poc,
        delta_poc_bottom,
        reference.long_term_frame_idx.is_some(),
    )
}

/// Builds `StdVideoDecodeH264ReferenceInfo` for `pSetupReferenceSlot` from the
/// allocated DPB slot `slot_index` (not `frame_num` lookup, which breaks across
/// MMCO op 5 frame_num reset or stale-frame aliasing).
fn build_h264_setup_reference_info(
    dpb: &Dpb,
    slot_index: usize,
    info: &PictureInfo,
) -> StdVideoDecodeH264ReferenceInfo {
    let lt_idx = info
        .is_reference
        .then(|| dpb.slot_long_term_frame_idx(slot_index))
        .flatten();
    build_setup_reference_info(
        lt_idx.unwrap_or(info.frame_num),
        info.poc,
        info.delta_poc_bottom,
        lt_idx.is_some(),
    )
}

/// Whether `params` is exactly the parameter set a session opened with. Full
/// structural equality (dimensions, cropping, depths, scaling lists, VUI, …),
/// not just the SPS/PPS ids: a same-id parameter-set change must refuse visibly
/// instead of decoding against the stale session parameters.
fn same_opened_params(opened: &CodecParams, params: &CodecParams) -> bool {
    opened == params
}

/// Whether the owned-open validation diagnostic is requested:
/// `NIGHTJAR_VK_VALIDATION=1` only, so the default path is unchanged.
fn vk_validation_requested() -> bool {
    std::env::var("NIGHTJAR_VK_VALIDATION").as_deref() == Ok("1")
}

/// Whether `VK_EXT_debug_utils` is both requested and listed by the loader, so an
/// owned open may enable it on its instance.
pub(super) fn vk_validation_extension_listed(entry: &ash::Entry) -> bool {
    // SAFETY: plain loader enumeration on a loaded entry.
    unsafe {
        vk_validation_requested()
            && entry
                .enumerate_instance_extension_properties(None)
                .unwrap_or_default()
                .iter()
                .any(|ext| ext.extension_name_as_c_str() == Ok(ash::ext::debug_utils::NAME))
    }
}

/// Prints one validation message to stderr (flushed, so a host crash keeps the
/// trail in a redirected log) and lets validation continue.
unsafe extern "system" fn vk_validation_callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    types: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user_data: *mut std::ffi::c_void,
) -> vk::Bool32 {
    // SAFETY: `data`/`p_message` are valid for the callback's duration per the
    // `VK_EXT_debug_utils` contract; nulls degrade to a placeholder message.
    unsafe {
        let message = if data.is_null() || (*data).p_message.is_null() {
            "<null validation message>".to_string()
        } else {
            CStr::from_ptr((*data).p_message)
                .to_string_lossy()
                .into_owned()
        };
        eprintln!(
            "nightjar vk_decode validation: severity=0x{:x} types=0x{:x} {message}",
            severity.as_raw(),
            types.as_raw()
        );
        use std::io::Write as _;
        let _ = std::io::stderr().flush();
    }
    vk::FALSE
}

/// An owned instance's validation debug messenger, installed only when
/// `NIGHTJAR_VK_VALIDATION=1` and the loader lists `VK_EXT_debug_utils`.
/// Destroyed (in `Drop`, or explicitly via `destroy_instance_with_validation`)
/// before its instance; shared opens never create one.
pub(super) struct ValidationDiagnostic {
    utils: ash::ext::debug_utils::Instance,
    messenger: vk::DebugUtilsMessengerEXT,
}

impl ValidationDiagnostic {
    /// # Safety
    /// `entry`/`instance` must be a live instance created from `entry` with
    /// `VK_EXT_debug_utils` enabled.
    pub(super) unsafe fn install(entry: &ash::Entry, instance: &ash::Instance) -> Option<Self> {
        // SAFETY: Caller guarantees the live enabled instance.
        unsafe {
            let utils = ash::ext::debug_utils::Instance::new(entry, instance);
            let info = vk::DebugUtilsMessengerCreateInfoEXT::default()
                .message_severity(
                    vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                        | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING,
                )
                .message_type(
                    vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                        | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                        | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
                )
                .pfn_user_callback(Some(vk_validation_callback));
            match utils.create_debug_utils_messenger(&info, None) {
                Ok(messenger) => Some(Self { utils, messenger }),
                Err(e) => {
                    eprintln!(
                        "nightjar vk_decode validation: cannot install the debug messenger \
                         ({e}); continuing without it"
                    );
                    None
                }
            }
        }
    }

    /// Destroys the messenger exactly once; a no-op after the first call.
    ///
    /// # Safety
    /// The owning instance must still be alive.
    pub(super) unsafe fn destroy(&mut self) {
        if self.messenger != vk::DebugUtilsMessengerEXT::null() {
            // SAFETY: Caller guarantees the instance is alive.
            unsafe {
                self.utils
                    .destroy_debug_utils_messenger(self.messenger, None);
            }
            self.messenger = vk::DebugUtilsMessengerEXT::null();
        }
    }
}

impl Drop for ValidationDiagnostic {
    fn drop(&mut self) {
        // SAFETY: every owned-open teardown destroys the instance only after
        // taking (and explicitly destroying) this diagnostic, so a diagnostic
        // reaching `Drop` still has a live instance; after an explicit destroy
        // this is a no-op.
        unsafe {
            self.destroy();
        }
    }
}

/// Destroys an owned instance after its validation diagnostic, when one is
/// installed, so the messenger never outlives its instance.
pub(super) fn destroy_instance_with_validation(
    instance: &ash::Instance,
    validation: &mut Option<ValidationDiagnostic>,
) {
    if let Some(mut diagnostic) = validation.take() {
        // SAFETY: the instance is still alive here.
        unsafe {
            diagnostic.destroy();
        }
    }
    // SAFETY: plain Vulkan call on a live instance made by the caller.
    unsafe {
        instance.destroy_instance(None);
    }
}

/// The handles an open has built after its video session exists, handed to
/// [`Session`] once every creation succeeded (see [`SessionOpenGuard::disarm`]).
pub(super) struct SessionOpenParts {
    pub(super) validation: Option<ValidationDiagnostic>,
    pub(super) session_memory: Vec<vk::DeviceMemory>,
    pub(super) semaphore: vk::Semaphore,
    pub(super) pool: vk::CommandPool,
    pub(super) commands: vk::CommandBuffer,
    pub(super) copy_pool: vk::CommandPool,
    pub(super) copy_commands: vk::CommandBuffer,
    pub(super) fence: vk::Fence,
    pub(super) bitstream_buffer: vk::Buffer,
    pub(super) bitstream_memory: vk::DeviceMemory,
    pub(super) bitstream_mapped: *mut u8,
}

/// RAII teardown for the open segment between "video session exists" and
/// "Session constructed": it owns the video session and parameters, their bound
/// memory, and every queue object created after them (timeline semaphore,
/// command pools/buffers, fence, bitstream staging buffer), plus the device and
/// instance for an owned open. While armed, dropping it — on any early return
/// or panic — destroys exactly the handles recorded so far, in reverse creation
/// order. [`SessionOpenGuard::disarm`] transfers ownership to the caller (the
/// `Session` being built, whose own `Drop` then owns teardown) and makes the
/// guard's later drop a no-op, so nothing is ever destroyed twice.
pub(super) struct SessionOpenGuard {
    device: ash::Device,
    video_queue: ash::khr::video_queue::DeviceFn,
    instance: ash::Instance,
    validation: Option<ValidationDiagnostic>,
    owned: bool,
    armed: bool,
    video_session: vk::VideoSessionKHR,
    session_parameters: vk::VideoSessionParametersKHR,
    session_memory: Vec<vk::DeviceMemory>,
    semaphore: vk::Semaphore,
    pool: vk::CommandPool,
    commands: vk::CommandBuffer,
    copy_pool: vk::CommandPool,
    copy_commands: vk::CommandBuffer,
    fence: vk::Fence,
    bitstream_buffer: vk::Buffer,
    bitstream_memory: vk::DeviceMemory,
    bitstream_mapped: *mut u8,
}

impl SessionOpenGuard {
    // Mirrors the guard's initial handles one-to-one; a params struct would only hide them.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        device: &ash::Device,
        video_queue: &ash::khr::video_queue::DeviceFn,
        instance: &ash::Instance,
        validation: Option<ValidationDiagnostic>,
        owned: bool,
        video_session: vk::VideoSessionKHR,
        session_parameters: vk::VideoSessionParametersKHR,
        session_memory: Vec<vk::DeviceMemory>,
    ) -> Self {
        Self {
            device: device.clone(),
            video_queue: video_queue.clone(),
            instance: instance.clone(),
            validation,
            owned,
            armed: true,
            video_session,
            session_parameters,
            session_memory,
            semaphore: vk::Semaphore::null(),
            pool: vk::CommandPool::null(),
            commands: vk::CommandBuffer::null(),
            copy_pool: vk::CommandPool::null(),
            copy_commands: vk::CommandBuffer::null(),
            fence: vk::Fence::null(),
            bitstream_buffer: vk::Buffer::null(),
            bitstream_memory: vk::DeviceMemory::null(),
            bitstream_mapped: ptr::null_mut(),
        }
    }

    /// Records a created handle. Handles start null, so a failure before the
    /// next record never destroys (or double-destroys) anything.
    pub(super) fn record_semaphore(&mut self, semaphore: vk::Semaphore) {
        self.semaphore = semaphore;
    }

    pub(super) fn record_pool(&mut self, pool: vk::CommandPool) {
        self.pool = pool;
    }

    pub(super) fn record_commands(&mut self, commands: vk::CommandBuffer) {
        self.commands = commands;
    }

    pub(super) fn record_copy_pool(&mut self, copy_pool: vk::CommandPool) {
        self.copy_pool = copy_pool;
    }

    pub(super) fn record_copy_commands(&mut self, copy_commands: vk::CommandBuffer) {
        self.copy_commands = copy_commands;
    }

    pub(super) fn record_fence(&mut self, fence: vk::Fence) {
        self.fence = fence;
    }

    pub(super) fn record_bitstream(
        &mut self,
        buffer: vk::Buffer,
        memory: vk::DeviceMemory,
        mapped: *mut u8,
    ) {
        self.bitstream_buffer = buffer;
        self.bitstream_memory = memory;
        self.bitstream_mapped = mapped;
    }

    /// Transfers every recorded handle to the caller and disarms the guard:
    /// its subsequent drop destroys nothing (the `Session` under construction
    /// owns teardown from here, via its own `Drop` and guards).
    pub(super) fn disarm(&mut self) -> SessionOpenParts {
        self.armed = false;
        SessionOpenParts {
            validation: self.validation.take(),
            session_memory: std::mem::take(&mut self.session_memory),
            semaphore: std::mem::replace(&mut self.semaphore, vk::Semaphore::null()),
            pool: std::mem::replace(&mut self.pool, vk::CommandPool::null()),
            commands: std::mem::replace(&mut self.commands, vk::CommandBuffer::null()),
            copy_pool: std::mem::replace(&mut self.copy_pool, vk::CommandPool::null()),
            copy_commands: std::mem::replace(&mut self.copy_commands, vk::CommandBuffer::null()),
            fence: std::mem::replace(&mut self.fence, vk::Fence::null()),
            bitstream_buffer: std::mem::replace(&mut self.bitstream_buffer, vk::Buffer::null()),
            bitstream_memory: std::mem::replace(
                &mut self.bitstream_memory,
                vk::DeviceMemory::null(),
            ),
            bitstream_mapped: std::mem::replace(&mut self.bitstream_mapped, ptr::null_mut()),
        }
    }
}

impl Drop for SessionOpenGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // SAFETY: every non-null handle was created on `device` by this open
        // and is recorded exactly once; destruction runs in reverse creation
        // order, each handle at most once (nulls are skipped).
        unsafe {
            if !self.bitstream_mapped.is_null() {
                self.device.unmap_memory(self.bitstream_memory);
            }
            if self.bitstream_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.bitstream_buffer, None);
            }
            if self.bitstream_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.bitstream_memory, None);
            }
            if self.fence != vk::Fence::null() {
                self.device.destroy_fence(self.fence, None);
            }
            if self.copy_commands != vk::CommandBuffer::null()
                && self.copy_pool != vk::CommandPool::null()
            {
                self.device
                    .free_command_buffers(self.copy_pool, &[self.copy_commands]);
            }
            if self.copy_pool != vk::CommandPool::null() && self.copy_pool != self.pool {
                self.device.destroy_command_pool(self.copy_pool, None);
            }
            if self.commands != vk::CommandBuffer::null() && self.pool != vk::CommandPool::null() {
                self.device
                    .free_command_buffers(self.pool, &[self.commands]);
            }
            if self.pool != vk::CommandPool::null() {
                self.device.destroy_command_pool(self.pool, None);
            }
            if self.semaphore != vk::Semaphore::null() {
                self.device.destroy_semaphore(self.semaphore, None);
            }
            if self.session_parameters != vk::VideoSessionParametersKHR::null() {
                (self.video_queue.destroy_video_session_parameters_khr)(
                    self.device.handle(),
                    self.session_parameters,
                    ptr::null(),
                );
            }
            if self.video_session != vk::VideoSessionKHR::null() {
                (self.video_queue.destroy_video_session_khr)(
                    self.device.handle(),
                    self.video_session,
                    ptr::null(),
                );
            }
            for memory in &self.session_memory {
                self.device.free_memory(*memory, None);
            }
            if self.owned {
                self.device.destroy_device(None);
                destroy_instance_with_validation(&self.instance, &mut self.validation);
            }
        }
    }
}

/// One decoded picture: its DPB `slot` (reference bookkeeping) and the leased output image
/// holding its pixels. `semaphore_value` duplicates `lease.semaphore_value()` for the
/// verification readback path; `output_image` duplicates `lease.image()`.
#[derive(Clone, Debug)]
pub struct DecodedPicture {
    pub slot: usize,
    pub output_image: vk::Image,
    pub semaphore_value: u64,
    pub lease: Arc<OutputLease>,
}

/// One DPB or output image with its memory and its whole-picture binding view, owning its
/// Vulkan handles: dropping the slot destroys view, image and memory on its
/// [`DeviceGuard`]'s device (which the guard's `Arc` keeps alive until after this body).
/// DPB slots are session-owned (`semaphore_guard: None`, destroyed with the session);
/// output slots carry the session timeline semaphore's guard and are owned by the
/// [`SlotPool`]/[`OutputLease`] chain, so an output image is destroyed only after its
/// last lease — never by `Session::drop` under a presenter. The type is `pub`
/// because [`OutputLease::slot_handle`] hands it to presenters as a keep-alive
/// token (its fields stay `pub(super)` internal handles).
pub struct PictureSlot {
    pub(super) image: vk::Image,
    /// The image's size, a picture's rounded up to what the device decodes in.
    pub(super) extent: vk::Extent2D,
    pub(super) memory: vk::DeviceMemory,
    pub(super) view: vk::ImageView,
    pub(super) semaphore_guard: Option<Arc<SemaphoreGuard>>,
    pub(super) device_guard: Arc<DeviceGuard>,
    pub(super) sharing_mode: vk::SharingMode,
    pub(super) shared_families: Arc<[u32]>,
}

impl Drop for PictureSlot {
    fn drop(&mut self) {
        // SAFETY: the handles were created on `device_guard`'s device, which this
        // slot's `Arc` keeps alive across the destroys; a null handle was never
        // created (or is a test dummy) and is skipped.
        unsafe {
            let device = &self.device_guard.device;
            if self.view != vk::ImageView::null() {
                device.destroy_image_view(self.view, None);
            }
            if self.image != vk::Image::null() {
                device.destroy_image(self.image, None);
            }
            if self.memory != vk::DeviceMemory::null() {
                device.free_memory(self.memory, None);
            }
        }
    }
}

/// The SPS/PPS session data in Vulkan's `Std*` shapes, owned stably behind a `Box` so the
/// raw pointers inside the structs (scaling lists, POC offsets, VUI) stay valid for the
/// session's life. Pointers are fixed up once by [`OwnedStdParams::fixup`].
struct OwnedStdParams {
    sps: StdVideoH264SequenceParameterSet,
    pps: vk::native::StdVideoH264PictureParameterSet,
    sps_lists: Option<StdVideoH264ScalingLists>,
    pps_lists: Option<StdVideoH264ScalingLists>,
    poc_offsets: Vec<i32>,
    vui: Option<StdVideoH264SequenceParameterSetVui>,
}

impl OwnedStdParams {
    /// Mirrors `params` (SPS/PPS) into the `Std*` structs. Scaling lists are handed over
    /// resolved (mask all-present) exactly when the bitstream carries them; otherwise both
    /// pointers stay null and the driver applies its defaults, which is what an SPS/PPS
    /// without scaling matrices means. VUI HRD data is not mirrored, so the HRD present
    /// flags stay clear (their values remain in `H264VuiParams` for a later phase).
    fn build(params: &CodecParams) -> Result<Box<Self>> {
        let h264 = params.h264.as_ref().ok_or(VkDecodeError::BadParams(
            "H.264 session parameters are missing",
        ))?;
        let level_idc = std_level_idc(params.level_idc).ok_or(VkDecodeError::BadParams(
            "SPS level_idc has no StdVideo equivalent",
        ))?;
        // The SPS std struct pairs `num_ref_frames_in_pic_order_cnt_cycle`
        // with `pOffsetForRefFrame`: a nonzero cycle with a short/null offset
        // array is invalid input, refused here instead of handing the driver
        // a null-from-empty pointer (which `fixup` would otherwise produce).
        if !poc_offsets_valid(
            u32::from(h264.num_ref_frames_in_pic_order_cnt_cycle),
            h264.offset_for_ref_frame.len(),
        ) {
            return Err(VkDecodeError::BadParams(
                "SPS POC cycle length has no matching offset_for_ref_frame entries",
            ));
        }
        let to_lists = |lists_4x4: &[[u8; 16]; 6], lists_8x8: &[[u8; 64]; 6]| {
            StdVideoH264ScalingLists {
                // Bits 0..6: the 4x4 lists, bits 6..12: the 8x8 lists (`std_video_h264.h`):
                // the parser already resolved defaults and fallback inference, so every
                // list is present and none defers to the driver's default matrix.
                scaling_list_present_mask: 0x0FFF,
                use_default_scaling_matrix_mask: 0,
                ScalingList4x4: *lists_4x4,
                ScalingList8x8: *lists_8x8,
            }
        };
        let sps_lists = h264
            .seq_scaling_matrix_present_flag
            .then(|| to_lists(&h264.scaling_lists_4x4, &h264.scaling_lists_8x8));
        // PPS-present flag only: with it clear the PPS `pScalingLists` pointer
        // stays null and the driver applies the SPS lists itself, instead of a
        // duplicate PPS copy handed over under a clear present flag.
        let pps_lists = h264
            .pic_scaling_matrix_present_flag
            .then(|| to_lists(&h264.pps_scaling_lists_4x4, &h264.pps_scaling_lists_8x8));
        let vui = h264.vui.as_ref().map(|vui| {
            let mut flags = unsafe { std::mem::zeroed::<StdVideoH264SpsVuiFlags>() };
            flags.set_aspect_ratio_info_present_flag(u32::from(vui.aspect_ratio_info_present_flag));
            flags.set_overscan_info_present_flag(u32::from(vui.overscan_info_present_flag));
            flags.set_overscan_appropriate_flag(u32::from(vui.overscan_appropriate_flag));
            flags.set_video_signal_type_present_flag(u32::from(vui.video_signal_type_present_flag));
            flags.set_video_full_range_flag(u32::from(vui.video_full_range_flag));
            flags
                .set_color_description_present_flag(u32::from(vui.colour_description_present_flag));
            flags.set_chroma_loc_info_present_flag(u32::from(vui.chroma_loc_info_present_flag));
            flags.set_timing_info_present_flag(u32::from(vui.timing_info_present_flag));
            flags.set_fixed_frame_rate_flag(u32::from(vui.fixed_frame_rate_flag));
            flags.set_bitstream_restriction_flag(u32::from(vui.bitstream_restriction_flag));
            // nal/vcl HRD present flags stay clear: the HRD parameter sets are not mirrored
            // (see H264VuiParams), and a set flag with a null pointer would be invalid.
            StdVideoH264SequenceParameterSetVui {
                flags,
                aspect_ratio_idc: u32::from(vui.aspect_ratio_idc),
                sar_width: vui.sar_width,
                sar_height: vui.sar_height,
                video_format: vui.video_format,
                colour_primaries: vui.colour_primaries,
                transfer_characteristics: vui.transfer_characteristics,
                matrix_coefficients: vui.matrix_coefficients,
                num_units_in_tick: vui.num_units_in_tick,
                time_scale: vui.time_scale,
                max_num_reorder_frames: u8::try_from(vui.max_num_reorder_frames).unwrap_or(u8::MAX),
                max_dec_frame_buffering: u8::try_from(vui.max_dec_frame_buffering)
                    .unwrap_or(u8::MAX),
                chroma_sample_loc_type_top_field: vui.chroma_sample_loc_type_top_field,
                chroma_sample_loc_type_bottom_field: vui.chroma_sample_loc_type_bottom_field,
                reserved1: 0,
                pHrdParameters: ptr::null(),
            }
        });
        let mut sps_flags = unsafe { std::mem::zeroed::<StdVideoH264SpsFlags>() };
        sps_flags.set_constraint_set0_flag(u32::from(h264.constraint_set0_flag));
        sps_flags.set_constraint_set1_flag(u32::from(h264.constraint_set1_flag));
        sps_flags.set_constraint_set2_flag(u32::from(h264.constraint_set2_flag));
        sps_flags.set_constraint_set3_flag(u32::from(h264.constraint_set3_flag));
        sps_flags.set_constraint_set4_flag(u32::from(h264.constraint_set4_flag));
        sps_flags.set_constraint_set5_flag(u32::from(h264.constraint_set5_flag));
        sps_flags.set_direct_8x8_inference_flag(u32::from(h264.direct_8x8_inference_flag));
        sps_flags.set_mb_adaptive_frame_field_flag(u32::from(h264.mb_adaptive_frame_field_flag));
        sps_flags.set_frame_mbs_only_flag(u32::from(h264.frame_mbs_only_flag));
        sps_flags
            .set_delta_pic_order_always_zero_flag(u32::from(h264.delta_pic_order_always_zero_flag));
        sps_flags.set_separate_colour_plane_flag(u32::from(h264.separate_colour_plane_flag));
        sps_flags.set_gaps_in_frame_num_value_allowed_flag(u32::from(
            h264.gaps_in_frame_num_value_allowed_flag,
        ));
        sps_flags.set_qpprime_y_zero_transform_bypass_flag(u32::from(
            h264.qpprime_y_zero_transform_bypass_flag,
        ));
        sps_flags.set_frame_cropping_flag(u32::from(h264.frame_cropping_flag));
        sps_flags
            .set_seq_scaling_matrix_present_flag(u32::from(h264.seq_scaling_matrix_present_flag));
        sps_flags.set_vui_parameters_present_flag(u32::from(h264.vui.is_some()));
        let mut pps_flags = unsafe { std::mem::zeroed::<StdVideoH264PpsFlags>() };
        pps_flags.set_transform_8x8_mode_flag(u32::from(h264.transform_8x8_mode_flag));
        pps_flags
            .set_redundant_pic_cnt_present_flag(u32::from(h264.redundant_pic_cnt_present_flag));
        pps_flags.set_constrained_intra_pred_flag(u32::from(h264.constrained_intra_pred_flag));
        pps_flags.set_deblocking_filter_control_present_flag(u32::from(
            h264.deblocking_filter_control_present_flag,
        ));
        pps_flags.set_weighted_pred_flag(u32::from(h264.weighted_pred_flag));
        pps_flags.set_bottom_field_pic_order_in_frame_present_flag(u32::from(
            h264.bottom_field_pic_order_in_frame_present_flag,
        ));
        pps_flags.set_entropy_coding_mode_flag(u32::from(h264.entropy_coding_mode_flag));
        pps_flags
            .set_pic_scaling_matrix_present_flag(u32::from(h264.pic_scaling_matrix_present_flag));
        let owned = Self {
            sps: StdVideoH264SequenceParameterSet {
                flags: sps_flags,
                profile_idc: params.profile_idc,
                level_idc,
                chroma_format_idc: u32::from(params.chroma_format_idc),
                seq_parameter_set_id: h264.sps_id,
                bit_depth_luma_minus8: params.bit_depth_luma - 8,
                bit_depth_chroma_minus8: params.bit_depth_chroma - 8,
                log2_max_frame_num_minus4: h264.log2_max_frame_num_minus4,
                pic_order_cnt_type: u32::from(h264.pic_order_cnt_type),
                offset_for_non_ref_pic: h264.offset_for_non_ref_pic,
                offset_for_top_to_bottom_field: h264.offset_for_top_to_bottom_field,
                log2_max_pic_order_cnt_lsb_minus4: h264.log2_max_pic_order_cnt_lsb_minus4,
                num_ref_frames_in_pic_order_cnt_cycle: h264.num_ref_frames_in_pic_order_cnt_cycle,
                max_num_ref_frames: u8::try_from(params.max_num_ref_frames).unwrap_or(u8::MAX),
                reserved1: 0,
                pic_width_in_mbs_minus1: h264.pic_width_in_mbs_minus1,
                pic_height_in_map_units_minus1: h264.pic_height_in_map_units_minus1,
                frame_crop_left_offset: h264.frame_crop_left_offset,
                frame_crop_right_offset: h264.frame_crop_right_offset,
                frame_crop_top_offset: h264.frame_crop_top_offset,
                frame_crop_bottom_offset: h264.frame_crop_bottom_offset,
                reserved2: 0,
                pOffsetForRefFrame: ptr::null(),
                pScalingLists: ptr::null(),
                pSequenceParameterSetVui: ptr::null(),
            },
            pps: vk::native::StdVideoH264PictureParameterSet {
                flags: pps_flags,
                seq_parameter_set_id: h264.sps_id,
                pic_parameter_set_id: h264.pps_id,
                num_ref_idx_l0_default_active_minus1: h264.num_ref_idx_l0_default_active_minus1,
                num_ref_idx_l1_default_active_minus1: h264.num_ref_idx_l1_default_active_minus1,
                weighted_bipred_idc: u32::from(h264.weighted_bipred_idc),
                pic_init_qp_minus26: h264.pic_init_qp_minus26,
                pic_init_qs_minus26: h264.pic_init_qs_minus26,
                chroma_qp_index_offset: h264.chroma_qp_index_offset,
                second_chroma_qp_index_offset: h264.second_chroma_qp_index_offset,
                pScalingLists: ptr::null(),
            },
            sps_lists,
            pps_lists,
            poc_offsets: h264.offset_for_ref_frame.clone(),
            vui,
        };
        // Box first, fix up second: the internal pointers must address the
        // boxed allocation, never the stack local they were built in.
        let mut boxed = Box::new(owned);
        boxed.fixup();
        Ok(boxed)
    }

    /// Points the SPS/PPS pointers at this struct's own fields. Call once the struct is
    /// behind its final `Box` (the box move is what stability rests on).
    fn fixup(&mut self) {
        self.sps.pScalingLists = self.sps_lists.as_ref().map_or(ptr::null(), ptr::from_ref);
        self.sps.pSequenceParameterSetVui = self.vui.as_ref().map_or(ptr::null(), ptr::from_ref);
        self.sps.pOffsetForRefFrame = if self.poc_offsets.is_empty() {
            ptr::null()
        } else {
            self.poc_offsets.as_ptr()
        };
        self.pps.pScalingLists = self.pps_lists.as_ref().map_or(ptr::null(), ptr::from_ref);
    }
}

/// `level_idc` (SPS syntax value, e.g. 42) to `StdVideoH264LevelIdc` (e.g. 12).
fn std_level_idc(level_idc: u32) -> Option<u32> {
    Some(match level_idc {
        10 => 0,
        11 => 1,
        12 => 2,
        13 => 3,
        20 => 4,
        21 => 5,
        22 => 6,
        30 => 7,
        31 => 8,
        32 => 9,
        40 => 10,
        41 => 11,
        42 => 12,
        50 => 13,
        51 => 14,
        52 => 15,
        60 => 16,
        61 => 17,
        62 => 18,
        _ => return None,
    })
}

/// Destination sink for packed Vulkan Video bitstream bytes without an intermediate heap `Vec<u8>`.
pub(super) trait BitstreamSink {
    fn byte_len(&self) -> usize;
    fn append(&mut self, bytes: &[u8]) -> Option<()>;
}

impl BitstreamSink for Vec<u8> {
    fn byte_len(&self) -> usize {
        self.len()
    }

    fn append(&mut self, bytes: &[u8]) -> Option<()> {
        self.extend_from_slice(bytes);
        Some(())
    }
}

/// Host-visible mapped GPU staging buffer written once per decode submission.
pub(super) struct MappedSlice<'a> {
    ptr: *mut u8,
    capacity: usize,
    written: usize,
    _lifetime: std::marker::PhantomData<&'a mut [u8]>,
}

impl<'a> MappedSlice<'a> {
    /// Wrap a host-mapped staging buffer of `capacity` bytes.
    ///
    /// # Safety
    ///
    /// `ptr` must point to `capacity` host-visible writable bytes that remain valid and unaliased
    /// for `'a` while no GPU command reads from this ring slot.
    pub(super) unsafe fn new(ptr: *mut u8, capacity: usize) -> Self {
        Self {
            ptr,
            capacity,
            written: 0,
            _lifetime: std::marker::PhantomData,
        }
    }

    /// Zero any alignment padding between `self.written` and `padded`.
    pub(super) fn zero_pad(self, padded: usize) {
        if padded > self.written && padded <= self.capacity {
            // SAFETY: constructor guarantees `capacity` writable, exclusively borrowed bytes at `ptr`.
            unsafe {
                ptr::write_bytes(self.ptr.add(self.written), 0, padded - self.written);
            }
        }
    }
}

impl BitstreamSink for MappedSlice<'_> {
    fn byte_len(&self) -> usize {
        self.written
    }

    fn append(&mut self, bytes: &[u8]) -> Option<()> {
        let end = self.written.checked_add(bytes.len())?;
        if end > self.capacity {
            return None;
        }
        if !bytes.is_empty() {
            // SAFETY: `end <= self.capacity` and `self` exclusively owns the mapped range.
            unsafe {
                ptr::copy_nonoverlapping(bytes.as_ptr(), self.ptr.add(self.written), bytes.len());
            }
        }
        self.written = end;
        Some(())
    }
}

/// Total Annex-B packed length (`4 + slice.len()` per slice) while bounds-checking each range.
pub(super) fn annex_b_slices_len<'a>(
    au: &[u8],
    ranges: impl IntoIterator<Item = &'a std::ops::Range<usize>>,
) -> Option<usize> {
    let mut total = 0usize;
    for range in ranges {
        let slice = au.get(range.clone())?;
        total = total.checked_add(4)?.checked_add(slice.len())?;
    }
    Some(total)
}

/// Round `packed_len` up to `min_alignment`; returns `Some(Err(padded))` if over `capacity`.
pub(super) fn padded_bitstream_size(
    packed_len: usize,
    min_alignment: u64,
    capacity: usize,
) -> Option<std::result::Result<usize, usize>> {
    let alignment = usize::try_from(min_alignment).ok()?.max(1);
    let padded = packed_len.checked_next_multiple_of(alignment)?;
    if padded > capacity {
        Some(Err(padded))
    } else {
        Some(Ok(padded))
    }
}

/// Pack H.264 slices or HEVC slice segments as Annex B NAL units. The Vulkan
/// command consumes offsets during recording, so a session can reuse the array
/// for the next picture while the GPU still reads the previous ring slot.
pub(super) fn pack_annex_b_slices<'a>(
    au: &[u8],
    ranges: impl ExactSizeIterator<Item = &'a std::ops::Range<usize>>,
    out: &mut impl BitstreamSink,
    offsets: &mut Vec<u32>,
) -> Result<()> {
    offsets.clear();
    offsets.reserve(ranges.len());
    for range in ranges {
        let start = u32::try_from(out.byte_len()).map_err(|_| VkDecodeError::Overflow)?;
        offsets.push(start);
        out.append(&[0, 0, 0, 1]).ok_or(VkDecodeError::Overflow)?;
        out.append(au.get(range.clone()).ok_or(VkDecodeError::Overflow)?)
            .ok_or(VkDecodeError::Overflow)?;
    }
    Ok(())
}

/// A live Vulkan Video H.264 decode session: the probe's chosen device/queue, the video
/// session + parameters, the DPB/output image pools, a ring of
/// command-buffer/fence/bitstream-buffer triples for fully-async submits, and one
/// timeline semaphore signalled per picture. Not thread-safe; one session per stream,
/// in-order submits (the verification readback drains the ring before copying).
pub struct Session {
    core: SessionCore<StdVideoDecodeH264ReferenceInfo, vk::VideoDecodeH264DpbSlotInfoKHR<'static>>,
    slice_offsets: Vec<u32>,
    /// `delta_poc_bottom` recorded per DPB slot when its picture was applied, so
    /// active-reference `PicOrderCnt` stays consistent even after MMCO op 5 rebasing.
    slot_poc_delta: Vec<i32>,
    /// The full parameter set this session opened with: a picture whose
    /// parameters differ in any field (not just the SPS/PPS ids) is refused.
    opened_params: CodecParams,
    dpb: Dpb,
    /// Kept alive for the session: the SPS/PPS structs inside the video session point here.
    #[allow(dead_code)]
    std_params: Box<OwnedStdParams>,
    sps_id: u8,
    pps_id: u8,
}

// SAFETY: a session is owned outright by one decoder at a time and moved only by ownership
// (never shared); its methods take `&mut self` for every submit, and the raw staging pointer
// is touched only by that owner. Moving it between threads therefore cannot race itself.
unsafe impl Send for Session {}

/// The probe's per-device decision record: everything the capability queries answered,
/// formatted verbatim for the log and the ignored test's output.
pub(super) struct Probe {
    pub(super) device_name: String,
    pub(super) queue_family: u32,
    /// `queueCount` of the chosen decode family (0 is refused at the probe):
    /// a family with no queues can never carry the decode submits.
    pub(super) queue_count: u32,
    pub(super) decode_flags: vk::VideoDecodeCapabilityFlagsKHR,
    /// `VkVideoCapabilitiesKHR::flags`: `SEPARATE_REFERENCE_IMAGES` decides
    /// the layered-vs-separate DPB pool shape (see `layered_dpb_required`).
    pub(super) capability_flags: vk::VideoCapabilityFlagsKHR,
    pub(super) max_dpb_slots: u32,
    pub(super) max_active_reference_pictures: u32,
    pub(super) min_coded: vk::Extent2D,
    pub(super) max_coded: vk::Extent2D,
    pub(super) granularity: vk::Extent2D,
    pub(super) min_bitstream_offset_alignment: u64,
    pub(super) min_bitstream_size_alignment: u64,
    pub(super) std_header_version: u32,
    pub(super) std_header_name: String,
    /// The driver's own `VkExtensionProperties` answer, passed verbatim as
    /// `VkVideoSessionCreateInfoKHR::pStdHeaderVersion`: the spec allows NULL (the
    /// driver then picks its highest), but passing the driver's answer is what
    /// working Vulkan decode stacks do and keeps every driver on its supported path.
    pub(super) std_header: vk::ExtensionProperties,
    /// The codec segment's max level idc as answered for the probed profile
    /// (H.264 or H.265, per [`probe_device_general`]'s operation).
    pub(super) codec_max_level_idc: u32,
    pub(super) field_offset_granularity: vk::Offset2D,
}

impl Probe {
    pub(super) fn describe(&self) -> String {
        format!(
            "device={:?} decode_family={} queue_count={} decode_flags=0x{:x} (DISTINCT={} COINCIDE={}) \
             capability_flags=0x{:x} (SEPARATE_REFERENCE_IMAGES={} layered_dpb={}) \
             max_dpb_slots={} max_active_reference_pictures={} coded_extent={}x{}..{}x{} \
             granularity={}x{} bitstream_align(offset={},size={}) std_header={} v{} \
             codec_max_level_idc={} field_offset_granularity=({},{})",
            self.device_name,
            self.queue_family,
            self.queue_count,
            self.decode_flags.as_raw(),
            self.decode_flags
                .contains(vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_DISTINCT),
            self.decode_flags
                .contains(vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_COINCIDE),
            self.capability_flags.as_raw(),
            self.capability_flags
                .contains(vk::VideoCapabilityFlagsKHR::SEPARATE_REFERENCE_IMAGES),
            layered_dpb_required(self.capability_flags, self.decode_flags),
            self.max_dpb_slots,
            self.max_active_reference_pictures,
            self.min_coded.width,
            self.min_coded.height,
            self.max_coded.width,
            self.max_coded.height,
            self.granularity.width,
            self.granularity.height,
            self.min_bitstream_offset_alignment,
            self.min_bitstream_size_alignment,
            self.std_header_name,
            self.std_header_version,
            self.codec_max_level_idc,
            self.field_offset_granularity.x,
            self.field_offset_granularity.y,
        )
    }
}

/// Where an open gets its instance and logical device: made here, or lent by the caller.
/// Built once per open and moved once into `open_inner`, so the large shared
/// payload never reaches a hot path (boxing it would churn every sibling session).
#[allow(clippy::large_enum_variant)]
pub(super) enum OpenSource {
    /// [`Session::open`] creates the instance and device; the session destroys both.
    Owned,
    /// [`Session::open_on_device`] decodes on the caller's device and destroys neither.
    Shared(SharedDevice),
}

impl Session {
    /// Probes the loader's devices for H.264 Vulkan Video decode of `params`' profile and
    /// opens a session on the first device that offers it. The capability answers are logged
    /// (`eprintln!`) before any unsupported return, so a refusing driver still leaves its
    /// exact caps on record. `bitstream_capacity` bounds one access unit's packed slices.
    pub fn open(params: &CodecParams, bitstream_capacity: usize) -> Result<Self> {
        Self::open_inner(params, bitstream_capacity, OpenSource::Owned)
    }

    /// Opens a session on the caller's shared device (`shared`): the probe, formats and
    /// capability checks run against that one physical device, the video session and
    /// picture pools are created on that logical device, and every submit takes
    /// `shared.queue_lock` when it has one — so a presenter on the same device can sample
    /// the leased output images in place. The session never destroys the shared instance
    /// or device ([`DeviceOwnership::Shared`]); the caller keeps them alive for the
    /// session's life. A device made without the video extensions or without a queue in
    /// its H.264 decode family is an [`VkDecodeError::Unsupported`] naming what is missing.
    pub fn open_on_device(
        params: &CodecParams,
        bitstream_capacity: usize,
        shared: SharedDevice,
    ) -> Result<Self> {
        Self::open_inner(params, bitstream_capacity, OpenSource::Shared(shared))
    }

    fn open_inner(
        params: &CodecParams,
        bitstream_capacity: usize,
        source: OpenSource,
    ) -> Result<Self> {
        let (sps_id, pps_id, coded, log2_max_frame_num_minus4) = open_params(params)?;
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
            // The probe: extensions, then a decode queue family, then capability answers.
            let mut chosen: Option<(
                vk::PhysicalDevice,
                Probe,
                vk::VideoFormatPropertiesKHR<'static>,
                vk::VideoFormatPropertiesKHR<'static>,
                OutputMode,
                u32,
            )> = None;
            let mut first_refusal: Option<String> = None;
            for physical in physical_devices {
                let probed = match probe_device(
                    &instance,
                    &instance_fns,
                    physical,
                    params,
                    &coded,
                    video_family_hint,
                ) {
                    Ok(Some(found)) => found,
                    Ok(None) => continue,
                    Err(e) => {
                        eprintln!("nightjar vk_decode probe: {e}");
                        if first_refusal.is_none() {
                            first_refusal = Some(e.to_string());
                        }
                        continue;
                    }
                };
                let (family, probe) = probed;
                eprintln!("nightjar vk_decode probe: {}", probe.describe());
                // Formats for the two modes; the probe's usage asks already include SAMPLED.
                let found = match probe_formats(
                    &instance,
                    &instance_fns,
                    physical,
                    params,
                    probe.decode_flags,
                ) {
                    Ok(Some(found)) => found,
                    Ok(None) => {
                        eprintln!(
                            "nightjar vk_decode probe: no picture format for {} on {:?}",
                            probe.describe(),
                            probe.device_name
                        );
                        continue;
                    }
                    Err(e) => {
                        eprintln!("nightjar vk_decode probe: format query failed: {e}");
                        if first_refusal.is_none() {
                            first_refusal = Some(e.to_string());
                        }
                        continue;
                    }
                };
                let (dpb_props, output_props, mode) = found;
                chosen = Some((physical, probe, dpb_props, output_props, mode, family));
                break;
            }
            let Some((physical, probe, dpb_props, output_props, mode, queue_family)) = chosen
            else {
                return match first_refusal {
                    Some(why) => unsupported(why),
                    None => unsupported(
                        "no Vulkan device offers VK_KHR_video_decode_queue + \
                         VK_KHR_video_decode_h264 with an H.264 decode queue family \
                         (see the probe lines above for each device's caps)",
                    ),
                };
            };
            vk_common::validate_queue_and_mode(
                "H.264",
                "nightjar vk_decode",
                video_family_hint,
                queue_family,
                mode,
                &probe,
            )?;
            // Level vs caps: an SPS level above the probed codec maximum is
            // refused visibly at open (FFmpeg `libavcodec/vulkan_decode.c:1026-1028`).
            eprintln!(
                "nightjar vk_decode probe: {} level_idc={} (std {:?}) vs codec_max_level_idc={}",
                probe.device_name,
                params.level_idc,
                std_level_idc(params.level_idc),
                probe.codec_max_level_idc
            );
            if h264_level_exceeds_caps(params.level_idc, probe.codec_max_level_idc) {
                return unsupported(format!(
                    "SPS level_idc {} exceeds the device's codec_max_level_idc {}; caps were: {}",
                    params.level_idc,
                    probe.codec_max_level_idc,
                    probe.describe()
                ));
            }
            // Format features: the picked DPB/output formats must carry the
            // decode usages in their optimal-tiling features, not just in the
            // video-format properties; refuse visibly otherwise. STORAGE on
            // the output is added only when the features allow it (FFmpeg
            // sets it on its output usage, `libavcodec/vulkan_decode.c:1241-1243`).
            let (dpb_features, output_features) = vk_common::check_format_features(
                &instance,
                physical,
                dpb_props.format,
                output_props.format,
                &probe,
            )?;
            eprintln!(
                "nightjar vk_decode probe: {} dpb_format={} optimal_features=0x{:x} \
                 output_format={} optimal_features=0x{:x} dpb_mapping={} output_mapping={}",
                probe.device_name,
                dpb_props.format.as_raw(),
                dpb_features.as_raw(),
                output_props.format.as_raw(),
                output_features.as_raw(),
                describe_component_mapping(dpb_props.component_mapping),
                describe_component_mapping(output_props.component_mapping),
            );
            // Round the coded extent up to this device's picture-access
            // granularity (verified within its coded-extent range): every
            // picture image and every picture resource use the rounded extent
            // from here on (`Session::coded`), while the session itself is
            // created at the caps maxima below; the display crop is unchanged.
            let coded = align_coded_extent(
                &coded,
                &probe.granularity,
                &probe.min_coded,
                &probe.max_coded,
            )?;
            // Refuse visibly when the device cannot hold what the SPS needs,
            // instead of silently clamping slots/active below `max_num_ref_frames`:
            // the effective slot cap (driver maximum, floored at 1, capped at
            // MAX_DPB_SLOTS) must cover max_num_ref_frames + 2 slots, and the
            // driver's active-reference maximum must cover max_num_ref_frames.
            let needed_slots = params.max_num_ref_frames.saturating_add(2);
            if dpb_slot_cap(probe.max_dpb_slots) < needed_slots
                || probe.max_active_reference_pictures < params.max_num_ref_frames
            {
                return unsupported(format!(
                    "the device offers max_dpb_slots={} (effective cap {}) and \
                     max_active_reference_pictures={}, below the SPS needs \
                     ({} slots, {} active references); caps were: {}",
                    probe.max_dpb_slots,
                    dpb_slot_cap(probe.max_dpb_slots),
                    probe.max_active_reference_pictures,
                    needed_slots,
                    params.max_num_ref_frames,
                    probe.describe()
                ));
            }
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
                &EXTENSIONS,
                queue_family,
                copy_family,
                &probe,
            )?;
            if owned {
                owned_guard.arm_device(device.clone());
            }
            let mem_props = instance.get_physical_device_memory_properties(physical);
            // Session parameters first: the memory requirements below are queried against
            // the session that carries them.
            let std_params = OwnedStdParams::build(params)?;
            // Cap at MAX_DPB_SLOTS (60, see its doc): distinct outputs are
            // slots + 2 = 62 at most, strictly below the presenter's 64-image
            // wrap cache, so a huge driver-advertised DPB cannot outgrow it.
            let slots = (params.max_num_ref_frames + 2).clamp(1, dpb_slot_cap(probe.max_dpb_slots));
            let active = probe.max_active_reference_pictures;
            // The profile chain also goes into every picture image's
            // `VkVideoProfileListInfoKHR` (VUID-VkImageCreateInfo-usage-04815), so it
            // lives past the session creation below.
            let (profile, mut usage_info, mut h264_profile) = video_profile(params);
            let profile = profile
                .push_next(&mut usage_info)
                .push_next(&mut h264_profile);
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
                    mode,
                    coded,
                    display: (params.display_width, params.display_height),
                    slots,
                    held,
                    submit_scratch_len: active as usize + 2,
                    bitstream_capacity,
                    log_prefix: "nightjar vk_decode",
                    extra_pool_log: "",
                },
                |device, video_queue, video_session| {
                    let add_info = vk::VideoDecodeH264SessionParametersAddInfoKHR::default()
                        .std_sp_ss(std::slice::from_ref(&std_params.sps))
                        .std_pp_ss(std::slice::from_ref(&std_params.pps));
                    let mut h264_params =
                        vk::VideoDecodeH264SessionParametersCreateInfoKHR::default()
                            .max_std_sps_count(1)
                            .max_std_pps_count(1)
                            .parameters_add_info(&add_info);
                    let create = vk::VideoSessionParametersCreateInfoKHR::default()
                        .video_session(video_session)
                        .push_next(&mut h264_params);
                    let mut parameters = vk::VideoSessionParametersKHR::null();
                    let result = (video_queue.create_video_session_parameters_khr)(
                        device.handle(),
                        &create,
                        ptr::null(),
                        &mut parameters,
                    );
                    if result != vk::Result::SUCCESS {
                        return Err(VkDecodeError::Vulkan(result));
                    }
                    Ok(parameters)
                },
            )?;
            Ok(Self {
                core,
                slice_offsets: Vec::new(),
                slot_poc_delta: vec![0; slots as usize],
                opened_params: params.clone(),
                // Use the SPS `max_num_ref_frames` + 1 decode slot (capacity <= slots,
                // verified at open above) rather than inflating the SPS reference budget.
                dpb: Dpb::with_decode_slot(
                    params.max_num_ref_frames,
                    1u32 << (log2_max_frame_num_minus4 + 4),
                ),
                std_params,
                sps_id,
                pps_id,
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

    /// Decodes one access unit (`au` + its Phase-1 `info`) and acknowledges its
    /// submit without waiting for the GPU: the submit rides the async decode
    /// ring and its lease carries the timeline value the presenter waits on
    /// (see `begin_decode_submit` for the one bounded wait left, at ring wrap).
    /// Reference lists are Phase 1's DPB defaults for this picture; the picture is
    /// placed in the DPB after its lists are taken, matching the stateless contract.
    pub fn decode_picture(&mut self, au: &[u8], info: &PictureInfo) -> Result<DecodedPicture> {
        let h264 = info.params.h264.as_ref().ok_or(VkDecodeError::BadParams(
            "picture carries no H.264 session parameters",
        ))?;
        if h264.sps_id != self.sps_id || h264.pps_id != self.pps_id {
            return Err(VkDecodeError::ParameterChange(
                "parameter-set change needs a new video session (Phase 2 opens one per SPS/PPS)",
            ));
        }
        if !same_opened_params(&self.opened_params, &info.params) {
            return Err(VkDecodeError::ParameterChange(
                "parameter-set content changed under the same SPS/PPS ids (dimensions, \
                 cropping, depths, scaling lists or VUI differ from the opened set); \
                 a new video session is needed",
            ));
        }
        // Validate packed + aligned bitstream size before claiming a ring slot, then pack
        // directly into the host-visible staging buffer with no intermediate heap allocation.
        let ranges = || info.slices.iter().map(|s| &s.nal_range);
        let packed_len = annex_b_slices_len(au, ranges()).ok_or(VkDecodeError::Overflow)?;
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
            None => return Err(VkDecodeError::Overflow),
        };
        // Claim the next ring slot before touching its bitstream buffer: the
        // health poll (and, at ring wrap, the one bounded fence wait) proves
        // the GPU is done reading that slot's previous access unit.
        let ring_slot = self
            .core
            .begin_decode_submit(|| Ok::<(), VkDecodeError>(()))?;
        // Reserve a free output slot before bitstream packing and DPB mutation:
        // a [`VkDecodeError::PipelineFull`] return leaves no trace and avoids
        // repacking the bitstream on every eviction retry, while any later
        // error drops `lease` and returns the slot to the pool.
        if self.core.mode != OutputMode::Distinct {
            return unsupported(
                "coincident DPB output cannot be leased; distinct output images are required",
            );
        }
        let Some(output_slot) = self.core.output_pool.take() else {
            return Err(VkDecodeError::PipelineFull);
        };
        let lease = Arc::new(OutputLease::new(
            Arc::clone(&output_slot),
            self.core.signalled + 1,
            self.core.queue_family,
            self.core.output_format,
            self.core.generation,
            Arc::clone(&self.core.output_pool),
        ));
        {
            // SAFETY: the staging buffer is `self.core.bitstream_capacity` bytes of host-visible,
            // coherent memory; `begin_decode_submit` above proved no GPU work reads this slot.
            let mut mapped = unsafe {
                MappedSlice::new(
                    self.core.ring[ring_slot].bitstream_mapped,
                    self.core.bitstream_capacity,
                )
            };
            pack_annex_b_slices(au, ranges(), &mut mapped, &mut self.slice_offsets)?;
            mapped.zero_pad(padded);
        }
        // IDR pictures decode against the cleared DPB: empty set, never stale
        // pre-clear references. Non-IDR pictures submit every live DPB reference
        // slot so `ref_pic_list_modification` (RFI/LTR) can select any retained slot.
        let references = active_h264_references(&self.dpb, info);
        if references.len() > self.core.active_reference_pictures as usize {
            return unsupported(format!(
                "picture names {} active references, over this \
                 session's {} maxActiveReferencePictures",
                references.len(),
                self.core.active_reference_pictures
            ));
        }
        if references.len() >= self.dpb.capacity() {
            return Err(VkDecodeError::ReferenceEvicted);
        }
        // Insert through the DPB's protected allocation (see
        // `apply_picture_guarded`): listed, long-term and MMCO-named slots are
        // protected inside the DPB, eviction is transient-first, and an
        // `Exhausted` refusal propagates fatally before any mutation or
        // submission. An IDR clears the DPB in `apply_picture` regardless.
        let slot_index = apply_picture_guarded(&mut self.dpb, info)?;
        // Record this picture's bottom-field delta for later reference infos naming
        // this slot (see `build_h264_reference_info`).
        self.slot_poc_delta[slot_index] = info.delta_poc_bottom;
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
            std_references.push(build_h264_reference_info(
                reference,
                self.slot_poc_delta[reference.slot],
            ));
        }
        for index in 0..references.len() {
            dpb_slot_infos.push(vk::VideoDecodeH264DpbSlotInfoKHR {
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
        // The current picture: DPB slot for references, the reserved leased output image
        // for display (Distinct only; open refuses Coincide above).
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
        // reference info chained. The slot is activated only when the codec semantics
        // request reference picture setup (is_reference, from nal_ref_idc).
        let setup_reference = build_h264_setup_reference_info(&self.dpb, slot_index, info);
        let setup_dpb_slot_info =
            vk::VideoDecodeH264DpbSlotInfoKHR::default().std_reference_info(&setup_reference);
        let setup_slot = vk::VideoReferenceSlotInfoKHR {
            slot_index: slot_index as i32,
            p_picture_resource: ptr::from_ref(&dpb_resource),
            p_next: ptr::from_ref(&setup_dpb_slot_info).cast_mut().cast(),
            ..Default::default()
        };
        // The reconstructed picture's resource must be bound in the coding scope before
        // the decode activates its DPB slot: add it as an inactive reference
        // (slotIndex -1) unless that slot is already bound active, exactly as working
        // Vulkan decode stacks do. The decode's own active list stays `reference_slots`.
        fill_begin_reference_slots(
            begin_reference_slots,
            reference_slots.as_slice(),
            setup_slot,
        );
        let output_image = lease.image();
        let mut pic_flags = unsafe { std::mem::zeroed::<StdVideoDecodeH264PictureInfoFlags>() };
        pic_flags.set_is_intra(u32::from(matches!(
            info.slice_type,
            SliceKind::I | SliceKind::Si
        )));
        pic_flags.set_IdrPicFlag(u32::from(info.is_idr));
        pic_flags.set_is_reference(u32::from(info.is_reference));
        // Frame pictures only in this phase: PictureInfo carries no field flags yet.
        let std_picture = StdVideoDecodeH264PictureInfo {
            flags: pic_flags,
            seq_parameter_set_id: h264.sps_id,
            pic_parameter_set_id: h264.pps_id,
            reserved1: 0,
            reserved2: 0,
            frame_num: info.frame_num as u16,
            idr_pic_id: info.idr_pic_id,
            PicOrderCnt: [info.poc, info.poc.saturating_add(info.delta_poc_bottom)],
        };
        let mut h264_picture = vk::VideoDecodeH264PictureInfoKHR::default()
            .std_picture_info(&std_picture)
            .slice_offsets(&self.slice_offsets);
        // Direct field sets for the fields ash generates no builder for.
        let mut decode_info = vk::VideoDecodeInfoKHR::default()
            .src_buffer(self.core.ring[ring_slot].bitstream_buffer)
            .src_buffer_offset(0)
            .src_buffer_range(padded as u64)
            .reference_slots(reference_slots.as_slice())
            .push_next(&mut h264_picture);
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
        // Acknowledged, not completed: the ring fence confirms this submit at
        // a later submit entry (or a drain). The lease's timeline value is
        // what the presenter waits on before sampling the output image.
        self.core.tracker.record_submit(value, ring_slot);
        Ok(DecodedPicture {
            slot: slot_index,
            output_image,
            semaphore_value: value,
            lease,
        })
    }

    /// How many decodes the GPU has confirmed complete (their ring fences
    /// signalled), after a non-blocking poll. This — not submit returns — is
    /// the count pipeline stall accounting keys off under async submission.
    pub fn confirmed_decoded(&mut self) -> Result<u64> {
        self.core.poll_ring()
    }

    /// Waits until the timeline semaphore reaches `value`.
    #[cfg(test)]
    fn wait_timeline(&self, value: u64) -> Result<()> {
        self.core.wait_timeline(value)
    }

    /// Verification-only readback: copies plane 0 of `image` (a just-decoded output) into a
    /// host-visible linear image and returns its display rows tightly packed.
    pub fn copy_plane0_to_host(&mut self, image: vk::Image) -> Result<Vec<u8>> {
        self.copy_plane_to_host(image, 0)
    }

    /// The same for either plane of a 4:2:0 picture.
    pub fn copy_plane_to_host(&mut self, image: vk::Image, plane: usize) -> Result<Vec<u8>> {
        self.core.drain_ring()?;
        self.core.copy_plane_to_host(image, plane)
    }
}

pub(super) fn color_range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    }
}

/// Computes the Vulkan sharing mode and unique queue-family index list for a distinct
/// Vulkan Video output image shared between `decode_family` and consumer queue families
/// (`copy_family` and every physical-device `GRAPHICS` family).
///
/// Returns `(SharingMode::CONCURRENT, families)` whenever at least two unique queue
/// families are present (`VUID-VkImageCreateInfo-sharingMode-00942` / `01420`), or
/// `(SharingMode::EXCLUSIVE, Vec::new())` when every consumer shares `decode_family`.
pub(super) fn output_sharing_families(
    decode_family: u32,
    copy_family: u32,
    graphics_families: impl IntoIterator<Item = u32>,
) -> (vk::SharingMode, Vec<u32>) {
    let mut families = vec![decode_family];
    if !families.contains(&copy_family) {
        families.push(copy_family);
    }
    for family in graphics_families {
        if !families.contains(&family) {
            families.push(family);
        }
    }
    if families.len() > 1 {
        (vk::SharingMode::CONCURRENT, families)
    } else {
        (vk::SharingMode::EXCLUSIVE, Vec::new())
    }
}

/// Queries the physical device's `GRAPHICS` queue families and returns
/// [`output_sharing_families`] for distinct output images of a session decoding on
/// `decode_family` with readback/copy family `copy_family`.
///
/// # Safety
/// `physical` must belong to `instance`.
pub(super) unsafe fn query_output_sharing_families(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    decode_family: u32,
    copy_family: u32,
) -> (vk::SharingMode, Vec<u32>) {
    // SAFETY: Caller guarantees `physical` belongs to `instance`.
    let qfs = unsafe { queue_families(instance, physical) };
    let graphics = qfs
        .iter()
        .enumerate()
        .filter_map(|(index, &(flags, _, count))| {
            (count > 0 && flags.contains(vk::QueueFlags::GRAPHICS)).then_some(index as u32)
        });
    output_sharing_families(decode_family, copy_family, graphics)
}

/// Pre-copy barrier recorded on `copy_queue` in `copy_plane_to_host` (after `drain_ring`
/// has fence-waited every decode submit on the host). Uses `VK_QUEUE_FAMILY_IGNORED` for
/// both same-family (`EXCLUSIVE`) and cross-family (`CONCURRENT`) output images, and never
/// puts `VIDEO_DECODE_KHR` stage/access masks on a non-decode copy queue
/// (`VUID-vkCmdPipelineBarrier2-srcStageMask-03849` / `03851`).
pub(super) fn readback_pre_copy_barrier(
    image: vk::Image,
    range: vk::ImageSubresourceRange,
    same_family: bool,
) -> vk::ImageMemoryBarrier2<'static> {
    let (src_stage, src_access) = if same_family {
        (
            vk::PipelineStageFlags2::VIDEO_DECODE_KHR,
            vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR,
        )
    } else {
        (
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::NONE,
        )
    };
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(src_stage)
        .src_access_mask(src_access)
        .dst_stage_mask(vk::PipelineStageFlags2::COPY)
        .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
        .old_layout(vk::ImageLayout::VIDEO_DECODE_DST_KHR)
        .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(range)
}

/// Post-copy restore barrier recorded on `copy_queue` (and fence-waited before returning)
/// in `copy_plane_to_host`. Restores `TRANSFER_SRC_OPTIMAL` -> `VIDEO_DECODE_DST_KHR`
/// with `VK_QUEUE_FAMILY_IGNORED` and never puts `VIDEO_DECODE_KHR` stage/access masks on
/// a non-decode copy queue (`VUID-vkCmdPipelineBarrier2-dstStageMask-03850`).
pub(super) fn readback_post_copy_barrier(
    image: vk::Image,
    range: vk::ImageSubresourceRange,
    same_family: bool,
) -> vk::ImageMemoryBarrier2<'static> {
    let (dst_stage, dst_access) = if same_family {
        (
            vk::PipelineStageFlags2::VIDEO_DECODE_KHR,
            vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR,
        )
    } else {
        (vk::PipelineStageFlags2::NONE, vk::AccessFlags2::NONE)
    };
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::COPY)
        .src_access_mask(vk::AccessFlags2::TRANSFER_READ)
        .dst_stage_mask(dst_stage)
        .dst_access_mask(dst_access)
        .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
        .new_layout(vk::ImageLayout::VIDEO_DECODE_DST_KHR)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(range)
}

/// The setup reference slot's std reference info for the current picture (frame
/// picture: both field flags set), mirroring the picture-info POC pair.
fn build_setup_reference_info(
    frame_num: u32,
    poc: i32,
    delta_poc_bottom: i32,
    used_for_long_term_reference: bool,
) -> StdVideoDecodeH264ReferenceInfo {
    let mut flags = unsafe { std::mem::zeroed::<StdVideoDecodeH264ReferenceInfoFlags>() };
    // A progressive frame picture has both field flags clear (see the reference-slot
    // builder above); both set would mean an interlaced complementary field pair.
    flags.set_used_for_long_term_reference(u32::from(used_for_long_term_reference));
    flags.set_is_non_existing(0);
    StdVideoDecodeH264ReferenceInfo {
        flags,
        FrameNum: frame_num as u16,
        reserved: 0,
        PicOrderCnt: [poc, poc.saturating_add(delta_poc_bottom)],
    }
}

/// A probed format's optimal-tiling features (`VkFormatProperties2`):
/// the authoritative usage support for the OPTIMAL images created here.
///
/// # Safety
/// `physical` must belong to `instance`.
pub(super) unsafe fn format_optimal_features(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    format: vk::Format,
) -> vk::FormatFeatureFlags {
    // SAFETY: Caller guarantees `physical` belongs to `instance`.
    unsafe {
        let mut props = vk::FormatProperties2::default();
        instance.get_physical_device_format_properties2(physical, format, &mut props);
        props.format_properties.optimal_tiling_features
    }
}

/// One probed `VkVideoFormatPropertiesKHR` entry as a log line: format,
/// type/tiling, usage, create flags, component mapping, and the format's
/// optimal-tiling features — the full record per role, so a role-list
/// divergence (a DPB-role entry the DST role lacks, or vice versa) or a
/// feature the enum alone cannot show is visible in the probe log.
/// Diagnostic only.
///
/// # Safety
/// `physical` must belong to `instance`.
pub(super) unsafe fn describe_video_format_entry(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    entry: &vk::VideoFormatPropertiesKHR<'_>,
) -> String {
    // SAFETY: Caller guarantees `physical` belongs to `instance`.
    let features = unsafe { format_optimal_features(instance, physical, entry.format) };
    format!(
        "format={} type={} tiling={} usage=0x{:x} create_flags=0x{:x} \
         mapping={} optimal_features=0x{:x}",
        entry.format.as_raw(),
        entry.image_type.as_raw(),
        entry.image_tiling.as_raw(),
        entry.image_usage_flags.as_raw(),
        entry.image_create_flags.as_raw(),
        describe_component_mapping(entry.component_mapping),
        features.as_raw(),
    )
}

/// A `VkComponentMapping` as `r/g/b/a` swizzle raw values, for the probe log.
pub(super) fn describe_component_mapping(mapping: vk::ComponentMapping) -> String {
    format!(
        "r={} g={} b={} a={}",
        mapping.r.as_raw(),
        mapping.g.as_raw(),
        mapping.b.as_raw(),
        mapping.a.as_raw()
    )
}

/// The first memory type in `bits` carrying every flag in `required`.
pub(super) fn find_memory_type(
    props: &vk::PhysicalDeviceMemoryProperties,
    bits: u32,
    required: vk::MemoryPropertyFlags,
) -> Option<u32> {
    (0..props.memory_type_count).find(|&index| {
        bits & (1 << index) != 0
            && props.memory_types[index as usize]
                .property_flags
                .contains(required)
    })
}

/// Probes one physical device for H.264 decode (see [`probe_device_general`]).
///
/// # Safety
/// `physical` must belong to `instance`; both must outlive the call.
unsafe fn probe_device(
    instance: &ash::Instance,
    instance_fns: &ash::khr::video_queue::InstanceFn,
    physical: vk::PhysicalDevice,
    params: &CodecParams,
    coded: &vk::Extent2D,
    preferred_family: Option<u32>,
) -> Result<Option<(u32, Probe)>> {
    // SAFETY: Caller guarantees `physical` belongs to `instance`.
    unsafe {
        let (profile, mut usage_info, mut h264_profile) = video_profile(params);
        let profile = profile
            .push_next(&mut usage_info)
            .push_next(&mut h264_profile);
        probe_device_general(
            instance,
            instance_fns,
            physical,
            &profile,
            vk::VideoCodecOperationFlagsKHR::DECODE_H264,
            c"VK_KHR_video_decode_h264",
            coded,
            preferred_family,
        )
    }
}

/// Probes one physical device for one codec's decode: the video-queue extensions
/// (including this codec's `VK_KHR_video_decode_*`), a decode queue family advertising
/// `operation` (honoring `preferred_family` when a shared device constrains the created queue
/// families), and the capability answers for `profile`. `None` when the device has no matching
/// decode family for the codec at all (the caller logs each candidate's caps when it does).
/// The H.264 wrapper above is this probe with the H.264 profile/extension, unchanged.
///
/// # Safety
/// `physical` must belong to `instance`; both must outlive the call.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn probe_device_general(
    instance: &ash::Instance,
    instance_fns: &ash::khr::video_queue::InstanceFn,
    physical: vk::PhysicalDevice,
    profile: &vk::VideoProfileInfoKHR<'_>,
    operation: vk::VideoCodecOperationFlagsKHR,
    codec_extension: &CStr,
    coded: &vk::Extent2D,
    preferred_family: Option<u32>,
) -> Result<Option<(u32, Probe)>> {
    // SAFETY: Caller guarantees `physical` belongs to `instance`.
    unsafe {
        let listed = instance
            .enumerate_device_extension_properties(physical)
            .unwrap_or_default();
        let has = |name: &CStr| {
            listed
                .iter()
                .any(|ext| ext.extension_name_as_c_str() == Ok(name))
        };
        let required: [&CStr; 3] = [
            c"VK_KHR_video_queue",
            c"VK_KHR_video_decode_queue",
            codec_extension,
        ];
        if !required.iter().all(|name| has(name)) {
            return Ok(None);
        }
        let name = instance
            .get_physical_device_properties(physical)
            .device_name_as_c_str()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let families = queue_families(instance, physical);
        // A decode family advertising `queueCount` 0 can never carry a submit:
        // refuse it visibly (logged here) and keep looking for a usable one.
        for (index, &(flags, caps, count)) in families.iter().enumerate() {
            if count == 0
                && flags.contains(vk::QueueFlags::VIDEO_DECODE_KHR)
                && caps.contains(operation)
            {
                eprintln!(
                    "nightjar vk_decode probe: {name:?} family {index} advertises video decode \
                     for operation {:#x} with queueCount 0; refusing it",
                    operation.as_raw()
                );
            }
        }
        let Some(family) = (match preferred_family {
            Some(wanted) => families
                .get(wanted as usize)
                .filter(|&&(flags, caps, count)| {
                    count > 0
                        && flags.contains(vk::QueueFlags::VIDEO_DECODE_KHR)
                        && caps.contains(operation)
                })
                .map(|_| wanted),
            None => pick_decode_family(&families, operation),
        }) else {
            return Ok(None);
        };
        let queue_count = families[family as usize].2;
        let is_h265 = operation == vk::VideoCodecOperationFlagsKHR::DECODE_H265;
        // AV1 (the `vk_decode_av1` rung): its own caps struct, chained exactly
        // like the H.265 one; H.264/H.265 queries are unchanged.
        let is_av1 = operation == vk::VideoCodecOperationFlagsKHR::DECODE_AV1;
        let mut decode_caps = vk::VideoDecodeCapabilitiesKHR::default();
        let mut h264_caps = vk::VideoDecodeH264CapabilitiesKHR::default();
        let mut h265_caps = vk::VideoDecodeH265CapabilitiesKHR::default();
        let mut av1_caps = vk::VideoDecodeAV1CapabilitiesKHR::default();
        let mut caps = vk::VideoCapabilitiesKHR::default().push_next(&mut decode_caps);
        caps = if is_h265 {
            caps.push_next(&mut h265_caps)
        } else if is_av1 {
            caps.push_next(&mut av1_caps)
        } else {
            caps.push_next(&mut h264_caps)
        };
        let result =
            (instance_fns.get_physical_device_video_capabilities_khr)(physical, profile, &mut caps);
        if result != vk::Result::SUCCESS {
            eprintln!(
                "nightjar vk_decode probe: {name:?} refuses a capability query for this \
                 profile ({result}); decode_flags unknown"
            );
            return unsupported(format!(
                "{name:?} does not answer decode capabilities for operation {:#x} ({result})",
                operation.as_raw()
            ));
        }
        let _ = coded;
        // Copy the chained answers out before `caps` (which holds the &mut chains) dies.
        let max_dpb_slots = caps.max_dpb_slots;
        let max_active_reference_pictures = caps.max_active_reference_pictures;
        let min_coded = caps.min_coded_extent;
        let max_coded = caps.max_coded_extent;
        let granularity = caps.picture_access_granularity;
        let min_bitstream_offset_alignment = caps.min_bitstream_buffer_offset_alignment;
        let min_bitstream_size_alignment = caps.min_bitstream_buffer_size_alignment;
        let std_header = caps.std_header_version;
        let capability_flags = caps.flags;
        let decode_flags = decode_caps.flags;
        let codec_max_level_idc = if is_h265 {
            h265_caps.max_level_idc
        } else if is_av1 {
            av1_caps.max_level
        } else {
            h264_caps.max_level_idc
        };
        let field_offset_granularity = if is_h265 || is_av1 {
            vk::Offset2D { x: 0, y: 0 }
        } else {
            h264_caps.field_offset_granularity
        };
        Ok(Some((
            family,
            Probe {
                device_name: name,
                queue_family: family,
                queue_count,
                decode_flags,
                capability_flags,
                max_dpb_slots,
                max_active_reference_pictures,
                min_coded,
                max_coded,
                granularity,
                min_bitstream_offset_alignment,
                min_bitstream_size_alignment,
                std_header_version: std_header.spec_version,
                std_header_name: std_header
                    .extension_name_as_c_str()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                std_header,
                codec_max_level_idc,
                field_offset_granularity,
            },
        )))
    }
}

/// Each queue family's flags, video codec operations and `queueCount` (the
/// `vulkan_video` pattern, replicated because that helper is crate-private to
/// its module).
///
/// # Safety
/// `device` must be a physical device of `instance`.
pub(super) unsafe fn queue_families(
    instance: &ash::Instance,
    device: vk::PhysicalDevice,
) -> Vec<(vk::QueueFlags, vk::VideoCodecOperationFlagsKHR, u32)> {
    // SAFETY: Caller guarantees `device` belongs to `instance`.
    unsafe {
        let count = instance.get_physical_device_queue_family_properties2_len(device);
        let mut video = vec![vk::QueueFamilyVideoPropertiesKHR::default(); count];
        let mut families: Vec<_> = video
            .iter_mut()
            .map(|video| vk::QueueFamilyProperties2::default().push_next(video))
            .collect();
        instance.get_physical_device_queue_family_properties2(device, &mut families);
        let props: Vec<_> = families
            .iter()
            .map(|family| {
                (
                    family.queue_family_properties.queue_flags,
                    family.queue_family_properties.queue_count,
                )
            })
            .collect();
        drop(families);
        props
            .into_iter()
            .zip(video.iter().map(|video| video.video_codec_operations))
            .map(|((flags, queue_count), operations)| (flags, operations, queue_count))
            .collect()
    }
}

/// The first family with a graphics or transfer queue (the verify copy submits there);
/// `decode_family` when none exists (the copy then submits on the decode queue itself).
///
/// # Safety
/// `device` must be a physical device of `instance`.
pub(super) unsafe fn copy_queue_family(
    instance: &ash::Instance,
    device: vk::PhysicalDevice,
    decode_family: u32,
) -> u32 {
    // SAFETY: Caller guarantees `device` belongs to `instance`.
    unsafe {
        queue_families(instance, device)
            .iter()
            .position(|&(flags, _, _)| {
                flags.contains(vk::QueueFlags::GRAPHICS) || flags.contains(vk::QueueFlags::TRANSFER)
            })
            .map_or(decode_family, |index| index as u32)
    }
}

/// The `VkVideoProfileInfoKHR` chain for `params`: codec, 4:2:0, bit depths from
/// the SPS, progressive layout for frame pictures. Returns the usage-hints and
/// H.264 profile structs alongside the profile so every caller keeps the whole
/// chain alive: chain them (then the usage struct) via
/// `profile.push_next(&mut usage).push_next(&mut h264_profile)`, mirroring
/// FFmpeg (`libavcodec/vulkan_decode.c:789-794` in master:
/// `VK_VIDEO_DECODE_USAGE_DEFAULT_KHR` hints in a `VkVideoDecodeUsageInfoKHR`
/// between the profile and the codec profile struct). The chained profile is
/// what the caps query, format query, session create and picture-image
/// creation all consume.
fn video_profile(
    params: &CodecParams,
) -> (
    vk::VideoProfileInfoKHR<'static>,
    vk::VideoDecodeUsageInfoKHR<'static>,
    vk::VideoDecodeH264ProfileInfoKHR<'static>,
) {
    let depth = |bit_depth: u8| match bit_depth {
        8 => vk::VideoComponentBitDepthFlagsKHR::TYPE_8,
        10 => vk::VideoComponentBitDepthFlagsKHR::TYPE_10,
        _ => vk::VideoComponentBitDepthFlagsKHR::empty(),
    };
    let h264 = params.h264.as_ref();
    let picture_layout = match h264 {
        Some(h264) if h264.frame_mbs_only_flag => {
            vk::VideoDecodeH264PictureLayoutFlagsKHR::PROGRESSIVE
        }
        _ => {
            vk::VideoDecodeH264PictureLayoutFlagsKHR::PROGRESSIVE
                | vk::VideoDecodeH264PictureLayoutFlagsKHR::INTERLACED_INTERLEAVED_LINES
                | vk::VideoDecodeH264PictureLayoutFlagsKHR::INTERLACED_SEPARATE_PLANES
        }
    };
    (
        vk::VideoProfileInfoKHR::default()
            .video_codec_operation(vk::VideoCodecOperationFlagsKHR::DECODE_H264)
            .chroma_subsampling(vk::VideoChromaSubsamplingFlagsKHR::TYPE_420)
            .luma_bit_depth(depth(params.bit_depth_luma))
            .chroma_bit_depth(depth(params.bit_depth_chroma)),
        vk::VideoDecodeUsageInfoKHR::default()
            .video_usage_hints(vk::VideoDecodeUsageFlagsKHR::DEFAULT),
        vk::VideoDecodeH264ProfileInfoKHR::default()
            .std_profile_idc(params.profile_idc)
            .picture_layout(picture_layout),
    )
}

/// The driver's formats for `profile` under `usage`, or an error to surface verbatim.
///
/// # Safety
/// `physical` must belong to the instance behind `instance_fns`.
pub(super) unsafe fn video_formats_for_profile(
    instance_fns: &ash::khr::video_queue::InstanceFn,
    physical: vk::PhysicalDevice,
    profile: &vk::VideoProfileInfoKHR<'_>,
    usage: vk::ImageUsageFlags,
) -> Result<Vec<vk::VideoFormatPropertiesKHR<'static>>> {
    // SAFETY: Caller guarantees `physical` belongs to the fns' instance.
    unsafe {
        let mut list =
            vk::VideoProfileListInfoKHR::default().profiles(std::slice::from_ref(profile));
        let info = vk::PhysicalDeviceVideoFormatInfoKHR::default()
            .image_usage(usage)
            .push_next(&mut list);
        let get = instance_fns.get_physical_device_video_format_properties_khr;
        let mut count = 0u32;
        let mut result = get(physical, &info, &mut count, ptr::null_mut());
        let mut formats = vec![vk::VideoFormatPropertiesKHR::default(); count as usize];
        if result == vk::Result::SUCCESS {
            result = get(physical, &info, &mut count, formats.as_mut_ptr());
        }
        if result != vk::Result::SUCCESS && result != vk::Result::INCOMPLETE {
            return Err(VkDecodeError::Vulkan(result));
        }
        formats.truncate(count as usize);
        Ok(formats)
    }
}

/// The driver's formats for `profile` under `usage` for one probe role, or an
/// empty list when the driver refuses that usage query with
/// `ERROR_IMAGE_USAGE_NOT_SUPPORTED_KHR`: an unsupported usage for one role
/// leaves that role unfilled — refused as unsupported by the caller when the
/// role is required — and never aborts the probe for the other roles or
/// modes. Every other error surfaces verbatim.
///
/// # Safety
/// `physical` must belong to the instance behind `instance_fns`.
unsafe fn video_formats_for_role(
    instance_fns: &ash::khr::video_queue::InstanceFn,
    physical: vk::PhysicalDevice,
    profile: &vk::VideoProfileInfoKHR<'_>,
    usage: vk::ImageUsageFlags,
    role: &str,
) -> Result<Vec<vk::VideoFormatPropertiesKHR<'static>>> {
    // SAFETY: Caller guarantees `physical` belongs to the fns' instance.
    unsafe {
        match video_formats_for_profile(instance_fns, physical, profile, usage) {
            Ok(formats) => Ok(formats),
            Err(error) if format_query_usage_not_supported(&error) => {
                eprintln!(
                    "nightjar vk_decode probe: {role} format query refused ({error}); \
                     treating it as no format for that role"
                );
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }
}

/// Picks the DPB format and (by mode) output format for a probed device, preferring
/// `Distinct` when the caps allow it and a sampled output format exists, else `Coincide`
/// when the caps allow coincident DPB sampling. `None` is the typed-unsupported outcome.
///
/// # Safety
/// `physical` must belong to the instance behind `instance_fns`.
unsafe fn probe_formats(
    instance: &ash::Instance,
    instance_fns: &ash::khr::video_queue::InstanceFn,
    physical: vk::PhysicalDevice,
    params: &CodecParams,
    decode_flags: vk::VideoDecodeCapabilityFlagsKHR,
) -> Result<
    Option<(
        vk::VideoFormatPropertiesKHR<'static>,
        vk::VideoFormatPropertiesKHR<'static>,
        OutputMode,
    )>,
> {
    // SAFETY: Caller guarantees `physical` belongs to the fns' instance.
    unsafe {
        let (profile, mut usage_info, mut h264_profile) = video_profile(params);
        let profile = profile
            .push_next(&mut usage_info)
            .push_next(&mut h264_profile);
        probe_formats_for_profile(instance, instance_fns, physical, &profile, decode_flags)
    }
}

/// The two-plane format a probed `profile`'s chroma and depths require: 4:2:0 at
/// 8 bits takes [`PREFERRED_FORMAT`], at 10 bits [`PREFERRED_FORMAT_10BIT`]; 4:4:4
/// takes the [`PREFERRED_FORMAT_444`] / [`PREFERRED_FORMAT_444_10BIT`] pair (the
/// sessions build the profile's `chromaSubsampling` from the stream's chroma, so a
/// 4:4:4 stream probes for — and only accepts — the 4:4:4 two-plane formats, never
/// a 4:2:0 substitute). Every other chroma (4:2:2, mono, absent) and every other
/// depth pairing (including an empty depth flags word) has no sampler-visible
/// format, so the probe refuses it as unsupported rather than picking a format
/// the presenter cannot draw.
fn preferred_format_for_profile(profile: &vk::VideoProfileInfoKHR<'_>) -> Option<vk::Format> {
    let depth8 = vk::VideoComponentBitDepthFlagsKHR::TYPE_8;
    let depth10 = vk::VideoComponentBitDepthFlagsKHR::TYPE_10;
    let (eight, ten) = if profile.chroma_subsampling == vk::VideoChromaSubsamplingFlagsKHR::TYPE_420
    {
        (PREFERRED_FORMAT, PREFERRED_FORMAT_10BIT)
    } else if profile.chroma_subsampling == vk::VideoChromaSubsamplingFlagsKHR::TYPE_444 {
        (PREFERRED_FORMAT_444, PREFERRED_FORMAT_444_10BIT)
    } else {
        return None;
    };
    if profile.luma_bit_depth == depth8 && profile.chroma_bit_depth == depth8 {
        Some(eight)
    } else if profile.luma_bit_depth == depth10 && profile.chroma_bit_depth == depth10 {
        Some(ten)
    } else {
        None
    }
}

/// An owned copy of a probed format's properties: the full record rides along because
/// `image_create_flags` is a must-include set for images of the format (dropping them
/// faults some drivers).
fn owned_format_properties(
    format: &vk::VideoFormatPropertiesKHR<'_>,
) -> vk::VideoFormatPropertiesKHR<'static> {
    vk::VideoFormatPropertiesKHR {
        format: format.format,
        component_mapping: format.component_mapping,
        image_create_flags: format.image_create_flags,
        image_type: format.image_type,
        image_tiling: format.image_tiling,
        image_usage_flags: format.image_usage_flags,
        ..Default::default()
    }
}

/// The probed format that is exactly `preferred` carrying `required` usage, or `None`:
/// the sampled output (and a coincident DPB/output image) must be the two-plane format
/// of the profile's depth, so a driver whose caps list lacks it is refused as
/// unsupported here instead of producing a picture the presenter cannot sample.
fn pick_preferred_format(
    formats: &[vk::VideoFormatPropertiesKHR<'_>],
    required: vk::ImageUsageFlags,
    preferred: vk::Format,
) -> Option<vk::VideoFormatPropertiesKHR<'static>> {
    formats
        .iter()
        .find(|format| {
            format.format == preferred
                && picture_image_shape(format)
                && format.image_usage_flags.contains(required)
        })
        .map(owned_format_properties)
}

/// Whether a probed format describes the 2D optimal-tiling images the session and the
/// presenter create: the spec requires `VkImageCreateInfo` to match the format
/// properties' `imageType`/`imageTiling`, and every later stage here assumes them.
fn picture_image_shape(format: &vk::VideoFormatPropertiesKHR<'_>) -> bool {
    format.image_type == vk::ImageType::TYPE_2D && format.image_tiling == vk::ImageTiling::OPTIMAL
}

/// [`probe_formats`] for an already-built `profile` (the HEVC/AV1 sessions' open).
///
/// # Safety
/// `physical` must belong to `instance` (and to the instance behind
/// `instance_fns`).
pub(super) unsafe fn probe_formats_for_profile(
    instance: &ash::Instance,
    instance_fns: &ash::khr::video_queue::InstanceFn,
    physical: vk::PhysicalDevice,
    profile: &vk::VideoProfileInfoKHR<'_>,
    decode_flags: vk::VideoDecodeCapabilityFlagsKHR,
) -> Result<
    Option<(
        vk::VideoFormatPropertiesKHR<'static>,
        vk::VideoFormatPropertiesKHR<'static>,
        OutputMode,
    )>,
> {
    // SAFETY: Caller guarantees `physical` belongs to the fns' instance.
    unsafe {
        // One usage query per role, mirroring FFmpeg's format selection
        // (`libavcodec/vulkan_decode.c:1050-1056` in master): a dedicated DPB
        // is probed with `VIDEO_DECODE_DPB` alone, the distinct output
        // separately with `VIDEO_DECODE_DST` (plus `TRANSFER_SRC | SAMPLED`),
        // and only the coincident mode — one image serving every role at
        // once — combines them. A combined `DPB | DST` query for the DPB
        // role made AMD refuse the whole probe with
        // `ERROR_IMAGE_USAGE_NOT_SUPPORTED_KHR` even though the usages are
        // supported individually; a refused query now degrades to "no format
        // for that role" (see `video_formats_for_role`) instead of aborting
        // the probe. DST support on a DPB image is verified through the
        // format-features query at session open, not through this probe.
        let dpb_usage = dpb_format_query_usage();
        let sampled = output_format_query_usage();
        let coincide_usage = coincide_format_query_usage();
        // The DPB pick prefers the two-plane format of the profile's depth, then any
        // format carrying the required usage (a DPB image is never presented, so its
        // format may differ) — the full properties ride along (see
        // `owned_format_properties`). The output picks are strict instead
        // (`pick_preferred_format`): a leased output, or a coincident image serving as
        // one, must be exactly that format or the presenter cannot sample it, so a caps
        // list without it ends here as unsupported (`Ok(None)` below).
        let preferred = preferred_format_for_profile(profile);
        let pick = |formats: &[vk::VideoFormatPropertiesKHR], required: vk::ImageUsageFlags| {
            formats
                .iter()
                .find(|format| {
                    preferred == Some(format.format)
                        && picture_image_shape(format)
                        && format.image_usage_flags.contains(required)
                })
                .or_else(|| {
                    formats.iter().find(|format| {
                        picture_image_shape(format) && format.image_usage_flags.contains(required)
                    })
                })
                .map(owned_format_properties)
        };
        let pick_output = |formats: &[vk::VideoFormatPropertiesKHR],
                           required: vk::ImageUsageFlags| {
            preferred.and_then(|want| pick_preferred_format(formats, required, want))
        };
        let distinct_cap =
            decode_flags.contains(vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_DISTINCT);
        let coincide_cap =
            decode_flags.contains(vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_COINCIDE);
        if distinct_cap {
            let dpb = video_formats_for_role(instance_fns, physical, profile, dpb_usage, "DPB")?;
            let out = video_formats_for_role(instance_fns, physical, profile, sampled, "output")?;
            if let (Some(dpb_props), Some(out_props)) =
                (pick(&dpb, dpb_usage), pick_output(&out, sampled))
            {
                // Per-role caps lists: the picked enums alone cannot show a
                // role-list divergence (a DPB-role entry the DST role lacks,
                // or vice versa), so print every probed entry per role in
                // full (format, create flags, optimal features included).
                for entry in &dpb {
                    eprintln!(
                        "nightjar vk_decode probe: DISTINCT dpb entry: {}",
                        describe_video_format_entry(instance, physical, entry)
                    );
                }
                for entry in &out {
                    eprintln!(
                        "nightjar vk_decode probe: DISTINCT output entry: {}",
                        describe_video_format_entry(instance, physical, entry)
                    );
                }
                eprintln!(
                    "nightjar vk_decode probe: DISTINCT picked dpb_format={} dpb_usage=0x{:x} \
                     dpb_mapping={} output_format={} output_usage=0x{:x} output_mapping={}",
                    dpb_props.format.as_raw(),
                    dpb_props.image_usage_flags.as_raw(),
                    describe_component_mapping(dpb_props.component_mapping),
                    out_props.format.as_raw(),
                    out_props.image_usage_flags.as_raw(),
                    describe_component_mapping(out_props.component_mapping),
                );
                return Ok(Some((dpb_props, out_props, OutputMode::Distinct)));
            }
            eprintln!("nightjar vk_decode probe: DISTINCT advertised but no sampled output format");
            for entry in &dpb {
                eprintln!(
                    "nightjar vk_decode probe: DISTINCT dpb entry: {}",
                    describe_video_format_entry(instance, physical, entry)
                );
            }
            for entry in &out {
                eprintln!(
                    "nightjar vk_decode probe: DISTINCT output entry: {}",
                    describe_video_format_entry(instance, physical, entry)
                );
            }
        }
        if coincide_cap {
            let sampled_formats = video_formats_for_role(
                instance_fns,
                physical,
                profile,
                coincide_usage,
                "coincide",
            )?;
            if let Some(props) = pick_output(&sampled_formats, coincide_usage) {
                for entry in &sampled_formats {
                    eprintln!(
                        "nightjar vk_decode probe: COINCIDE entry: {}",
                        describe_video_format_entry(instance, physical, entry)
                    );
                }
                eprintln!(
                    "nightjar vk_decode probe: COINCIDE picked format={} usage=0x{:x} \
                     mapping={}",
                    props.format.as_raw(),
                    props.image_usage_flags.as_raw(),
                    describe_component_mapping(props.component_mapping),
                );
                return Ok(Some((props, props, OutputMode::Coincide)));
            }
            eprintln!(
                "nightjar vk_decode probe: COINCIDE advertised but no sampled DPB format \
                 (formats: {:?})",
                sampled_formats
                    .iter()
                    .map(|f| f.format.as_raw())
                    .collect::<Vec<_>>()
            );
        }
        if !distinct_cap && !coincide_cap {
            eprintln!(
                "nightjar vk_decode probe: decode_flags 0x{:x} allow neither DISTINCT nor COINCIDE",
                decode_flags.as_raw()
            );
        }
        Ok(None)
    }
}

/// Allocates the host-visible bitstream staging buffer and returns it mapped.
///
/// # Safety
/// Handles are made on `device`; the caller frees them (this session's Drop does).
pub(super) unsafe fn make_bitstream_buffer(
    device: &ash::Device,
    mem_props: &vk::PhysicalDeviceMemoryProperties,
    profile: &vk::VideoProfileInfoKHR<'_>,
    capacity: usize,
) -> Result<(vk::Buffer, vk::DeviceMemory, *mut u8)> {
    // SAFETY: Caller guarantees the device/mem_props/profile pairing.
    unsafe {
        // VUID-VkBufferCreateInfo-usage-04813: a buffer with VIDEO_DECODE_SRC_KHR
        // must chain a VkVideoProfileListInfoKHR containing the decode profile.
        let mut profile_list =
            vk::VideoProfileListInfoKHR::default().profiles(std::slice::from_ref(profile));
        let buffer = device.create_buffer(
            &vk::BufferCreateInfo::default()
                .size(capacity as u64)
                .usage(
                    vk::BufferUsageFlags::VIDEO_DECODE_SRC_KHR | vk::BufferUsageFlags::TRANSFER_DST,
                )
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .push_next(&mut profile_list),
            None,
        )?;
        let requirements = device.get_buffer_memory_requirements(buffer);
        let Some(memory_type) = find_memory_type(
            mem_props,
            requirements.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        ) else {
            device.destroy_buffer(buffer, None);
            return unsupported("no host-visible memory type for the bitstream buffer");
        };
        let memory = match device.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(requirements.size)
                .memory_type_index(memory_type),
            None,
        ) {
            Ok(memory) => memory,
            Err(e) => {
                device.destroy_buffer(buffer, None);
                return Err(VkDecodeError::Vulkan(e));
            }
        };
        if let Err(e) = device.bind_buffer_memory(buffer, memory, 0) {
            device.destroy_buffer(buffer, None);
            device.free_memory(memory, None);
            return Err(VkDecodeError::Vulkan(e));
        }
        let mapped = match device.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
        {
            Ok(mapped) => mapped,
            Err(e) => {
                device.destroy_buffer(buffer, None);
                device.free_memory(memory, None);
                return Err(VkDecodeError::Vulkan(e));
            }
        };
        Ok((buffer, memory, mapped.cast::<u8>()))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Quiescence uses bounded waits so Drop never hangs forever on a wedged
        // GPU. Only destroy handles when every wait confirms completion or
        // `VK_ERROR_DEVICE_LOST`; on timeout, retain in-flight resources.
        self.core.quiesce_and_destroy(true);
    }
}

#[cfg(test)]
#[path = "vk_decode_tests.rs"]
mod tests;
