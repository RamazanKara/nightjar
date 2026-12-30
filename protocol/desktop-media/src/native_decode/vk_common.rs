//! Shared Vulkan Video decode plumbing used by the H.264 (`vk_decode`), HEVC
//! (`vk_decode_hevc`), and AV1 (`vk_decode_av1`) sessions: instance/device
//! bootstrap, video-session creation and memory binding, queue-object setup,
//! DPB/output picture pools, async decode-ring lifecycle, synchronized queue
//! submission, verification plane-0 readback, and reverse-order teardown.
//!
//! Codec-specific profile chains, standard parameter-set structures, picture
//! info packing, and DPB / slot-mirror policies stay in each codec module.

use std::ffi::CStr;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ash::vk;

use super::vk_decode::{
    DECODE_RING_DEPTH, DecodeRingSlot, DeviceGuard, FreeList, OpenSource, OutputMode, PictureSlot,
    Probe, RingTracker, SemaphoreGuard, SessionOpenGuard, SlotPool, ValidationDiagnostic,
    VkDecodeError, WAIT, align_up_usize, color_range, describe_component_mapping,
    destroy_instance_with_validation, dpb_format_features_ok, find_memory_type,
    format_optimal_features, layered_dpb_required, make_bitstream_buffer, make_decode_ring,
    next_session_generation, output_format_features_ok, output_image_count,
    output_usage_with_storage, plane_staging_format, plane0_bytes_per_sample,
    query_output_sharing_families, readback_post_copy_barrier, readback_pre_copy_barrier,
    unsupported, vk_validation_extension_listed,
};

type Result<T> = std::result::Result<T, VkDecodeError>;

/// The layout a pooled image enters at session open: DPB images are bound as
/// reference/setup slots, so they sit in `VIDEO_DECODE_DPB_KHR`; distinct
/// output images are decode destinations, so they sit in
/// `VIDEO_DECODE_DST_KHR`.
pub(super) fn pool_initial_layout(is_dpb: bool) -> vk::ImageLayout {
    if is_dpb {
        vk::ImageLayout::VIDEO_DECODE_DPB_KHR
    } else {
        vk::ImageLayout::VIDEO_DECODE_DST_KHR
    }
}

/// Reference pictures enter the pool readable and writable. Only a layered
/// DPB spans more than one layer, even when output images share its format.
fn pool_barrier(image: vk::Image, is_dpb: bool, layered: bool) -> vk::ImageMemoryBarrier2<'static> {
    let mut range = color_range();
    let mut access = vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR;
    if is_dpb {
        access |= vk::AccessFlags2::VIDEO_DECODE_READ_KHR;
        if layered {
            range.layer_count = vk::REMAINING_ARRAY_LAYERS;
        }
    }
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .dst_stage_mask(vk::PipelineStageFlags2::VIDEO_DECODE_KHR)
        .dst_access_mask(access)
        .old_layout(vk::ImageLayout::UNDEFINED)
        .new_layout(pool_initial_layout(is_dpb))
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(range)
}

/// Whether the picked distinct DPB/output formats' optimal-tiling features fail
/// the decode-usage requirements (`VIDEO_DECODE_DPB` on DPB,
/// `VIDEO_DECODE_OUTPUT` on output).
pub(super) fn format_features_refused(
    dpb_features: vk::FormatFeatureFlags,
    output_features: vk::FormatFeatureFlags,
) -> bool {
    !dpb_format_features_ok(dpb_features) || !output_format_features_ok(output_features)
}

/// Whether a session's DPB pool is a single layered image.
pub(super) fn is_layered(layered_dpb: bool, mode: OutputMode) -> bool {
    layered_dpb && mode == OutputMode::Distinct
}

/// The picture resource binding one pooled slot image for a decode submit.
pub(super) fn picture_resource(
    coded: vk::Extent2D,
    slot: &PictureSlot,
) -> vk::VideoPictureResourceInfoKHR<'static> {
    vk::VideoPictureResourceInfoKHR::default()
        .coded_offset(vk::Offset2D { x: 0, y: 0 })
        .coded_extent(coded)
        .base_array_layer(0)
        .image_view_binding(slot.view)
}

/// The `(image, layer_count)` a DPB slot's barrier covers: the one layered
/// image (all layers) in layered mode, the slot's own image otherwise.
pub(super) fn dpb_image_and_layers(
    dpb_images: &[PictureSlot],
    layered: bool,
    slot: usize,
) -> (vk::Image, u32) {
    if layered {
        (dpb_images[0].image, vk::REMAINING_ARRAY_LAYERS)
    } else {
        (dpb_images[slot].image, 1)
    }
}

/// `(view, baseArrayLayer)` for DPB `slot`: the shared 2D-array view at the
/// slot's layer in layered mode, the slot image's own view at layer 0 in
/// separate mode (FFmpeg `baseArrayLayer = layered_dpb ? slot : 0`).
pub(super) fn dpb_view_and_layer(
    dpb_images: &[PictureSlot],
    layered: bool,
    slot: usize,
) -> (vk::ImageView, u32) {
    if layered {
        (dpb_images[0].view, slot as u32)
    } else {
        (dpb_images[slot].view, 0)
    }
}

/// The picture resource binding DPB `slot` for a decode submit.
pub(super) fn dpb_picture_resource(
    dpb_images: &[PictureSlot],
    layered: bool,
    coded: vk::Extent2D,
    slot: usize,
) -> vk::VideoPictureResourceInfoKHR<'static> {
    let (view, base_array_layer) = dpb_view_and_layer(dpb_images, layered, slot);
    vk::VideoPictureResourceInfoKHR::default()
        .coded_offset(vk::Offset2D { x: 0, y: 0 })
        .coded_extent(coded)
        .base_array_layer(base_array_layer)
        .image_view_binding(view)
}

/// Per-image create inputs for [`make_picture_image`].
struct PictureImageSpec {
    format: vk::Format,
    create_flags: vk::ImageCreateFlags,
    usage: vk::ImageUsageFlags,
    view_usage: vk::ImageUsageFlags,
    component_mapping: vk::ComponentMapping,
    array_layers: u32,
    sharing_mode: vk::SharingMode,
    shared_families: Arc<[u32]>,
}

/// Creates one coded-size picture image (+ memory + whole-picture view) at
/// `spec.format`. `semaphore_guard` is the session timeline semaphore for
/// output slots, `None` for session-owned DPB slots; either way the slot owns
/// a [`DeviceGuard`] clone so its handles are destroyed on a live device
/// whenever the slot finally drops.
///
/// # Safety
/// `device` and `device_guard` must refer to the same live Vulkan device,
/// `mem_props` must come from its physical device, and `profile` must be a
/// valid `VkVideoProfileInfoKHR` chain.
unsafe fn make_picture_image(
    device: &ash::Device,
    device_guard: &Arc<DeviceGuard>,
    coded: vk::Extent2D,
    spec: PictureImageSpec,
    mem_props: &vk::PhysicalDeviceMemoryProperties,
    profile: &vk::VideoProfileInfoKHR<'_>,
    semaphore_guard: Option<Arc<SemaphoreGuard>>,
) -> Result<PictureSlot> {
    let PictureImageSpec {
        format,
        create_flags,
        usage,
        view_usage,
        component_mapping,
        array_layers,
        sharing_mode,
        shared_families,
    } = spec;
    debug_assert!(
        usage.contains(view_usage),
        "a picture view's usage is a subset of its image's"
    );
    debug_assert!(
        sharing_mode != vk::SharingMode::CONCURRENT || shared_families.len() > 1,
        "CONCURRENT images require > 1 unique queue family (VUID-VkImageCreateInfo-sharingMode-00942)"
    );
    // SAFETY: Caller guarantees `device`, `mem_props`, and `profile` are valid
    // on the same live Vulkan device; every failure path frees any partial
    // image/memory created here before returning.
    unsafe {
        // Every image used as a video picture must carry the profile it belongs
        // to (VUID-VkImageCreateInfo-usage-04815); drivers look the profile up
        // to pick their decode paths, and an unprofiled image is undefined there.
        let mut profile_list =
            vk::VideoProfileListInfoKHR::default().profiles(std::slice::from_ref(profile));
        // Single-allocation bind (`bind_image_memory2` offset 0 below) cannot
        // bind a DISJOINT multi-planar image (`VUID-vkBindImageMemory2-pBindInfos-02858`);
        // strip DISJOINT consistently so every picture pool allocates packed.
        let create_flags = create_flags & !vk::ImageCreateFlags::DISJOINT;
        let mut info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D {
                width: coded.width,
                height: coded.height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(array_layers.max(1))
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(sharing_mode)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .flags(create_flags)
            .push_next(&mut profile_list);
        if sharing_mode == vk::SharingMode::CONCURRENT {
            info = info.queue_family_indices(&shared_families);
        }
        let image = device.create_image(&info, None)?;
        // Requirements recomputed from the image actually created (a layered
        // image's size is whatever the driver returns for its `arrayLayers`,
        // never slots × an assumed per-slot size).
        let mut requirements2 = vk::MemoryRequirements2::default();
        device.get_image_memory_requirements2(
            &vk::ImageMemoryRequirementsInfo2::default().image(image),
            &mut requirements2,
        );
        let requirements = requirements2.memory_requirements;
        let Some(memory_type) = find_memory_type(
            mem_props,
            requirements.memory_type_bits,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        ) else {
            device.destroy_image(image, None);
            return unsupported("no DEVICE_LOCAL memory type for a picture image");
        };
        let memory = match device.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(requirements.size)
                .memory_type_index(memory_type),
            None,
        ) {
            Ok(memory) => memory,
            Err(e) => {
                device.destroy_image(image, None);
                return Err(VkDecodeError::Vulkan(e));
            }
        };
        if let Err(e) = device.bind_image_memory2(&[vk::BindImageMemoryInfo::default()
            .image(image)
            .memory(memory)
            .memory_offset(0)])
        {
            device.destroy_image(image, None);
            device.free_memory(memory, None);
            return Err(VkDecodeError::Vulkan(e));
        }
        // The view states the usage it is bound for: a reference slot's view
        // must carry VIDEO_DECODE_DPB (VUID-VkVideoBeginCodingInfoKHR-slotIndex-07245)
        // and a decode destination's VIDEO_DECODE_DST, independent of how a
        // driver inherits usage from a mutable/extended-usage image. Layered
        // images get ONE 2D-array view over all layers; slots select their
        // layer via the picture resource's `baseArrayLayer`.
        let mut view_usage_info = vk::ImageViewUsageCreateInfo::default().usage(view_usage);
        let layered_view = array_layers > 1;
        let view_range = if layered_view {
            vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: vk::REMAINING_ARRAY_LAYERS,
            }
        } else {
            color_range()
        };
        let view = match device.create_image_view(
            &vk::ImageViewCreateInfo::default()
                .image(image)
                .view_type(if layered_view {
                    vk::ImageViewType::TYPE_2D_ARRAY
                } else {
                    vk::ImageViewType::TYPE_2D
                })
                .format(format)
                .components(component_mapping)
                .subresource_range(view_range)
                .push_next(&mut view_usage_info),
            None,
        ) {
            Ok(view) => view,
            Err(e) => {
                // Image first, then its bound memory (nothing else owns them yet).
                device.destroy_image(image, None);
                device.free_memory(memory, None);
                return Err(VkDecodeError::Vulkan(e));
            }
        };
        Ok(PictureSlot {
            extent: coded,
            image,
            memory,
            view,
            semaphore_guard,
            device_guard: Arc::clone(device_guard),
            sharing_mode,
            shared_families,
        })
    }
}

/// Verification staging allocation parked on a session when a readback copy
/// times out while `fence_in_flight` is still true; destroyed once a later wait
/// or teardown confirms GPU completion or device loss.
pub(super) struct PendingStaging {
    pub(super) image: vk::Image,
    pub(super) memory: vk::DeviceMemory,
}

/// Destroys all parked staging allocations after GPU completion or device loss.
///
/// # Safety
/// Every handle in `pending` must belong to `device` and no GPU work may still
/// reference them.
pub(super) unsafe fn destroy_pending_staging(
    device: &ash::Device,
    pending: &mut Vec<PendingStaging>,
) {
    // SAFETY: Caller guarantees GPU work referencing these staging images has
    // completed or the device is lost; image is destroyed before its memory.
    unsafe {
        for item in pending.drain(..) {
            device.destroy_image(item.image, None);
            device.free_memory(item.memory, None);
        }
    }
}

/// Shared Vulkan Video decode plumbing: `copy_plane_to_host` host-read barrier.
pub(super) fn staging_host_read_barrier() -> vk::MemoryBarrier2<'static> {
    vk::MemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::COPY)
        .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
        .dst_stage_mask(vk::PipelineStageFlags2::HOST)
        .dst_access_mask(vk::AccessFlags2::HOST_READ)
}

/// Inputs for [`QueueSubmitCtx::allocate_picture_pools`].
pub(super) struct PicturePoolParams<'a> {
    pub(super) instance: &'a ash::Instance,
    pub(super) physical_device: vk::PhysicalDevice,
    pub(super) device_guard: &'a Arc<DeviceGuard>,
    pub(super) semaphore_guard: &'a Arc<SemaphoreGuard>,
    pub(super) queue_family: u32,
    pub(super) copy_family: u32,
    pub(super) mode: OutputMode,
    pub(super) layered_dpb: bool,
    pub(super) layered_array_layers: u32,
    pub(super) format: vk::Format,
    pub(super) output_format: vk::Format,
    pub(super) dpb_create_flags: vk::ImageCreateFlags,
    pub(super) output_create_flags: vk::ImageCreateFlags,
    pub(super) dpb_usage_flags: vk::ImageUsageFlags,
    pub(super) output_usage_flags: vk::ImageUsageFlags,
    pub(super) dpb_component_mapping: vk::ComponentMapping,
    pub(super) output_component_mapping: vk::ComponentMapping,
    pub(super) coded: vk::Extent2D,
    pub(super) slots: u32,
    pub(super) held: u32,
    pub(super) log_prefix: &'a str,
    pub(super) extra_log: &'a str,
}

/// Allocated DPB and distinct output pools, ready to be stored on the session
/// before submitting the initial layout transition.
pub(super) struct PicturePools {
    pub(super) dpb_images: Vec<PictureSlot>,
    pub(super) output_pool: Option<Arc<SlotPool>>,
    pub(super) output_handles: Vec<vk::Image>,
    pub(super) layered: bool,
}

/// Session-owned handles for one decode command-buffer submit.
pub(super) struct DecodeSubmitTarget<'a> {
    pub(super) ring_slot: &'a DecodeRingSlot,
    pub(super) queue: vk::Queue,
    pub(super) video_queue: &'a ash::khr::video_queue::DeviceFn,
    pub(super) decode_queue: &'a ash::khr::video_decode_queue::DeviceFn,
    pub(super) video_session: vk::VideoSessionKHR,
    pub(super) session_parameters: vk::VideoSessionParametersKHR,
    pub(super) semaphore: vk::Semaphore,
    pub(super) next_signalled: u64,
}

/// Reusable per-session scratch vectors for building one decode submit, sized once at open and
/// cleared/refilled per picture: reference info chains, picture resources, slots, barrier images,
/// and ring-poll status flags. Keeping every backing allocation alive across pictures also keeps
/// the raw pointers wired into the chained Vulkan structs valid until submission; all elements are
/// pushed before any pointer is taken.
pub(super) struct SubmitScratch<S, D> {
    pub(super) std_references: Vec<S>,
    pub(super) dpb_slot_infos: Vec<D>,
    pub(super) resources: Vec<vk::VideoPictureResourceInfoKHR<'static>>,
    pub(super) slots: Vec<vk::VideoReferenceSlotInfoKHR<'static>>,
    pub(super) reference_slots: Vec<vk::VideoReferenceSlotInfoKHR<'static>>,
    pub(super) begin_reference_slots: Vec<vk::VideoReferenceSlotInfoKHR<'static>>,
    pub(super) barrier_images: Vec<(vk::Image, bool, u32)>,
    pub(super) seen: Vec<vk::Image>,
    pub(super) image_barriers: Vec<vk::ImageMemoryBarrier2<'static>>,
    pub(super) statuses: Vec<bool>,
}

impl<S, D> SubmitScratch<S, D> {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            std_references: Vec::with_capacity(capacity),
            dpb_slot_infos: Vec::with_capacity(capacity),
            resources: Vec::with_capacity(capacity),
            slots: Vec::with_capacity(capacity),
            reference_slots: Vec::with_capacity(capacity + 1),
            begin_reference_slots: Vec::with_capacity(capacity + 1),
            barrier_images: Vec::with_capacity(capacity + 2),
            seen: Vec::with_capacity(capacity + 2),
            image_barriers: Vec::with_capacity(capacity + 2),
            statuses: Vec::with_capacity(DECODE_RING_DEPTH),
        }
    }

    pub(super) fn clear(&mut self) {
        self.std_references.clear();
        self.dpb_slot_infos.clear();
        self.resources.clear();
        self.slots.clear();
        self.reference_slots.clear();
        self.begin_reference_slots.clear();
        self.barrier_images.clear();
        self.seen.clear();
        self.image_barriers.clear();
        self.statuses.clear();
    }
}

/// Session handles and extents needed for [`QueueSubmitCtx::copy_plane_to_host`].
pub(super) struct ReadbackParams<'a> {
    pub(super) instance: &'a ash::Instance,
    pub(super) physical_device: vk::PhysicalDevice,
    pub(super) queue_family: u32,
    pub(super) copy_family: u32,
    pub(super) copy_queue: vk::Queue,
    pub(super) copy_commands: vk::CommandBuffer,
    pub(super) coded: vk::Extent2D,
    pub(super) display: (u32, u32),
    pub(super) output_format: vk::Format,
}

/// Borrowed submission and synchronization handles shared across all three
/// Vulkan Video sessions.
pub(super) struct QueueSubmitCtx<'a> {
    pub(super) device: &'a ash::Device,
    pub(super) queue_lock: *mut std::ffi::c_void,
    pub(super) fence: vk::Fence,
    pub(super) fence_in_flight: &'a AtomicBool,
}

/// Wait threshold (µs) counted as a contention stall on SDL's shared Vulkan queue mutex.
const QUEUE_LOCK_STALL_US: u64 = 250;

struct QueueLockStats {
    submits: AtomicU64,
    stalls: AtomicU64,
    total_wait_us: AtomicU64,
    max_wait_us: AtomicU64,
}

impl QueueLockStats {
    const fn new() -> Self {
        Self {
            submits: AtomicU64::new(0),
            stalls: AtomicU64::new(0),
            total_wait_us: AtomicU64::new(0),
            max_wait_us: AtomicU64::new(0),
        }
    }

    fn record(&self, wait_us: u64) {
        self.submits.fetch_add(1, Ordering::Relaxed);
        self.total_wait_us.fetch_add(wait_us, Ordering::Relaxed);
        if wait_us >= QUEUE_LOCK_STALL_US {
            self.stalls.fetch_add(1, Ordering::Relaxed);
        }
        self.max_wait_us.fetch_max(wait_us, Ordering::Relaxed);
    }

    fn log_and_reset(&self) {
        let submits = self.submits.swap(0, Ordering::Relaxed);
        let stalls = self.stalls.swap(0, Ordering::Relaxed);
        let total_us = self.total_wait_us.swap(0, Ordering::Relaxed);
        let max_us = self.max_wait_us.swap(0, Ordering::Relaxed);
        if submits >= 30 || stalls > 0 {
            let avg_ms = if submits > 0 {
                (total_us as f64 / submits as f64) / 1000.0
            } else {
                0.0
            };
            eprintln!(
                "nightjar: native Vulkan decode queue lock: {submits} submits, avg {avg_ms:.3} ms, max {:.3} ms ({stalls} waits >= 0.25 ms)",
                max_us as f64 / 1000.0
            );
        }
    }
}

static QUEUE_LOCK_STATS: QueueLockStats = QueueLockStats::new();

impl QueueSubmitCtx<'_> {
    /// Submits on `queue` of this session's device, taking the shared device's
    /// queue lock around the submit when there is one: on a shared (the
    /// renderer's) device every submitter holds that mutex, because the
    /// renderer waits for the whole device under it and wants every queue left
    /// alone for that wait. An owned session's queues are submitted on by this
    /// session alone, so its lock is null and nothing is taken.
    ///
    /// # Safety
    /// `queue` and `fence` must belong to `self.device`, `submits` must be
    /// submittable on `queue`, and `self.queue_lock` must be either null or a
    /// live recursive `SDL_Mutex`.
    unsafe fn submit2(
        &self,
        queue: vk::Queue,
        submits: &[vk::SubmitInfo2<'_>],
        fence: vk::Fence,
    ) -> Result<()> {
        // SAFETY: Caller guarantees `queue`/`fence` belong to `self.device`;
        // `queue_lock` is the lender's SDL mutex (recursive) or null for an
        // owned session.
        unsafe {
            if self.queue_lock.is_null() {
                self.device.queue_submit2(queue, submits, fence)?;
            } else {
                let lock = self.queue_lock.cast::<sdl3_sys::everything::SDL_Mutex>();
                let wait_start = std::time::Instant::now();
                sdl3_sys::everything::SDL_LockMutex(lock);
                QUEUE_LOCK_STATS.record(wait_start.elapsed().as_micros() as u64);
                let submitted = self.device.queue_submit2(queue, submits, fence);
                sdl3_sys::everything::SDL_UnlockMutex(lock);
                submitted?;
            }
            Ok(())
        }
    }

    /// Resets `self.fence`, submits `submit` on `queue`, tracks in-flight
    /// status, and waits on completion so `Drop` never blocks on an unsubmitted
    /// fence.
    ///
    /// # Safety
    /// `queue` and `submit` must be valid on `self.device`.
    pub(super) unsafe fn submit_sync_fence(
        &self,
        queue: vk::Queue,
        submit: vk::SubmitInfo2<'_>,
    ) -> Result<()> {
        // SAFETY: Caller guarantees `queue` and `submit` are valid on `self.device`.
        unsafe {
            self.device.reset_fences(&[self.fence])?;
            self.fence_in_flight.store(false, Ordering::Release);
            self.submit2(queue, &[submit], self.fence)?;
            self.fence_in_flight.store(true, Ordering::Release);
            self.wait_fence()
        }
    }

    /// Waits for the auxiliary submission fence (per-submit completion).
    pub(super) fn wait_fence(&self) -> Result<()> {
        // SAFETY: `self.fence` is a live fence owned by `self.device`.
        unsafe {
            match self
                .device
                .wait_for_fences(&[self.fence], true, WAIT.as_nanos() as u64)
            {
                Ok(()) => {
                    self.fence_in_flight.store(false, Ordering::Release);
                    Ok(())
                }
                Err(vk::Result::TIMEOUT) => Err(VkDecodeError::FenceTimeout),
                Err(e) => Err(VkDecodeError::Vulkan(e)),
            }
        }
    }

    /// Waits until the timeline `semaphore` reaches `value`.
    pub(super) fn wait_timeline(&self, semaphore: vk::Semaphore, value: u64) -> Result<()> {
        // SAFETY: `semaphore` is a live timeline semaphore owned by `self.device`.
        unsafe {
            let semaphores = [semaphore];
            let values = [value];
            let wait = vk::SemaphoreWaitInfo::default()
                .semaphores(&semaphores)
                .values(&values);
            match self.device.wait_semaphores(&wait, WAIT.as_nanos() as u64) {
                Ok(()) => Ok(()),
                Err(vk::Result::TIMEOUT) => Err(VkDecodeError::Timeout),
                Err(e) => Err(VkDecodeError::Vulkan(e)),
            }
        }
    }

    /// First-use reset (FFmpeg `decode_reset`,
    /// `libavcodec/vulkan_decode.c:404-406` in master): an empty coding scope
    /// (zero coded extent, no reference slots) with
    /// `VK_VIDEO_CODING_CONTROL_RESET_BIT_KHR`, submitted on the decode queue
    /// together with the picture pool transitions. Both are complete after
    /// one fence wait, before the first decode.
    ///
    /// # Safety
    /// All Vulkan handles must belong to `self.device` and `commands` must be
    /// resettable and not currently executing.
    unsafe fn initialize_video_session(
        &self,
        commands: vk::CommandBuffer,
        queue: vk::Queue,
        video_queue: &ash::khr::video_queue::DeviceFn,
        video_session: vk::VideoSessionKHR,
        session_parameters: vk::VideoSessionParametersKHR,
        barriers: &[vk::ImageMemoryBarrier2<'_>],
    ) -> Result<()> {
        // SAFETY: Caller guarantees every handle belongs to `self.device` and
        // `commands` is idle.
        unsafe {
            self.device
                .reset_command_buffer(commands, vk::CommandBufferResetFlags::empty())?;
            self.device.begin_command_buffer(
                commands,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            let begin = vk::VideoBeginCodingInfoKHR::default()
                .video_session(video_session)
                .video_session_parameters(session_parameters);
            (video_queue.cmd_begin_video_coding_khr)(commands, &begin);
            let control = vk::VideoCodingControlInfoKHR::default()
                .flags(vk::VideoCodingControlFlagsKHR::RESET);
            (video_queue.cmd_control_video_coding_khr)(commands, &control);
            let end = vk::VideoEndCodingInfoKHR::default();
            (video_queue.cmd_end_video_coding_khr)(commands, &end);
            // Image layout transitions must be outside the video coding scope.
            if !barriers.is_empty() {
                self.device.cmd_pipeline_barrier2(
                    commands,
                    &vk::DependencyInfo::default().image_memory_barriers(barriers),
                );
            }
            self.device.end_command_buffer(commands)?;
            let buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(commands)];
            let submit = vk::SubmitInfo2::default().command_buffer_infos(&buffers);
            self.submit_sync_fence(queue, submit)?;
            Ok(())
        }
    }

    /// Allocates the DPB image pool (and the distinct output pool in `Distinct`
    /// mode) and logs the mode taken, without submitting any GPU work yet.
    /// Callers store the returned pools on the session before calling
    /// [`Self::initialize_video_session`] so a layout-transition timeout cannot
    /// destroy in-flight images on unwind.
    ///
    /// # Safety
    /// Every handle in `params` must belong to `self.device`, `mem_props` must
    /// come from `params.physical_device`, and `profile` must be a valid video
    /// profile chain.
    pub(super) unsafe fn allocate_picture_pools(
        &self,
        params: &PicturePoolParams<'_>,
        mem_props: &vk::PhysicalDeviceMemoryProperties,
        probe: &Probe,
        profile: &vk::VideoProfileInfoKHR<'_>,
    ) -> Result<PicturePools> {
        // A DPB image without the DPB usage would violate
        // VUID-VkVideoBeginCodingInfoKHR-slotIndex-07245 at the first reference
        // bind; the probe guarantees the bit, and this refuses visibly if not.
        if !params
            .dpb_usage_flags
            .contains(vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR)
        {
            return unsupported(
                "the probed DPB picture format does not report VIDEO_DECODE_DPB usage",
            );
        }
        // Reference/setup-slot views match the DPB image's usage: DPB-only in
        // Distinct mode (`VUID-VkVideoBeginCodingInfoKHR-slotIndex-07245`),
        // and DPB|DST in Coincide mode where the same image is also the output.
        let dpb_view_usage = match params.mode {
            OutputMode::Distinct => vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR,
            OutputMode::Coincide => {
                vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR
                    | vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR
            }
        };
        let layered = is_layered(params.layered_dpb, params.mode);
        // SAFETY: Caller guarantees all handles belong to `self.device`; the
        // layout transition is fenced and waited here.
        unsafe {
            let empty_families: Arc<[u32]> = Arc::from([]);
            let mut dpb_images = Vec::new();
            if layered {
                // Layered DPB (FFmpeg `libavcodec/vulkan_decode.c:1410-1411,
                // 1415-1464` in master): ONE image with
                // `arrayLayers = maxDpbSlots` from caps and a single 2D-array
                // view; each slot's picture resource selects its layer via
                // `baseArrayLayer = slot`.
                dpb_images.push(make_picture_image(
                    self.device,
                    params.device_guard,
                    params.coded,
                    PictureImageSpec {
                        format: params.format,
                        create_flags: params.dpb_create_flags,
                        usage: params.dpb_usage_flags,
                        view_usage: dpb_view_usage,
                        component_mapping: params.dpb_component_mapping,
                        array_layers: params.layered_array_layers,
                        sharing_mode: vk::SharingMode::EXCLUSIVE,
                        shared_families: Arc::clone(&empty_families),
                    },
                    mem_props,
                    profile,
                    None,
                )?);
            } else {
                for _ in 0..params.slots {
                    dpb_images.push(make_picture_image(
                        self.device,
                        params.device_guard,
                        params.coded,
                        PictureImageSpec {
                            format: params.format,
                            create_flags: params.dpb_create_flags,
                            usage: params.dpb_usage_flags,
                            view_usage: dpb_view_usage,
                            component_mapping: params.dpb_component_mapping,
                            array_layers: 1,
                            sharing_mode: vk::SharingMode::EXCLUSIVE,
                            shared_families: Arc::clone(&empty_families),
                        },
                        mem_props,
                        profile,
                        None,
                    )?);
                }
            }
            let mut output_handles: Vec<vk::Image> = Vec::new();
            let mut output_pool = None;
            if params.mode == OutputMode::Distinct {
                // Distinct output images are consumed on the presenter/copy
                // queue family (which typically differs from the dedicated
                // decode family on RADV, ANV and NVIDIA). Create them
                // CONCURRENT over the unique decode + copy + graphics families
                // when > 1 family exists (as FFmpeg's `hwcontext_vulkan.c`
                // does), avoiding invalid one-sided QFOT barriers and keeping
                // AV1 `show_existing_frame` and dropped frames spec-valid.
                let (output_sharing_mode, output_families_vec) = query_output_sharing_families(
                    params.instance,
                    params.physical_device,
                    params.queue_family,
                    params.copy_family,
                );
                let output_families: Arc<[u32]> = Arc::from(output_families_vec);
                // The presenter holds pictures while the next decodes, and the DPB
                // stays session-owned. Output slots enter the shared
                // pool owning their image and the session semaphore guard; a
                // slot leaves the pool only by being leased.
                let outputs = output_image_count(params.slots, params.held);
                let mut output_slots: Vec<Arc<PictureSlot>> = Vec::new();
                for _ in 0..outputs {
                    output_slots.push(Arc::new(make_picture_image(
                        self.device,
                        params.device_guard,
                        params.coded,
                        PictureImageSpec {
                            format: params.output_format,
                            create_flags: params.output_create_flags,
                            usage: params.output_usage_flags,
                            view_usage: vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR,
                            component_mapping: params.output_component_mapping,
                            array_layers: 1,
                            sharing_mode: output_sharing_mode,
                            shared_families: Arc::clone(&output_families),
                        },
                        mem_props,
                        profile,
                        Some(Arc::clone(params.semaphore_guard)),
                    )?));
                }
                output_handles = output_slots.iter().map(|slot| slot.image).collect();
                output_pool = Some(Arc::new(FreeList::new(output_slots)));
            }
            eprintln!(
                "{}: session open on {:?}: mode={} dpb_format={} \
                 output_format={}{} slots={} layered_dpb={} (array_layers={}) coded={}x{} \
                 dpb_mapping={} output_mapping={} caps: {}",
                params.log_prefix,
                probe.device_name,
                params.mode,
                params.format.as_raw(),
                params.output_format.as_raw(),
                params.extra_log,
                params.slots,
                layered,
                if layered {
                    params.layered_array_layers
                } else {
                    1
                },
                params.coded.width,
                params.coded.height,
                describe_component_mapping(params.dpb_component_mapping),
                describe_component_mapping(params.output_component_mapping),
                probe.describe()
            );
            Ok(PicturePools {
                dpb_images,
                output_pool,
                output_handles,
                layered,
            })
        }
    }

    /// Records barriers + begin/decode/end on `target.ring_slot`'s command
    /// buffer and submits it, signalling the timeline semaphore at
    /// `target.next_signalled`, without waiting for the fence: the caller
    /// records the submit in the ring tracker, and the slot is re-recorded
    /// only after its fence is waited at ring wrap. `barrier_images` are
    /// `(image, is_dpb, layer_count)` triples (`true` = DPB-role image);
    /// duplicates by image handle are dropped here.
    ///
    /// # Safety
    /// Every handle in `target`, `decode_info`, `reference_slots`, and
    /// `barrier_images` must belong to `self.device`, and `target.ring_slot`'s
    /// command buffer and fence must have been proven idle before staging.
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn submit_decode(
        &self,
        target: &DecodeSubmitTarget<'_>,
        decode_info: &vk::VideoDecodeInfoKHR<'_>,
        reference_slots: &[vk::VideoReferenceSlotInfoKHR<'_>],
        barrier_images: &[(vk::Image, bool, u32)],
        seen: &mut Vec<vk::Image>,
        image_barriers: &mut Vec<vk::ImageMemoryBarrier2<'static>>,
    ) -> Result<()> {
        // Ensure any previously timed-out auxiliary/readback submit has finished
        // before decoding reuses pool images.
        if self.fence_in_flight.load(Ordering::Acquire) {
            self.wait_fence()?;
        }
        // SAFETY: Caller guarantees every handle belongs to `self.device` and
        // `target.ring_slot` was proven idle (its fence signalled) before staging.
        unsafe {
            let commands = target.ring_slot.commands;
            self.device
                .reset_command_buffer(commands, vk::CommandBufferResetFlags::empty())?;
            self.device.begin_command_buffer(
                commands,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            // FFmpeg's per-decode synchronization
            // (`libavcodec/vulkan_decode.c:633-650` in master): one BY_REGION
            // pipeline barrier whose global memory barrier orders decode-stage
            // VIDEO_DECODE_WRITE -> VIDEO_DECODE_READ|WRITE across the DPB,
            // plus per-image barriers — DPB images enter with READ|WRITE
            // access, the output image WRITE-only (FFmpeg `:530-549,558-577`).
            // Our pool images already sit in their role layouts (transitioned
            // at open), so oldLayout == newLayout and the barriers are pure
            // execution/memory dependencies, as FFmpeg's are after first use.
            let mem_barrier = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::VIDEO_DECODE_KHR)
                .src_access_mask(vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR)
                .dst_stage_mask(vk::PipelineStageFlags2::VIDEO_DECODE_KHR)
                .dst_access_mask(
                    vk::AccessFlags2::VIDEO_DECODE_READ_KHR
                        | vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR,
                );
            seen.clear();
            image_barriers.clear();
            for &(image, is_dpb, layer_count) in barrier_images {
                if seen.contains(&image) {
                    continue;
                }
                seen.push(image);
                let layout = pool_initial_layout(is_dpb);
                image_barriers.push(
                    vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::VIDEO_DECODE_KHR)
                        .src_access_mask(vk::AccessFlags2::empty())
                        .dst_stage_mask(vk::PipelineStageFlags2::VIDEO_DECODE_KHR)
                        .dst_access_mask(if is_dpb {
                            vk::AccessFlags2::VIDEO_DECODE_READ_KHR
                                | vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR
                        } else {
                            vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR
                        })
                        .old_layout(layout)
                        .new_layout(layout)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(image)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            base_mip_level: 0,
                            level_count: 1,
                            base_array_layer: 0,
                            layer_count,
                        }),
                );
            }
            self.device.cmd_pipeline_barrier2(
                commands,
                &vk::DependencyInfo::default()
                    .dependency_flags(vk::DependencyFlags::BY_REGION)
                    .memory_barriers(std::slice::from_ref(&mem_barrier))
                    .image_memory_barriers(image_barriers.as_slice()),
            );
            let begin = vk::VideoBeginCodingInfoKHR::default()
                .video_session(target.video_session)
                .video_session_parameters(target.session_parameters)
                .reference_slots(reference_slots);
            (target.video_queue.cmd_begin_video_coding_khr)(commands, &begin);
            (target.decode_queue.cmd_decode_video_khr)(commands, decode_info);
            let end = vk::VideoEndCodingInfoKHR::default();
            (target.video_queue.cmd_end_video_coding_khr)(commands, &end);
            self.device.end_command_buffer(commands)?;
            let signals = [vk::SemaphoreSubmitInfo::default()
                .semaphore(target.semaphore)
                .value(target.next_signalled)
                .stage_mask(vk::PipelineStageFlags2::VIDEO_DECODE_KHR)];
            let buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(commands)];
            let submit = vk::SubmitInfo2::default()
                .command_buffer_infos(&buffers)
                .signal_semaphore_infos(&signals);
            let fence = target.ring_slot.fence;
            self.device.reset_fences(&[fence])?;
            // `queue_lock` is taken only around this call (`submit2`), never
            // across a wait — there is no wait here any more.
            self.submit2(target.queue, &[submit], fence)?;
            Ok(())
        }
    }

    /// Verification-only readback: copies `plane` of `image` (a just-decoded
    /// output, after the caller has drained the decode ring) into a
    /// host-visible linear image and returns its display rows tightly packed.
    /// The image is returned to the decode-destination layout before returning.
    ///
    /// # Safety
    /// Every handle in `params` and `image` must belong to `self.device`, and
    /// all prior decode work writing `image` must have completed on the host.
    pub(super) unsafe fn copy_plane_to_host(
        &self,
        params: &ReadbackParams<'_>,
        image: vk::Image,
        plane: usize,
        pending_staging: &mut Vec<PendingStaging>,
    ) -> Result<Vec<u8>> {
        // Never reset `copy_commands` while a previous auxiliary/copy submit is
        // still in flight: wait it out first, then reclaim any parked staging
        // (including allocations parked before `submit_decode` cleared `fence_in_flight`).
        if self.fence_in_flight.load(Ordering::Acquire) {
            self.wait_fence()?;
        }
        // SAFETY: `fence_in_flight` is now false (either waited above or cleared
        // by an earlier successful `wait_fence`), so every prior auxiliary/copy
        // submission referencing `pending_staging` has completed.
        unsafe { destroy_pending_staging(self.device, pending_staging) };
        let (width, height) = (params.coded.width, params.coded.height);
        if params.display.0 > width || params.display.1 > height {
            return unsupported(format!(
                "verify readback display extent {}x{} exceeds coded extent {}x{}",
                params.display.0, params.display.1, width, height
            ));
        }
        // The chroma plane of a 4:2:0 picture: half the size, two samples for each place.
        let (halve, samples, aspect_mask) = if plane == 0 {
            (1, 1, vk::ImageAspectFlags::PLANE_0)
        } else {
            (2, 2, vk::ImageAspectFlags::PLANE_1)
        };
        let (width, height) = (width.div_ceil(halve), height.div_ceil(halve));
        let display_width = params.display.0.div_ceil(halve) as usize;
        let display_height = params.display.1.div_ceil(halve) as usize;
        let sample_bytes = samples * plane0_bytes_per_sample(params.output_format);
        let row_bytes = display_width
            .checked_mul(sample_bytes)
            .ok_or(VkDecodeError::Overflow)?;
        let total_bytes = row_bytes
            .checked_mul(display_height)
            .ok_or(VkDecodeError::Overflow)?;
        let same_family = params.copy_family == params.queue_family;
        // Image first, then its bound memory (as `PictureSlot::drop` does):
        // freeing the memory under a live image is invalid. Setting `leaked`
        // preserves the staging allocation if the GPU copy fence times out.
        struct StagingGuard<'a> {
            device: &'a ash::Device,
            staging: vk::Image,
            memory: Option<vk::DeviceMemory>,
            mapped: bool,
            leaked: bool,
        }
        impl Drop for StagingGuard<'_> {
            fn drop(&mut self) {
                if self.leaked {
                    return;
                }
                // SAFETY: `staging` and `memory` were created here on `self.device`
                // and are not referenced by any in-flight GPU work unless `leaked`.
                unsafe {
                    if self.mapped
                        && let Some(memory) = self.memory
                    {
                        self.device.unmap_memory(memory);
                    }
                    self.device.destroy_image(self.staging, None);
                    if let Some(memory) = self.memory {
                        self.device.free_memory(memory, None);
                    }
                }
            }
        }
        // SAFETY: Caller guarantees every handle belongs to `self.device` and
        // all prior writes to `image` are complete; every submit is fenced.
        unsafe {
            let staging = self.device.create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(plane_staging_format(params.output_format, plane))
                    .extent(vk::Extent3D {
                        width,
                        height,
                        depth: 1,
                    })
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::LINEAR)
                    .usage(vk::ImageUsageFlags::TRANSFER_DST)
                    .sharing_mode(vk::SharingMode::EXCLUSIVE)
                    .initial_layout(vk::ImageLayout::UNDEFINED),
                None,
            )?;
            let mut guard = StagingGuard {
                device: self.device,
                staging,
                memory: None,
                mapped: false,
                leaked: false,
            };
            let requirements = self.device.get_image_memory_requirements(staging);
            let mem_props = params
                .instance
                .get_physical_device_memory_properties(params.physical_device);
            let (memory_type, is_coherent) = if let Some(idx) = find_memory_type(
                &mem_props,
                requirements.memory_type_bits,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            ) {
                (idx, true)
            } else if let Some(idx) = find_memory_type(
                &mem_props,
                requirements.memory_type_bits,
                vk::MemoryPropertyFlags::HOST_VISIBLE,
            ) {
                (idx, false)
            } else {
                return unsupported("no host-visible memory type for the verify staging image");
            };
            let memory = self.device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(requirements.size)
                    .memory_type_index(memory_type),
                None,
            )?;
            guard.memory = Some(memory);
            self.device.bind_image_memory(staging, memory, 0)?;
            let ignored = vk::QUEUE_FAMILY_IGNORED;
            let copy = vk::ImageCopy {
                src_subresource: vk::ImageSubresourceLayers {
                    aspect_mask,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                dst_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                src_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                dst_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                extent: vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                },
            };
            let staging_pre = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                .src_access_mask(vk::AccessFlags2::empty())
                .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .src_queue_family_index(ignored)
                .dst_queue_family_index(ignored)
                .image(staging)
                .subresource_range(color_range());
            // Output images are CONCURRENT over `[queue_family, copy_family, ...]`
            // whenever `copy_family != queue_family` (and EXCLUSIVE when they
            // match), and the caller's `drain_ring()` already fence-waited
            // every decode submit on the host: both cases transition, copy, and
            // restore `image` back to `VIDEO_DECODE_DST_KHR` (plus `COPY -> HOST`
            // visibility for `staging`) in ONE fenced submit so a wait timeout
            // can never leave `image` stranded in `TRANSFER_SRC_OPTIMAL`.
            let pre_barriers = [
                readback_pre_copy_barrier(image, color_range(), same_family),
                staging_pre,
            ];
            let post_barriers = [readback_post_copy_barrier(
                image,
                color_range(),
                same_family,
            )];
            let host_barrier = staging_host_read_barrier();
            let result = (|| -> Result<()> {
                let device = self.device;
                let commands = params.copy_commands;
                device.reset_command_buffer(commands, vk::CommandBufferResetFlags::empty())?;
                device.begin_command_buffer(
                    commands,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )?;
                device.cmd_pipeline_barrier2(
                    commands,
                    &vk::DependencyInfo::default().image_memory_barriers(&pre_barriers),
                );
                device.cmd_copy_image(
                    commands,
                    image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    staging,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[copy],
                );
                device.cmd_pipeline_barrier2(
                    commands,
                    &vk::DependencyInfo::default()
                        .memory_barriers(std::slice::from_ref(&host_barrier))
                        .image_memory_barriers(&post_barriers),
                );
                device.end_command_buffer(commands)?;
                let buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(commands)];
                let submit = vk::SubmitInfo2::default().command_buffer_infos(&buffers);
                self.submit_sync_fence(params.copy_queue, submit)
            })();
            if let Err(e) = result {
                if self.fence_in_flight.load(Ordering::Acquire)
                    && !matches!(e, VkDecodeError::Vulkan(vk::Result::ERROR_DEVICE_LOST))
                {
                    guard.leaked = true;
                    pending_staging.push(PendingStaging {
                        image: staging,
                        memory,
                    });
                }
                return Err(e);
            }
            let layout = self.device.get_image_subresource_layout(
                staging,
                vk::ImageSubresource {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    array_layer: 0,
                },
            );
            let alloc_size =
                usize::try_from(requirements.size).map_err(|_| VkDecodeError::Overflow)?;
            let layout_offset =
                usize::try_from(layout.offset).map_err(|_| VkDecodeError::Overflow)?;
            let row_pitch =
                usize::try_from(layout.row_pitch).map_err(|_| VkDecodeError::Overflow)?;
            if display_height > 0 {
                let last_row_end = (display_height - 1)
                    .checked_mul(row_pitch)
                    .and_then(|span| layout_offset.checked_add(span))
                    .and_then(|start| start.checked_add(row_bytes))
                    .ok_or(VkDecodeError::Overflow)?;
                if last_row_end > alloc_size {
                    return unsupported(format!(
                        "verify staging subresource layout end ({last_row_end}) exceeds allocation ({alloc_size})"
                    ));
                }
            }
            let mapped =
                self.device
                    .map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())?;
            guard.mapped = true;
            if !is_coherent {
                self.device
                    .invalidate_mapped_memory_ranges(&[vk::MappedMemoryRange::default()
                        .memory(memory)
                        .offset(0)
                        .size(vk::WHOLE_SIZE)])?;
            }
            let base = mapped.cast::<u8>();
            let mut rows = Vec::with_capacity(total_bytes);
            for y in 0..display_height {
                let start = layout_offset + y * row_pitch;
                // SAFETY: The copy fence completed, non-coherent memory was
                // explicitly invalidated above, and `last_row_end <= alloc_size`
                // guarantees `start + row_bytes` stays within the mapped memory.
                let row = std::slice::from_raw_parts(base.add(start), row_bytes);
                rows.extend_from_slice(row);
            }
            drop(guard);
            Ok(rows)
        }
    }
}

/// Builds the async decode ring at open, transferring the open-time bitstream
/// buffer into slot 0 and nulling out the caller's legacy handles.
///
/// # Safety
/// `device`, `pool`, and the legacy bitstream handles must belong to the same
/// live Vulkan device and `mem_props` must come from its physical device.
pub(super) unsafe fn open_decode_ring(
    device: &ash::Device,
    pool: vk::CommandPool,
    mem_props: &vk::PhysicalDeviceMemoryProperties,
    profile: &vk::VideoProfileInfoKHR<'_>,
    bitstream_capacity: usize,
    legacy_handles: (&mut vk::Buffer, &mut vk::DeviceMemory, &mut *mut u8),
) -> Result<Vec<DecodeRingSlot>> {
    let legacy = (
        std::mem::replace(legacy_handles.0, vk::Buffer::null()),
        std::mem::replace(legacy_handles.1, vk::DeviceMemory::null()),
        std::mem::replace(legacy_handles.2, ptr::null_mut()),
    );
    // SAFETY: Caller guarantees `device`, `pool`, `mem_props`, `profile`, and `legacy`
    // belong to the same live device; the returned slots are owned by the caller.
    unsafe { make_decode_ring(device, pool, mem_props, profile, bitstream_capacity, legacy) }
}

/// Non-blocking health poll: probes every outstanding ring fence and advances
/// the confirmed count over the signalled prefix.
pub(super) fn poll_ring(
    device: &ash::Device,
    ring: &[DecodeRingSlot],
    tracker: &mut RingTracker,
    statuses: &mut Vec<bool>,
) -> Result<u64> {
    statuses.clear();
    if tracker.outstanding_len() == 0 {
        return Ok(tracker.confirmed());
    }
    for slot in tracker.outstanding_slots_iter() {
        // SAFETY: `ring[slot].fence` is a live fence owned by `device`.
        statuses.push(unsafe { device.get_fence_status(ring[slot].fence) }?);
    }
    Ok(tracker.advance(statuses))
}

/// Bounded wait for one ring slot's fence (ring wrap / drain only). Never
/// called under `queue_lock`.
fn wait_ring_fence(device: &ash::Device, ring: &[DecodeRingSlot], slot: usize) -> Result<()> {
    // SAFETY: `ring[slot].fence` is a live fence owned by `device`.
    unsafe {
        match device.wait_for_fences(&[ring[slot].fence], true, WAIT.as_nanos() as u64) {
            Ok(()) => Ok(()),
            Err(vk::Result::TIMEOUT) => Err(VkDecodeError::FenceTimeout),
            Err(e) => Err(VkDecodeError::Vulkan(e)),
        }
    }
}

/// Submit-entry gate for one decode: polls outstanding fences, runs
/// `after_poll` (e.g. HEVC's parked-lease drain), then — only when the ring is
/// full — bounded-waits the oldest fence so its slot may be reused. Returns
/// the ring slot this submit records into.
pub(super) fn begin_decode_submit<E: From<VkDecodeError>>(
    device: &ash::Device,
    ring: &[DecodeRingSlot],
    tracker: &mut RingTracker,
    statuses: &mut Vec<bool>,
    mut after_poll: impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<usize, E> {
    poll_ring(device, ring, tracker, statuses)?;
    after_poll()?;
    while tracker.outstanding_len() >= DECODE_RING_DEPTH {
        let (_, slot) = tracker.front().expect("a full ring has an oldest submit");
        wait_ring_fence(device, ring, slot)?;
        poll_ring(device, ring, tracker, statuses)?;
        after_poll()?;
    }
    Ok(tracker.next_slot())
}

/// Bounded-waits every outstanding ring fence, oldest first, confirming each as
/// it signals.
pub(super) fn drain_ring(
    device: &ash::Device,
    ring: &[DecodeRingSlot],
    tracker: &mut RingTracker,
) -> Result<()> {
    while let Some((_, slot)) = tracker.front() {
        wait_ring_fence(device, ring, slot)?;
        tracker.advance(&[true]);
    }
    Ok(())
}

/// RAII cleanup for an owned instance (+ optional validation messenger) and
/// logical device during `open_inner` before ownership transfers to
/// `SessionOpenGuard`.
pub(super) struct OwnedOpenGuard {
    instance: Option<ash::Instance>,
    validation: Option<ValidationDiagnostic>,
    device: Option<ash::Device>,
}

impl OwnedOpenGuard {
    /// Arms instance + validation cleanup when `owned` is true; no-op for a
    /// shared open whose instance/device belong to the lender.
    pub(super) fn new(
        owned: bool,
        instance: &ash::Instance,
        validation: Option<ValidationDiagnostic>,
    ) -> Self {
        if owned {
            Self {
                instance: Some(instance.clone()),
                validation,
                device: None,
            }
        } else {
            Self {
                instance: None,
                validation: None,
                device: None,
            }
        }
    }

    /// Arms device destruction ahead of instance destruction.
    pub(super) fn arm_device(&mut self, device: ash::Device) {
        self.device = Some(device);
    }

    /// Disarms the guard and hands its validation messenger over to
    /// `SessionOpenGuard`.
    pub(super) fn disarm(&mut self) -> Option<ValidationDiagnostic> {
        self.device = None;
        self.instance = None;
        std::mem::take(&mut self.validation)
    }
}

impl Drop for OwnedOpenGuard {
    fn drop(&mut self) {
        // SAFETY: handles armed in this guard were created by an owned open and
        // have not yet been transferred to `SessionOpenGuard` / `DeviceGuard`.
        unsafe {
            if let Some(device) = self.device.take() {
                device.destroy_device(None);
            }
            if let Some(instance) = self.instance.take() {
                destroy_instance_with_validation(&instance, &mut self.validation);
            }
        }
    }
}

/// Result of bootstrapping either an owned Vulkan instance or a caller-lent
/// shared device.
pub(super) struct OpenedSource {
    pub(super) owned: bool,
    pub(super) entry: Option<ash::Entry>,
    pub(super) instance: ash::Instance,
    pub(super) physical_devices: Vec<vk::PhysicalDevice>,
    pub(super) shared_device: Option<ash::Device>,
    pub(super) video_family_hint: Option<u32>,
    pub(super) copy_family_hint: Option<u32>,
    pub(super) queue_lock: *mut std::ffi::c_void,
    pub(super) held: u32,
    pub(super) instance_fns: ash::khr::video_queue::InstanceFn,
    pub(super) validation: Option<ValidationDiagnostic>,
}

/// Bootstraps an owned Vulkan 1.3 instance (with env-gated validation
/// diagnostic) or unpacks a caller-lent [`OpenSource::Shared`] device and loads
/// `VK_KHR_video_queue`'s instance functions.
///
/// # Safety
/// For `OpenSource::Shared`, the lent instance, physical device, device, and
/// `get_instance_proc_addr` loader must be valid and live for the session.
pub(super) unsafe fn open_vulkan_source(source: OpenSource) -> Result<OpenedSource> {
    // SAFETY: Owned paths only call Vulkan loader/instance entry points on
    // handles created here; shared paths rely on the caller's validity contract.
    unsafe {
        let owned = matches!(source, OpenSource::Owned);
        let (
            entry,
            instance,
            physical_devices,
            shared_device,
            video_family_hint,
            copy_family_hint,
            queue_lock,
            held,
            shared_get_instance_proc_addr,
            validation,
        ) = match source {
            OpenSource::Owned => {
                let entry = ash::Entry::load().map_err(|e| {
                    VkDecodeError::Unsupported(format!("the Vulkan loader cannot be loaded ({e})"))
                })?;
                let version = entry
                    .try_enumerate_instance_version()
                    .ok()
                    .flatten()
                    .unwrap_or(vk::API_VERSION_1_0);
                if version < vk::API_VERSION_1_3 {
                    return unsupported(format!(
                        "the Vulkan loader supports API {}.{}, video decode submits need 1.3",
                        vk::api_version_major(version),
                        vk::api_version_minor(version)
                    ));
                }
                // Env-gated diagnostic (owned opens only): enable
                // VK_EXT_debug_utils when requested and listed, then install
                // the messenger below; the default path creates neither.
                let validation_wanted = vk_validation_extension_listed(&entry);
                let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
                let mut create_info = vk::InstanceCreateInfo::default().application_info(&app);
                let validation_names = [ash::ext::debug_utils::NAME.as_ptr()];
                if validation_wanted {
                    create_info = create_info.enabled_extension_names(&validation_names);
                }
                let instance = entry.create_instance(&create_info, None).map_err(|e| {
                    VkDecodeError::Unsupported(format!("cannot create a Vulkan instance ({e})"))
                })?;
                let mut validation = validation_wanted
                    .then(|| ValidationDiagnostic::install(&entry, &instance))
                    .flatten();
                let physical_devices = match instance.enumerate_physical_devices() {
                    Ok(devices) if !devices.is_empty() => devices,
                    Ok(_) => {
                        destroy_instance_with_validation(&instance, &mut validation);
                        return unsupported("the Vulkan loader lists no physical devices");
                    }
                    Err(e) => {
                        destroy_instance_with_validation(&instance, &mut validation);
                        return Err(VkDecodeError::Vulkan(e));
                    }
                };
                (
                    Some(entry),
                    instance,
                    physical_devices,
                    None,
                    None,
                    None,
                    ptr::null_mut(),
                    0,
                    None,
                    validation,
                )
            }
            OpenSource::Shared(shared) => (
                None,
                shared.instance.clone(),
                vec![shared.physical_device],
                Some(shared.device.clone()),
                shared.video_queue_family,
                shared.copy_queue_family,
                shared.queue_lock,
                shared.held,
                Some(shared.get_instance_proc_addr),
                None,
            ),
        };
        let get_instance_proc_addr = entry.as_ref().map_or_else(
            || shared_get_instance_proc_addr.expect("a shared open carries its instance loader"),
            |entry| entry.static_fn().get_instance_proc_addr,
        );
        let instance_fns = ash::khr::video_queue::InstanceFn::load(|name| {
            std::mem::transmute(get_instance_proc_addr(instance.handle(), name.as_ptr()))
        });
        Ok(OpenedSource {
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
        })
    }
}

/// Logical device, video/decode extension tables, and decode/copy queues.
pub(super) struct OpenedVideoDevice {
    pub(super) device: ash::Device,
    pub(super) video_queue: ash::khr::video_queue::DeviceFn,
    pub(super) decode_queue: ash::khr::video_decode_queue::DeviceFn,
    pub(super) queue: vk::Queue,
    pub(super) copy_queue: vk::Queue,
}

/// Creates a logical video decode device (when `shared_device` is `None`) or
/// loads and validates the video decode entry points on a shared device.
///
/// # Safety
/// `physical` must belong to `instance`, `queue_family`/`copy_family` must be
/// valid queue families on `physical`, and `shared_device` (when `Some`) must
/// have been created from `instance`/`physical`.
pub(super) unsafe fn open_video_device(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    shared_device: Option<ash::Device>,
    extensions: &[&CStr],
    queue_family: u32,
    copy_family: u32,
    probe: &Probe,
) -> Result<OpenedVideoDevice> {
    poll_deferred_sessions();
    // SAFETY: Caller guarantees `physical` belongs to `instance`, queue
    // families are valid, and any shared device matches `instance`/`physical`.
    unsafe {
        let (device, video_queue, decode_queue, queue, copy_queue) = match shared_device {
            None => {
                let priority = [1.0f32];
                let mut queues: Vec<vk::DeviceQueueCreateInfo> = vec![
                    vk::DeviceQueueCreateInfo::default()
                        .queue_family_index(queue_family)
                        .queue_priorities(&priority),
                ];
                if copy_family != queue_family {
                    queues.push(
                        vk::DeviceQueueCreateInfo::default()
                            .queue_family_index(copy_family)
                            .queue_priorities(&priority),
                    );
                }
                let mut features12 =
                    vk::PhysicalDeviceVulkan12Features::default().timeline_semaphore(true);
                let mut features13 =
                    vk::PhysicalDeviceVulkan13Features::default().synchronization2(true);
                let extension_names: Vec<*const std::ffi::c_char> =
                    extensions.iter().map(|name| name.as_ptr()).collect();
                let create = vk::DeviceCreateInfo::default()
                    .queue_create_infos(&queues)
                    .enabled_extension_names(&extension_names)
                    .push_next(&mut features12)
                    .push_next(&mut features13);
                let device = instance
                    .create_device(physical, &create, None)
                    .map_err(|e| {
                        VkDecodeError::Unsupported(format!(
                            "cannot create the video decode device on {:?} ({e}); \
                         caps were: {}",
                            probe.device_name,
                            probe.describe()
                        ))
                    })?;
                let load_video = |name: &CStr| {
                    std::mem::transmute(
                        instance.get_device_proc_addr(device.handle(), name.as_ptr()),
                    )
                };
                let video_queue = ash::khr::video_queue::DeviceFn::load(load_video);
                let load_decode = |name: &CStr| {
                    std::mem::transmute(
                        instance.get_device_proc_addr(device.handle(), name.as_ptr()),
                    )
                };
                let decode_queue = ash::khr::video_decode_queue::DeviceFn::load(load_decode);
                let queue = device.get_device_queue(queue_family, 0);
                let copy_queue = device.get_device_queue(copy_family, 0);
                (device, video_queue, decode_queue, queue, copy_queue)
            }
            Some(device) => {
                // Validate every required video entry point against raw
                // `vkGetDeviceProcAddr` BEFORE constructing ash's dispatch
                // tables (ash replaces null pointers with non-null panic stubs,
                // so post-load zero checks cannot detect missing functions).
                const REQUIRED_VIDEO_ENTRY_POINTS: [&CStr; 10] = [
                    c"vkCreateVideoSessionKHR",
                    c"vkCreateVideoSessionParametersKHR",
                    c"vkCmdBeginVideoCodingKHR",
                    c"vkCmdEndVideoCodingKHR",
                    c"vkCmdControlVideoCodingKHR",
                    c"vkCmdDecodeVideoKHR",
                    c"vkGetVideoSessionMemoryRequirementsKHR",
                    c"vkBindVideoSessionMemoryKHR",
                    c"vkDestroyVideoSessionKHR",
                    c"vkDestroyVideoSessionParametersKHR",
                ];
                if let Some(missing) = REQUIRED_VIDEO_ENTRY_POINTS.iter().find(|name| {
                    instance
                        .get_device_proc_addr(device.handle(), name.as_ptr())
                        .is_none()
                }) {
                    let name = missing.to_string_lossy();
                    return unsupported(format!(
                        "the shared Vulkan device was not created with the video decode \
                         extensions ({name} has no entry point); caps were: {}",
                        probe.describe()
                    ));
                }
                let load_video = |name: &CStr| {
                    std::mem::transmute(
                        instance.get_device_proc_addr(device.handle(), name.as_ptr()),
                    )
                };
                let video_queue = ash::khr::video_queue::DeviceFn::load(load_video);
                let load_decode = |name: &CStr| {
                    std::mem::transmute(
                        instance.get_device_proc_addr(device.handle(), name.as_ptr()),
                    )
                };
                let decode_queue = ash::khr::video_decode_queue::DeviceFn::load(load_decode);
                let queue = device.get_device_queue(queue_family, 0);
                let copy_queue = device.get_device_queue(copy_family, 0);
                (device, video_queue, decode_queue, queue, copy_queue)
            }
        };
        Ok(OpenedVideoDevice {
            device,
            video_queue,
            decode_queue,
            queue,
            copy_queue,
        })
    }
}

/// Creates a `VkVideoSessionKHR` sized to the device's probed capability maxima
/// (`max_coded`, `max_dpb_slots`, `max_active_reference_pictures`), matching
/// FFmpeg `libavcodec/vulkan_decode.c:1359-1361`.
///
/// # Safety
/// `device`, `video_queue`, and `profile` must be valid for the same live
/// Vulkan device and `queue_family` must support `profile`'s codec operation.
pub(super) unsafe fn create_video_session(
    device: &ash::Device,
    video_queue: &ash::khr::video_queue::DeviceFn,
    queue_family: u32,
    profile: &vk::VideoProfileInfoKHR<'_>,
    output_format: vk::Format,
    dpb_format: vk::Format,
    probe: &Probe,
) -> Result<vk::VideoSessionKHR> {
    // SAFETY: Caller guarantees `device`, `video_queue`, `profile`, and
    // `queue_family` are valid and compatible.
    unsafe {
        let create = vk::VideoSessionCreateInfoKHR::default()
            .queue_family_index(queue_family)
            .video_profile(profile)
            .picture_format(output_format)
            .max_coded_extent(probe.max_coded)
            .reference_picture_format(dpb_format)
            .max_dpb_slots(probe.max_dpb_slots)
            .max_active_reference_pictures(probe.max_active_reference_pictures)
            .std_header_version(&probe.std_header);
        let mut session = vk::VideoSessionKHR::null();
        let result = (video_queue.create_video_session_khr)(
            device.handle(),
            &create,
            ptr::null(),
            &mut session,
        );
        if result != vk::Result::SUCCESS {
            return unsupported(format!(
                "vkCreateVideoSessionKHR refused ({result}); caps were: {}",
                probe.describe()
            ));
        }
        Ok(session)
    }
}

/// Queries `video_session`'s memory requirements, allocates `DEVICE_LOCAL`
/// (falling back to any matching type) memory for each requirement, and binds
/// every allocation into the session. On failure, destroys `session_parameters`
/// and `video_session` before freeing any already-bound allocations (reverse
/// creation order).
///
/// # Safety
/// `device`, `video_queue`, `video_session`, and `session_parameters` must
/// belong to the same live Vulkan device, and `mem_props` must come from its
/// physical device.
pub(super) unsafe fn allocate_and_bind_session_memory(
    device: &ash::Device,
    video_queue: &ash::khr::video_queue::DeviceFn,
    video_session: vk::VideoSessionKHR,
    session_parameters: vk::VideoSessionParametersKHR,
    mem_props: &vk::PhysicalDeviceMemoryProperties,
    log_prefix: &str,
) -> Result<Vec<vk::DeviceMemory>> {
    // SAFETY: Caller guarantees every handle belongs to `device` and `mem_props`
    // matches its physical device; error paths destroy parameters -> session ->
    // bound memory in reverse creation order.
    unsafe {
        let destroy_session_and_params = |bound_memory: Vec<vk::DeviceMemory>| {
            (video_queue.destroy_video_session_parameters_khr)(
                device.handle(),
                session_parameters,
                ptr::null(),
            );
            (video_queue.destroy_video_session_khr)(device.handle(), video_session, ptr::null());
            for memory in bound_memory {
                device.free_memory(memory, None);
            }
        };
        let mut memory_count = 0u32;
        let result = (video_queue.get_video_session_memory_requirements_khr)(
            device.handle(),
            video_session,
            &mut memory_count,
            ptr::null_mut(),
        );
        if result != vk::Result::SUCCESS {
            destroy_session_and_params(Vec::new());
            return Err(VkDecodeError::Vulkan(result));
        }
        let mut requirements =
            vec![vk::VideoSessionMemoryRequirementsKHR::default(); memory_count as usize];
        let result = (video_queue.get_video_session_memory_requirements_khr)(
            device.handle(),
            video_session,
            &mut memory_count,
            requirements.as_mut_ptr(),
        );
        if result != vk::Result::SUCCESS {
            destroy_session_and_params(Vec::new());
            return Err(VkDecodeError::Vulkan(result));
        }
        requirements.truncate(memory_count as usize);
        eprintln!(
            "{log_prefix}: {} video-session memory requirements (bind indices {:?}, sizes {:?})",
            requirements.len(),
            requirements
                .iter()
                .map(|r| r.memory_bind_index)
                .collect::<Vec<_>>(),
            requirements
                .iter()
                .map(|r| r.memory_requirements.size)
                .collect::<Vec<_>>()
        );
        let mut session_memory = Vec::new();
        let mut bind_failed: Option<vk::Result> = None;
        for requirement in &requirements {
            let memreq = requirement.memory_requirements;
            let Some(memory_type) = find_memory_type(
                mem_props,
                memreq.memory_type_bits,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )
            .or_else(|| {
                find_memory_type(
                    mem_props,
                    memreq.memory_type_bits,
                    vk::MemoryPropertyFlags::empty(),
                )
            }) else {
                bind_failed = Some(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY);
                break;
            };
            let memory = match device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(memreq.size)
                    .memory_type_index(memory_type),
                None,
            ) {
                Ok(memory) => memory,
                Err(e) => {
                    bind_failed = Some(e);
                    break;
                }
            };
            let bind = vk::BindVideoSessionMemoryInfoKHR::default()
                .memory_bind_index(requirement.memory_bind_index)
                .memory(memory)
                .memory_offset(0)
                .memory_size(memreq.size);
            let result = (video_queue.bind_video_session_memory_khr)(
                device.handle(),
                video_session,
                1,
                &bind,
            );
            if result != vk::Result::SUCCESS {
                bind_failed = Some(result);
                device.free_memory(memory, None);
                break;
            }
            session_memory.push(memory);
        }
        if let Some(result) = bind_failed {
            destroy_session_and_params(session_memory);
            return Err(VkDecodeError::Vulkan(result));
        }
        Ok(session_memory)
    }
}

/// Creates the timeline semaphore, decode/copy command pools and primary
/// command buffers, auxiliary sync fence, and aligned bitstream staging
/// buffer, recording every handle into `open_guard` as it is created. Returns
/// the aligned bitstream capacity.
///
/// # Safety
/// `device` and `open_guard` must refer to the same live Vulkan device,
/// `queue_family`/`copy_family` must be valid on it, and `mem_props` must come
/// from its physical device.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn create_session_queue_objects(
    device: &ash::Device,
    (queue_family, copy_family): (u32, u32),
    mem_props: &vk::PhysicalDeviceMemoryProperties,
    profile: &vk::VideoProfileInfoKHR<'_>,
    bitstream_capacity: usize,
    min_bitstream_size_alignment: u64,
    open_guard: &mut SessionOpenGuard,
) -> Result<usize> {
    // SAFETY: Caller guarantees `device`, `open_guard`, queue families, and
    // `mem_props` match; every created handle is recorded into `open_guard`
    // immediately so any failure drops them in reverse creation order.
    unsafe {
        let mut type_info =
            vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
        let semaphore = device.create_semaphore(
            &vk::SemaphoreCreateInfo::default().push_next(&mut type_info),
            None,
        )?;
        open_guard.record_semaphore(semaphore);
        let pool = device.create_command_pool(
            &vk::CommandPoolCreateInfo::default()
                .queue_family_index(queue_family)
                .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
            None,
        )?;
        open_guard.record_pool(pool);
        let commands = match device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )?
            .first()
            .copied()
        {
            Some(commands) => commands,
            None => {
                return unsupported("the driver allocated no command buffer for the decode pool");
            }
        };
        open_guard.record_commands(commands);
        let copy_pool = if copy_family == queue_family {
            pool
        } else {
            device.create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(copy_family)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )?
        };
        open_guard.record_copy_pool(copy_pool);
        let copy_commands = match device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(copy_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )?
            .first()
            .copied()
        {
            Some(copy_commands) => copy_commands,
            None => {
                return unsupported("the driver allocated no command buffer for the copy pool");
            }
        };
        open_guard.record_copy_commands(copy_commands);
        let fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
        open_guard.record_fence(fence);
        // Bitstream staging buffer (host-visible; packed AU slices/tiles land
        // here), sized up to the driver's size alignment so the padded
        // `srcBufferRange` always fits the allocation (FFmpeg aligns the range
        // the same way, `libavcodec/vulkan_decode.c:461-462,500-502`).
        let aligned_capacity =
            align_up_usize(bitstream_capacity, min_bitstream_size_alignment as usize)
                .ok_or(VkDecodeError::Overflow)?;
        let (bitstream_buffer, bitstream_memory, bitstream_mapped) =
            make_bitstream_buffer(device, mem_props, profile, aligned_capacity)?;
        open_guard.record_bitstream(bitstream_buffer, bitstream_memory, bitstream_mapped);
        Ok(aligned_capacity)
    }
}

/// Whether a quiescence wait result permits safe Vulkan resource destruction.
/// `Ok(())` confirms GPU completion and `VK_ERROR_DEVICE_LOST` confirms the
/// device has halted all queues per Vulkan spec §5.2.3; a timeout leaves GPU
/// execution status unknown, so in-flight resources must be retained.
pub(super) fn wait_allows_destroy<E>(
    res: &std::result::Result<(), E>,
    is_device_lost: impl FnOnce(&E) -> bool,
) -> bool {
    match res {
        Ok(()) => true,
        Err(err) => is_device_lost(err),
    }
}

/// Session-owned Vulkan handles freed in reverse creation order during `Drop`,
/// or parked in [`DEFERRED_SESSIONS`] when bounded quiescence times out.
pub(super) struct SessionDropHandles<'a> {
    pub(super) quiesced: bool,
    pub(super) device: &'a ash::Device,
    pub(super) device_guard: &'a Arc<DeviceGuard>,
    pub(super) semaphore_guard: &'a Arc<SemaphoreGuard>,
    pub(super) semaphore: vk::Semaphore,
    pub(super) signalled: u64,
    pub(super) fence_in_flight: bool,
    pub(super) video_queue: &'a ash::khr::video_queue::DeviceFn,
    pub(super) ring: &'a mut Vec<DecodeRingSlot>,
    pub(super) tracker: &'a mut RingTracker,
    pub(super) bitstream_buffer: vk::Buffer,
    pub(super) bitstream_memory: vk::DeviceMemory,
    pub(super) bitstream_mapped: *mut u8,
    pub(super) dpb_images: &'a mut Vec<PictureSlot>,
    pub(super) output_pool: &'a Arc<SlotPool>,
    pub(super) pending_staging: &'a mut Vec<PendingStaging>,
    pub(super) fence: vk::Fence,
    pub(super) pool: vk::CommandPool,
    pub(super) commands: vk::CommandBuffer,
    pub(super) copy_pool: vk::CommandPool,
    pub(super) copy_commands: vk::CommandBuffer,
    pub(super) video_session: vk::VideoSessionKHR,
    pub(super) session_parameters: vk::VideoSessionParametersKHR,
    pub(super) session_memory: &'a mut Vec<vk::DeviceMemory>,
}

/// Owned Vulkan handles from a session whose `Drop` timed out waiting for GPU
/// quiescence. Parked here until either a subsequent poll observes completion /
/// `ERROR_DEVICE_LOST` or [`reclaim_deferred_vulkan_device`] reclaims all child
/// objects on a shared SDL device right before `SDL_DestroyRenderer` destroys
/// the underlying `VkDevice` (Vulkan VUID-vkDestroyDevice-device-05137).
struct DeferredSessionCleanup {
    device: ash::Device,
    _device_guard: Arc<DeviceGuard>,
    _semaphore_guard: Arc<SemaphoreGuard>,
    semaphore: vk::Semaphore,
    signalled: u64,
    fence_in_flight: bool,
    video_queue: ash::khr::video_queue::DeviceFn,
    ring: Vec<DecodeRingSlot>,
    tracker: RingTracker,
    bitstream_buffer: vk::Buffer,
    bitstream_memory: vk::DeviceMemory,
    bitstream_mapped: *mut u8,
    dpb_images: Vec<PictureSlot>,
    output_pool: Arc<SlotPool>,
    pending_staging: Vec<PendingStaging>,
    fence: vk::Fence,
    pool: vk::CommandPool,
    commands: vk::CommandBuffer,
    copy_pool: vk::CommandPool,
    copy_commands: vk::CommandBuffer,
    video_session: vk::VideoSessionKHR,
    session_parameters: vk::VideoSessionParametersKHR,
    session_memory: Vec<vk::DeviceMemory>,
}

// SAFETY: Every Vulkan handle and mapped pointer inside `DeferredSessionCleanup`
// was exclusively owned by the dropping session and is accessed only under
// `DEFERRED_SESSIONS` synchronization.
unsafe impl Send for DeferredSessionCleanup {}

static DEFERRED_SESSIONS: Mutex<Vec<DeferredSessionCleanup>> = Mutex::new(Vec::new());

impl DeferredSessionCleanup {
    fn try_quiesce(&mut self, bounded_wait: bool) -> bool {
        let timeout_ns = if bounded_wait {
            WAIT.as_nanos() as u64
        } else {
            0
        };
        let is_lost = |r: vk::Result| r == vk::Result::ERROR_DEVICE_LOST;
        if RingTracker::drop_should_wait_timeline(self.signalled) {
            let semaphores = [self.semaphore];
            let values = [self.signalled];
            let wait = vk::SemaphoreWaitInfo::default()
                .semaphores(&semaphores)
                .values(&values);
            // SAFETY: `self.semaphore` is kept alive by `self._semaphore_guard`.
            match unsafe { self.device.wait_semaphores(&wait, timeout_ns) } {
                Ok(()) => {}
                Err(e) if is_lost(e) => {}
                Err(_) => return false,
            }
        }
        if self.fence_in_flight {
            // SAFETY: `self.fence` is owned by this parked session entry.
            match unsafe { self.device.wait_for_fences(&[self.fence], true, timeout_ns) } {
                Ok(()) => {
                    self.fence_in_flight = false;
                }
                Err(e) if is_lost(e) => {
                    self.fence_in_flight = false;
                }
                Err(_) => return false,
            }
        }
        if bounded_wait {
            match drain_ring(&self.device, &self.ring, &mut self.tracker) {
                Ok(()) => true,
                Err(VkDecodeError::Vulkan(e)) => is_lost(e),
                Err(_) => false,
            }
        } else {
            let mut statuses = Vec::new();
            match poll_ring(&self.device, &self.ring, &mut self.tracker, &mut statuses) {
                Ok(_) => self.tracker.outstanding_len() == 0,
                Err(VkDecodeError::Vulkan(e)) => is_lost(e),
                Err(_) => false,
            }
        }
    }

    unsafe fn destroy_now(mut self) {
        // SAFETY: Caller confirmed GPU completion or `VK_ERROR_DEVICE_LOST` on
        // `self.device`, and every handle belongs exclusively to this entry.
        unsafe {
            destroy_session_handles_now(
                &self.device,
                &self.video_queue,
                &mut self.ring,
                self.bitstream_buffer,
                self.bitstream_memory,
                self.bitstream_mapped,
                &mut self.dpb_images,
                &self.output_pool,
                &mut self.pending_staging,
                self.fence,
                self.pool,
                self.commands,
                self.copy_pool,
                self.copy_commands,
                self.video_session,
                self.session_parameters,
                &self.session_memory,
            );
        }
    }
}

/// Non-blocking reclamation of any previously timed-out sessions whose GPU work
/// has since finished (or whose device returned `VK_ERROR_DEVICE_LOST`).
/// Serialized under `DEFERRED_SESSIONS` so concurrent renderer teardown cannot
/// destroy a shared `VkDevice` while an entry is being polled.
pub(super) fn poll_deferred_sessions() {
    let mut guard = DEFERRED_SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_empty() {
        return;
    }
    let mut still_pending = Vec::new();
    for mut entry in guard.drain(..) {
        if entry.try_quiesce(false) {
            // SAFETY: `try_quiesce(false)` confirmed completion or device loss.
            unsafe { entry.destroy_now() };
        } else {
            still_pending.push(entry);
        }
    }
    *guard = still_pending;
}

/// Reclaims every deferred Vulkan decode session attached to `target` BEFORE
/// the renderer's `SDL_DestroyRenderer` destroys `target` (`vkDestroyDevice`),
/// preventing Vulkan VUID-vkDestroyDevice-device-05137 child-handle leaks.
///
/// Serialized under `DEFERRED_SESSIONS` against [`poll_deferred_sessions`].
/// Uses only bounded waits (`try_quiesce`) and never calls unbounded
/// `vkDeviceWaitIdle` on the main thread, so a wedged GPU cannot hang shutdown
/// or renderer rebuild. Returns `true` when every deferred entry on `target`
/// was confirmed idle or `VK_ERROR_DEVICE_LOST` and destroyed; returns `false`
/// (keeping unresolved entries parked) otherwise, telling the caller to
/// preserve the renderer and its `VkDevice`.
#[cfg(target_os = "linux")]
pub(crate) fn reclaim_deferred_vulkan_device(target: vk::Device) -> bool {
    let mut guard = DEFERRED_SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_empty() {
        return true;
    }
    let mut keep = Vec::with_capacity(guard.len());
    let mut all_reclaimed = true;
    for mut entry in guard.drain(..) {
        if entry.device.handle() != target {
            keep.push(entry);
            continue;
        }
        // Only perform a bounded wait while reclamation can still succeed; once
        // one entry times out, switch remaining entries to non-blocking polls
        // so a wedged GPU does not stack multiple timeouts on the main thread.
        if entry.try_quiesce(all_reclaimed) {
            // SAFETY: completion or `VK_ERROR_DEVICE_LOST` was confirmed above.
            unsafe { entry.destroy_now() };
        } else {
            all_reclaimed = false;
            keep.push(entry);
        }
    }
    *guard = keep;
    all_reclaimed
}

/// Frees every session-owned Vulkan handle in reverse creation order when
/// `handles.quiesced` is `true` (every wait completed or returned
/// `VK_ERROR_DEVICE_LOST`). When a wait timed out without confirmed device
/// loss, all handles and guards are parked in [`DEFERRED_SESSIONS`] to be
/// reclaimed once completion/device-loss is observed (or before SDL destroys a
/// shared `VkDevice`).
///
/// # Safety
/// Every non-null handle in `handles` must have been created on
/// `handles.device` by the dropping session and must be freed at most once;
/// `handles.quiesced` may be `true` only after GPU completion or device loss.
pub(super) unsafe fn destroy_session_handles(handles: SessionDropHandles<'_>) {
    QUEUE_LOCK_STATS.log_and_reset();
    if !handles.quiesced {
        eprintln!(
            "nightjar vk_decode: GPU quiescence did not confirm completion or device loss during Drop; \
             deferring Vulkan session cleanup until completion or renderer teardown"
        );
        let deferred = DeferredSessionCleanup {
            device: handles.device.clone(),
            _device_guard: Arc::clone(handles.device_guard),
            _semaphore_guard: Arc::clone(handles.semaphore_guard),
            semaphore: handles.semaphore,
            signalled: handles.signalled,
            fence_in_flight: handles.fence_in_flight,
            video_queue: handles.video_queue.clone(),
            ring: std::mem::take(handles.ring),
            tracker: std::mem::take(handles.tracker),
            bitstream_buffer: handles.bitstream_buffer,
            bitstream_memory: handles.bitstream_memory,
            bitstream_mapped: handles.bitstream_mapped,
            dpb_images: std::mem::take(handles.dpb_images),
            output_pool: Arc::clone(handles.output_pool),
            pending_staging: std::mem::take(handles.pending_staging),
            fence: handles.fence,
            pool: handles.pool,
            commands: handles.commands,
            copy_pool: handles.copy_pool,
            copy_commands: handles.copy_commands,
            video_session: handles.video_session,
            session_parameters: handles.session_parameters,
            session_memory: std::mem::take(handles.session_memory),
        };
        DEFERRED_SESSIONS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(deferred);
        return;
    }
    // SAFETY: Caller guarantees every handle belongs to `handles.device`,
    // `handles.quiesced` confirmed GPU completion or `VK_ERROR_DEVICE_LOST`,
    // and this runs once per session.
    unsafe {
        destroy_session_handles_now(
            handles.device,
            handles.video_queue,
            handles.ring,
            handles.bitstream_buffer,
            handles.bitstream_memory,
            handles.bitstream_mapped,
            handles.dpb_images,
            handles.output_pool,
            handles.pending_staging,
            handles.fence,
            handles.pool,
            handles.commands,
            handles.copy_pool,
            handles.copy_commands,
            handles.video_session,
            handles.session_parameters,
            handles.session_memory,
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn destroy_session_handles_now(
    device: &ash::Device,
    video_queue: &ash::khr::video_queue::DeviceFn,
    ring: &mut Vec<DecodeRingSlot>,
    bitstream_buffer: vk::Buffer,
    bitstream_memory: vk::DeviceMemory,
    bitstream_mapped: *mut u8,
    dpb_images: &mut Vec<PictureSlot>,
    output_pool: &Arc<SlotPool>,
    pending_staging: &mut Vec<PendingStaging>,
    fence: vk::Fence,
    pool: vk::CommandPool,
    commands: vk::CommandBuffer,
    copy_pool: vk::CommandPool,
    copy_commands: vk::CommandBuffer,
    video_session: vk::VideoSessionKHR,
    session_parameters: vk::VideoSessionParametersKHR,
    session_memory: &[vk::DeviceMemory],
) {
    // SAFETY: Caller confirmed GPU completion or `VK_ERROR_DEVICE_LOST` and
    // exclusive ownership of every handle below.
    unsafe {
        destroy_pending_staging(device, pending_staging);
        // Ring slots (bitstream buffer/fence per slot; command buffers freed
        // together below). The open-time bitstream fields were moved into slot
        // 0 at open, so they are null here unless the ring never built —
        // destroy those only when present.
        let ring_commands: Vec<vk::CommandBuffer> = ring.iter().map(|slot| slot.commands).collect();
        for slot in ring.drain(..) {
            device.unmap_memory(slot.bitstream_memory);
            device.destroy_buffer(slot.bitstream_buffer, None);
            device.free_memory(slot.bitstream_memory, None);
            device.destroy_fence(slot.fence, None);
        }
        if !ring_commands.is_empty() {
            device.free_command_buffers(pool, &ring_commands);
        }
        if !bitstream_mapped.is_null() {
            device.unmap_memory(bitstream_memory);
            device.destroy_buffer(bitstream_buffer, None);
            device.free_memory(bitstream_memory, None);
        }
        // Session-owned DPB images and free output slots die here; leased
        // output slots survive with their leases (their images, the timeline
        // semaphore and an owned device are destroyed by their guards at the
        // last drop).
        drop(std::mem::take(dpb_images));
        output_pool.clear();
        device.destroy_fence(fence, None);
        if copy_pool != pool {
            device.free_command_buffers(copy_pool, &[copy_commands]);
            device.destroy_command_pool(copy_pool, None);
        } else {
            device.free_command_buffers(pool, &[copy_commands]);
        }
        device.free_command_buffers(pool, &[commands]);
        device.destroy_command_pool(pool, None);
        // The timeline semaphore is destroyed by `semaphore_guard` when its
        // last output slot drops — not here, under a possibly-live lease.
        (video_queue.destroy_video_session_parameters_khr)(
            device.handle(),
            session_parameters,
            ptr::null(),
        );
        (video_queue.destroy_video_session_khr)(device.handle(), video_session, ptr::null());
        for memory in session_memory {
            device.free_memory(*memory, None);
        }
        // Device/instance destruction belongs to `device_guard` (last `Arc`
        // drop); a shared session's guard destroys neither.
    }
}

/// Validates that a shared open's requested video queue family matches the
/// probed family and that the driver offers distinct output images (not
/// `Coincide`, which leased presentation cannot use).
pub(super) fn validate_queue_and_mode(
    codec_label: &str,
    log_prefix: &str,
    video_family_hint: Option<u32>,
    queue_family: u32,
    mode: OutputMode,
    probe: &Probe,
) -> Result<()> {
    if let Some(wanted) = video_family_hint
        && wanted != queue_family
    {
        return unsupported(format!(
            "the shared device's video queue family {wanted} does not decode {codec_label} \
             (the probe found family {queue_family} on {:?})",
            probe.device_name
        ));
    }
    if mode == OutputMode::Coincide {
        eprintln!(
            "{log_prefix} probe: {} offers only DPB-and-output coincide, \
             which leased output cannot use (see the probe line above)",
            probe.device_name
        );
        return unsupported(
            "the device offers only DPB-and-output coincide; leased presentation \
             needs distinct output images",
        );
    }
    Ok(())
}

/// Queries the optimal-tiling format features of the picked DPB and output
/// formats and refuses visibly when either lacks its required decode feature.
///
/// # Safety
/// `physical` must belong to `instance`.
pub(super) unsafe fn check_format_features(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    dpb_format: vk::Format,
    output_format: vk::Format,
    probe: &Probe,
) -> Result<(vk::FormatFeatureFlags, vk::FormatFeatureFlags)> {
    // SAFETY: Caller guarantees `physical` belongs to `instance`.
    unsafe {
        let dpb_features = format_optimal_features(instance, physical, dpb_format);
        let output_features = format_optimal_features(instance, physical, output_format);
        if format_features_refused(dpb_features, output_features) {
            return unsupported(format!(
                "picked picture formats lack the required optimal-tiling decode features \
                 (dpb 0x{:x} must carry VIDEO_DECODE_DPB, output 0x{:x} \
                 must carry VIDEO_DECODE_OUTPUT); caps were: {}",
                dpb_features.as_raw(),
                output_features.as_raw(),
                probe.describe()
            ));
        }
        Ok((dpb_features, output_features))
    }
}

/// Parameters for [`SessionCore::open`], bundling the common handles and
/// codec-selected image flags/usage overrides.
pub(super) struct SessionOpenCoreSpec<'a> {
    pub(super) instance: ash::Instance,
    pub(super) entry: Option<ash::Entry>,
    pub(super) owned: bool,
    pub(super) owned_guard: OwnedOpenGuard,
    pub(super) physical_device: vk::PhysicalDevice,
    pub(super) device: ash::Device,
    pub(super) queue_lock: *mut std::ffi::c_void,
    pub(super) queue: vk::Queue,
    pub(super) queue_family: u32,
    pub(super) copy_queue: vk::Queue,
    pub(super) copy_family: u32,
    pub(super) video_queue: ash::khr::video_queue::DeviceFn,
    pub(super) decode_queue: ash::khr::video_decode_queue::DeviceFn,
    pub(super) mem_props: &'a vk::PhysicalDeviceMemoryProperties,
    pub(super) probe: &'a Probe,
    pub(super) profile: &'a vk::VideoProfileInfoKHR<'a>,
    pub(super) dpb_props: &'a vk::VideoFormatPropertiesKHR<'static>,
    pub(super) output_props: &'a vk::VideoFormatPropertiesKHR<'static>,
    pub(super) output_features: vk::FormatFeatureFlags,
    pub(super) dpb_create_flags: vk::ImageCreateFlags,
    pub(super) dpb_extra_usage: vk::ImageUsageFlags,
    pub(super) mode: OutputMode,
    pub(super) coded: vk::Extent2D,
    pub(super) display: (u32, u32),
    pub(super) slots: u32,
    /// Pictures that may be outside the decoder at once.
    pub(super) held: u32,
    pub(super) submit_scratch_len: usize,
    pub(super) bitstream_capacity: usize,
    pub(super) log_prefix: &'a str,
    pub(super) extra_pool_log: &'a str,
}

/// Shared Vulkan Video decode session state owned by the H.264 (`vk_decode`),
/// HEVC (`vk_decode_hevc`), and AV1 (`vk_decode_av1`) sessions.
pub(super) struct SessionCore<Ref, DpbSlot> {
    pub(super) instance: ash::Instance,
    pub(super) device_guard: Arc<DeviceGuard>,
    pub(super) queue_lock: *mut std::ffi::c_void,
    pub(super) physical_device: vk::PhysicalDevice,
    pub(super) device: ash::Device,
    pub(super) queue: vk::Queue,
    pub(super) queue_family: u32,
    pub(super) copy_queue: vk::Queue,
    pub(super) copy_family: u32,
    pub(super) video_queue: ash::khr::video_queue::DeviceFn,
    pub(super) decode_queue: ash::khr::video_decode_queue::DeviceFn,
    pub(super) video_session: vk::VideoSessionKHR,
    pub(super) session_parameters: vk::VideoSessionParametersKHR,
    pub(super) session_memory: Vec<vk::DeviceMemory>,
    pub(super) semaphore: vk::Semaphore,
    pub(super) semaphore_guard: Arc<SemaphoreGuard>,
    pub(super) signalled: u64,
    pub(super) pool: vk::CommandPool,
    pub(super) commands: vk::CommandBuffer,
    pub(super) copy_pool: vk::CommandPool,
    pub(super) copy_commands: vk::CommandBuffer,
    pub(super) fence: vk::Fence,
    pub(super) fence_in_flight: AtomicBool,
    pub(super) pending_staging: Vec<PendingStaging>,
    pub(super) ring: Vec<DecodeRingSlot>,
    pub(super) tracker: RingTracker,
    pub(super) submit_scratch: SubmitScratch<Ref, DpbSlot>,
    pub(super) dpb_images: Vec<PictureSlot>,
    pub(super) layered_dpb: bool,
    pub(super) layered_array_layers: u32,
    pub(super) dpb_component_mapping: vk::ComponentMapping,
    pub(super) output_component_mapping: vk::ComponentMapping,
    pub(super) output_pool: Arc<SlotPool>,
    pub(super) generation: u64,
    pub(super) mode: OutputMode,
    pub(super) format: vk::Format,
    pub(super) output_format: vk::Format,
    pub(super) dpb_create_flags: vk::ImageCreateFlags,
    pub(super) output_create_flags: vk::ImageCreateFlags,
    pub(super) dpb_usage_flags: vk::ImageUsageFlags,
    pub(super) output_usage_flags: vk::ImageUsageFlags,
    pub(super) coded: vk::Extent2D,
    pub(super) display: (u32, u32),
    pub(super) active_reference_pictures: u32,
    pub(super) bitstream_buffer: vk::Buffer,
    pub(super) bitstream_memory: vk::DeviceMemory,
    pub(super) bitstream_mapped: *mut u8,
    pub(super) bitstream_capacity: usize,
    pub(super) min_bitstream_size_alignment: u64,
}

// SAFETY: a session core is owned outright by one decoder session at a time and
// moved only by ownership (never shared); its methods take `&mut self` for every
// submit, and the raw staging/scratch pointers are touched only by that owner.
unsafe impl<Ref, DpbSlot> Send for SessionCore<Ref, DpbSlot> {}

impl<Ref, DpbSlot> SessionCore<Ref, DpbSlot> {
    /// Creates the video session, codec-specific session parameters, session
    /// memory, queue objects, async decode ring and picture pools, then resets
    /// the video session and transitions its images in one submission.
    ///
    /// # Safety
    /// All Vulkan handles inside `spec` must be live and compatible; the
    /// returned `SessionCore` owns every object it creates (and takes ownership
    /// of `spec.owned_guard`'s validation/instance state).
    pub(super) unsafe fn open<E, F>(
        mut spec: SessionOpenCoreSpec<'_>,
        create_session_parameters: F,
    ) -> std::result::Result<Self, E>
    where
        E: From<VkDecodeError>,
        F: FnOnce(
            &ash::Device,
            &ash::khr::video_queue::DeviceFn,
            vk::VideoSessionKHR,
        ) -> std::result::Result<vk::VideoSessionParametersKHR, E>,
    {
        // SAFETY: Caller guarantees every handle in `spec` matches; partial
        // creations unwind through `destroy_video_session_khr`, `SessionOpenGuard`,
        // and `SessionCore::quiesce_and_destroy`.
        unsafe {
            let video_session = create_video_session(
                &spec.device,
                &spec.video_queue,
                spec.queue_family,
                spec.profile,
                spec.output_props.format,
                spec.dpb_props.format,
                spec.probe,
            )?;
            let session_parameters =
                match create_session_parameters(&spec.device, &spec.video_queue, video_session) {
                    Ok(parameters) => parameters,
                    Err(err) => {
                        (spec.video_queue.destroy_video_session_khr)(
                            spec.device.handle(),
                            video_session,
                            ptr::null(),
                        );
                        return Err(err);
                    }
                };
            let session_memory = allocate_and_bind_session_memory(
                &spec.device,
                &spec.video_queue,
                video_session,
                session_parameters,
                spec.mem_props,
                spec.log_prefix,
            )?;
            let mut open_guard = SessionOpenGuard::new(
                &spec.device,
                &spec.video_queue,
                &spec.instance,
                spec.owned_guard.disarm(),
                spec.owned,
                video_session,
                session_parameters,
                session_memory,
            );
            let bitstream_capacity = create_session_queue_objects(
                &spec.device,
                (spec.queue_family, spec.copy_family),
                spec.mem_props,
                spec.profile,
                spec.bitstream_capacity,
                spec.probe.min_bitstream_size_alignment,
                &mut open_guard,
            )?;
            let super::vk_decode::SessionOpenParts {
                validation,
                session_memory,
                semaphore,
                pool,
                commands,
                copy_pool,
                copy_commands,
                fence,
                bitstream_buffer,
                bitstream_memory,
                bitstream_mapped,
            } = open_guard.disarm();
            let device_guard = Arc::new(DeviceGuard::new(
                spec.entry,
                spec.owned.then(|| spec.instance.clone()),
                spec.device.clone(),
                if spec.owned {
                    super::vk_decode::DeviceOwnership::Owned
                } else {
                    super::vk_decode::DeviceOwnership::Shared
                },
                validation,
            ));
            let semaphore_guard =
                Arc::new(SemaphoreGuard::new(semaphore, Arc::clone(&device_guard)));
            let dpb_usage_flags = match spec.mode {
                OutputMode::Distinct => {
                    vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR | spec.dpb_extra_usage
                }
                OutputMode::Coincide => {
                    spec.dpb_props.image_usage_flags
                        & (vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR
                            | vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR
                            | vk::ImageUsageFlags::TRANSFER_SRC
                            | vk::ImageUsageFlags::SAMPLED)
                }
            };
            let output_usage_flags = output_usage_with_storage(
                spec.output_props.image_usage_flags
                    & (vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR
                        | vk::ImageUsageFlags::TRANSFER_SRC
                        | vk::ImageUsageFlags::SAMPLED),
                spec.output_features,
            );
            let core = Self {
                instance: spec.instance,
                device_guard,
                queue_lock: spec.queue_lock,
                physical_device: spec.physical_device,
                device: spec.device,
                queue: spec.queue,
                queue_family: spec.queue_family,
                copy_queue: spec.copy_queue,
                copy_family: spec.copy_family,
                video_queue: spec.video_queue,
                decode_queue: spec.decode_queue,
                video_session,
                session_parameters,
                session_memory,
                semaphore,
                semaphore_guard,
                signalled: 0,
                pool,
                commands,
                copy_pool,
                copy_commands,
                fence,
                fence_in_flight: AtomicBool::new(false),
                pending_staging: Vec::new(),
                ring: Vec::new(),
                tracker: RingTracker::new(),
                submit_scratch: SubmitScratch::new(spec.submit_scratch_len),
                dpb_images: Vec::new(),
                layered_dpb: layered_dpb_required(
                    spec.probe.capability_flags,
                    spec.probe.decode_flags,
                ),
                layered_array_layers: spec.probe.max_dpb_slots,
                dpb_component_mapping: spec.dpb_props.component_mapping,
                output_component_mapping: spec.output_props.component_mapping,
                output_pool: Arc::new(FreeList::new(Vec::new())),
                generation: next_session_generation(),
                mode: spec.mode,
                format: spec.dpb_props.format,
                output_format: spec.output_props.format,
                dpb_create_flags: spec.dpb_create_flags,
                output_create_flags: spec.output_props.image_create_flags
                    | vk::ImageCreateFlags::MUTABLE_FORMAT
                    | vk::ImageCreateFlags::EXTENDED_USAGE,
                dpb_usage_flags,
                output_usage_flags,
                coded: spec.coded,
                display: spec.display,
                active_reference_pictures: spec.probe.max_active_reference_pictures,
                bitstream_buffer,
                bitstream_memory,
                bitstream_mapped,
                bitstream_capacity,
                min_bitstream_size_alignment: spec.probe.min_bitstream_size_alignment.max(1),
            };
            // Ensure child Vulkan handles are destroyed cleanly if `open_decode_ring`
            // or `make_picture_pools` fails after `open_guard.disarm()`.
            struct CoreInitGuard<Ref, DpbSlot>(Option<SessionCore<Ref, DpbSlot>>);
            impl<Ref, DpbSlot> Drop for CoreInitGuard<Ref, DpbSlot> {
                fn drop(&mut self) {
                    if let Some(mut core) = self.0.take() {
                        core.quiesce_and_destroy(true);
                    }
                }
            }
            let mut guard = CoreInitGuard(Some(core));
            let core = guard.0.as_mut().expect("core present");
            core.open_decode_ring(spec.mem_props, spec.profile)?;
            core.make_picture_pools(
                spec.slots,
                spec.held,
                spec.mem_props,
                spec.probe,
                spec.profile,
                spec.log_prefix,
                spec.extra_pool_log,
            )?;
            Ok(guard.0.take().expect("core present"))
        }
    }

    pub(super) fn submit_ctx(&self) -> QueueSubmitCtx<'_> {
        QueueSubmitCtx {
            device: &self.device,
            queue_lock: self.queue_lock,
            fence: self.fence,
            fence_in_flight: &self.fence_in_flight,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn make_picture_pools(
        &mut self,
        slots: u32,
        held: u32,
        mem_props: &vk::PhysicalDeviceMemoryProperties,
        probe: &Probe,
        profile: &vk::VideoProfileInfoKHR<'_>,
        log_prefix: &str,
        extra_log: &str,
    ) -> Result<()> {
        // SAFETY: all handles belong to this session's live device. Pools are
        // installed onto `self` before the layout-transition submit so a wait
        // timeout retains them until `Drop` quiescence confirms completion.
        let pools = unsafe {
            self.submit_ctx().allocate_picture_pools(
                &PicturePoolParams {
                    instance: &self.instance,
                    physical_device: self.physical_device,
                    device_guard: &self.device_guard,
                    semaphore_guard: &self.semaphore_guard,
                    queue_family: self.queue_family,
                    copy_family: self.copy_family,
                    mode: self.mode,
                    layered_dpb: self.layered_dpb,
                    layered_array_layers: self.layered_array_layers,
                    format: self.format,
                    output_format: self.output_format,
                    dpb_create_flags: self.dpb_create_flags,
                    output_create_flags: self.output_create_flags,
                    dpb_usage_flags: self.dpb_usage_flags,
                    output_usage_flags: self.output_usage_flags,
                    dpb_component_mapping: self.dpb_component_mapping,
                    output_component_mapping: self.output_component_mapping,
                    coded: self.coded,
                    slots,
                    held,
                    log_prefix,
                    extra_log,
                },
                mem_props,
                probe,
                profile,
            )?
        };
        self.dpb_images = pools.dpb_images;
        if let Some(output_pool) = pools.output_pool {
            self.output_pool = output_pool;
        }
        let barriers: Vec<_> = self
            .dpb_images
            .iter()
            .map(|slot| pool_barrier(slot.image, true, pools.layered))
            .chain(
                pools
                    .output_handles
                    .iter()
                    .map(|&image| pool_barrier(image, false, false)),
            )
            .collect();
        // SAFETY: The session owns both pools across the submit and any timeout.
        // The freshly created command buffer has no outstanding work.
        unsafe {
            self.submit_ctx().initialize_video_session(
                self.commands,
                self.queue,
                &self.video_queue,
                self.video_session,
                self.session_parameters,
                &barriers,
            )
        }
    }

    pub(super) fn open_decode_ring(
        &mut self,
        mem_props: &vk::PhysicalDeviceMemoryProperties,
        profile: &vk::VideoProfileInfoKHR<'_>,
    ) -> Result<()> {
        // SAFETY: this session's device/pool/mem_props pair; the returned
        // slots are freed by `quiesce_and_destroy`.
        self.ring = unsafe {
            open_decode_ring(
                &self.device,
                self.pool,
                mem_props,
                profile,
                self.bitstream_capacity,
                (
                    &mut self.bitstream_buffer,
                    &mut self.bitstream_memory,
                    &mut self.bitstream_mapped,
                ),
            )?
        };
        Ok(())
    }

    pub(super) fn poll_ring(&mut self) -> Result<u64> {
        poll_ring(
            &self.device,
            &self.ring,
            &mut self.tracker,
            &mut self.submit_scratch.statuses,
        )
    }

    pub(super) fn begin_decode_submit<E: From<VkDecodeError>>(
        &mut self,
        drain_extra: impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<usize, E> {
        begin_decode_submit(
            &self.device,
            &self.ring,
            &mut self.tracker,
            &mut self.submit_scratch.statuses,
            drain_extra,
        )
    }

    pub(super) fn drain_ring(&mut self) -> Result<()> {
        drain_ring(&self.device, &self.ring, &mut self.tracker)
    }

    pub(super) fn wait_timeline(&self, value: u64) -> Result<()> {
        self.submit_ctx().wait_timeline(self.semaphore, value)
    }

    pub(super) fn copy_plane_to_host(&mut self, image: vk::Image, plane: usize) -> Result<Vec<u8>> {
        // SAFETY: callers drain the decode ring before calling readback, and
        // every handle below belongs to this session's live device.
        let mut pending = std::mem::take(&mut self.pending_staging);
        let res = unsafe {
            self.submit_ctx().copy_plane_to_host(
                &ReadbackParams {
                    instance: &self.instance,
                    physical_device: self.physical_device,
                    queue_family: self.queue_family,
                    copy_family: self.copy_family,
                    copy_queue: self.copy_queue,
                    copy_commands: self.copy_commands,
                    coded: self.coded,
                    display: self.display,
                    output_format: self.output_format,
                },
                image,
                plane,
                &mut pending,
            )
        };
        self.pending_staging = pending;
        res
    }

    /// Quiesces the timeline semaphore, auxiliary fence, and async decode ring
    /// using bounded waits, then destroys (or defers, on timeout) all
    /// session-owned Vulkan handles.
    pub(super) fn quiesce_and_destroy(&mut self, extra_quiesced: bool) {
        let is_lost =
            |e: &VkDecodeError| matches!(e, VkDecodeError::Vulkan(vk::Result::ERROR_DEVICE_LOST));
        let timeline_ok = !RingTracker::drop_should_wait_timeline(self.signalled)
            || wait_allows_destroy(&self.wait_timeline(self.signalled), is_lost);
        let fence_ok = !self.fence_in_flight.load(Ordering::Acquire)
            || wait_allows_destroy(&self.submit_ctx().wait_fence(), is_lost);
        let ring_ok = wait_allows_destroy(&self.drain_ring(), is_lost);
        let quiesced = timeline_ok && fence_ok && ring_ok && extra_quiesced;
        // SAFETY: every handle below was made by this session and is freed
        // at most once, and only when `quiesced` confirmed GPU completion or
        // device loss.
        unsafe {
            destroy_session_handles(SessionDropHandles {
                quiesced,
                device: &self.device,
                device_guard: &self.device_guard,
                semaphore_guard: &self.semaphore_guard,
                semaphore: self.semaphore,
                signalled: self.signalled,
                fence_in_flight: self.fence_in_flight.load(Ordering::Acquire),
                video_queue: &self.video_queue,
                ring: &mut self.ring,
                tracker: &mut self.tracker,
                bitstream_buffer: self.bitstream_buffer,
                bitstream_memory: self.bitstream_memory,
                bitstream_mapped: self.bitstream_mapped,
                dpb_images: &mut self.dpb_images,
                output_pool: &self.output_pool,
                pending_staging: &mut self.pending_staging,
                fence: self.fence,
                pool: self.pool,
                commands: self.commands,
                copy_pool: self.copy_pool,
                copy_commands: self.copy_commands,
                video_session: self.video_session,
                session_parameters: self.session_parameters,
                session_memory: &mut self.session_memory,
            });
        }
    }
}

/// Borrowed handles and scratch buffers for [`submit_decode_parts`].
pub(super) struct SubmitDecodeParts<'a> {
    pub(super) ctx: QueueSubmitCtx<'a>,
    pub(super) target: DecodeSubmitTarget<'a>,
    pub(super) decode_info: &'a vk::VideoDecodeInfoKHR<'a>,
    pub(super) reference_slots: &'a [vk::VideoReferenceSlotInfoKHR<'a>],
    pub(super) barrier_images: &'a [(vk::Image, bool, u32)],
    pub(super) seen: &'a mut Vec<vk::Image>,
    pub(super) image_barriers: &'a mut Vec<vk::ImageMemoryBarrier2<'static>>,
}

/// Records barriers + begin/decode/end on `parts.target.ring_slot`'s command
/// buffer and submits it signalling `parts.target.semaphore` at
/// `parts.target.next_signalled`, without waiting for the fence.
pub(super) fn submit_decode_parts(parts: SubmitDecodeParts<'_>) -> Result<()> {
    // SAFETY: plain Vulkan calls on the session's live handles; the ring
    // slot's command buffer and fence were proven free (and its fence
    // resettable) by `begin_decode_submit` before staging.
    unsafe {
        parts.ctx.submit_decode(
            &parts.target,
            parts.decode_info,
            parts.reference_slots,
            parts.barrier_images,
            parts.seen,
            parts.image_barriers,
        )?;
    }
    Ok(())
}

/// Shared verification and benchmark helpers for the Vulkan Video codec test
/// suites (`vk_decode_tests`, `vk_decode_hevc_tests`, `vk_decode_av1_tests`).
#[cfg(test)]
pub(super) mod test_helpers {
    use std::time::Duration;

    /// Median/p95/mean of bench durations (p95 nearest-rank: `ceil(0.95 * n)`th
    /// smallest). Empty input reads as zero so a degenerate clip cannot panic
    /// the timing print.
    pub(in crate::native_decode) fn bench_stats(
        durations: &[Duration],
    ) -> (Duration, Duration, Duration) {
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

    /// A Vulkan 10-bit plane-0 copy (`copy_plane0_to_host`, samples in the high
    /// bits of each 16-bit word) reduced to true 10-bit codes packed
    /// little-endian — the same code values a low-bits `yuv420p10le` software
    /// plane holds (`>> 6` also inverts `G10X6` to `R16` UNORM conversion).
    pub(in crate::native_decode) fn vk10_luma_code_bytes(plane: &[u8]) -> Vec<u8> {
        plane
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|word| (u16::from_le_bytes(*word) >> 6).to_le_bytes())
            .collect()
    }

    /// Sorts `(order_key, hash)` pairs by `order_key` (POC for HEVC,
    /// `order_hint` for AV1) and returns the first `count` hashes.
    pub(in crate::native_decode) fn display_order_hashes<K: Ord + Clone>(
        order_hashes: &[(K, String)],
        count: usize,
    ) -> Vec<String> {
        let mut sorted = order_hashes.to_vec();
        sorted.sort_by(|(a, _), (b, _)| a.cmp(b));
        sorted
            .into_iter()
            .take(count)
            .map(|(_, hash)| hash)
            .collect()
    }

    fn hash_ffmpeg_luma(
        codec: crate::media::Codec,
        samples: &[Vec<u8>],
        count: usize,
        display_width: u32,
        display_height: u32,
        reduce_10bit: bool,
    ) -> Option<Vec<String>> {
        use sha2::{Digest, Sha256};
        let mut decoder =
            crate::media::VideoDecoder::open(codec, crate::media::Hardware::None, 2, false).ok()?;
        let mut hashes = Vec::new();
        for (index, sample) in samples.iter().enumerate() {
            if hashes.len() >= count {
                break;
            }
            let pts = index as i64;
            let mut status = decoder.send(sample, pts);
            if status == crate::media::AGAIN {
                while matches!(decoder.receive(), crate::media::Received::Frame(_)) {}
                status = decoder.send(sample, pts);
            }
            if status < 0 {
                return None;
            }
            loop {
                match decoder.receive() {
                    crate::media::Received::Frame(frame) => {
                        if hashes.len() < count {
                            let info = frame.info();
                            if info.data[0].is_null() || info.linesize[0] <= 0 {
                                return None;
                            }
                            let rows = (info.height.max(0) as usize).min(display_height as usize);
                            let mut digest = Sha256::new();
                            if reduce_10bit {
                                if info.ten_bit == 0 {
                                    return None;
                                }
                                let high_bits = match info.kind {
                                    crate::media::FRAME_YUV420P10
                                    | crate::media::FRAME_YUV444P10 => false,
                                    crate::media::FRAME_P010 => true,
                                    _ => return None,
                                };
                                let width =
                                    (display_width as usize * 2).min(info.linesize[0] as usize);
                                // SAFETY: the software frame's plane 0 is host memory of
                                // linesize[0] x height, live while `frame` is.
                                unsafe {
                                    for y in 0..rows {
                                        let start = info.data[0].add(y * info.linesize[0] as usize);
                                        let row = std::slice::from_raw_parts(start, width);
                                        for word in row.as_chunks::<2>().0 {
                                            let stored = u16::from_le_bytes(*word);
                                            let code = if high_bits {
                                                stored >> 6
                                            } else {
                                                stored & 0x3FF
                                            };
                                            digest.update(code.to_le_bytes());
                                        }
                                    }
                                }
                            } else {
                                let sample_bytes = if info.ten_bit != 0 { 2 } else { 1 };
                                let width = (display_width as usize * sample_bytes)
                                    .min(info.linesize[0] as usize);
                                // SAFETY: the software frame's plane 0 is host memory of
                                // linesize[0] x height, live while `frame` is.
                                unsafe {
                                    for y in 0..rows {
                                        let start = info.data[0].add(y * info.linesize[0] as usize);
                                        digest.update(std::slice::from_raw_parts(start, width));
                                    }
                                }
                            }
                            hashes.push(format!("{:x}", digest.finalize()));
                        }
                    }
                    crate::media::Received::None => break,
                    crate::media::Received::Error => return None,
                }
            }
        }
        (hashes.len() == count).then_some(hashes)
    }

    /// SHA-256 over tight display luma rows of the first `count`
    /// software-decoded pictures for `codec`.
    pub(in crate::native_decode) fn ffmpeg_luma_hashes(
        codec: crate::media::Codec,
        samples: &[Vec<u8>],
        count: usize,
        display_width: u32,
        display_height: u32,
    ) -> Option<Vec<String>> {
        hash_ffmpeg_luma(codec, samples, count, display_width, display_height, false)
    }

    /// 10-bit counterpart of [`ffmpeg_luma_hashes`]: SHA-256 over tight display
    /// luma rows reduced to true 10-bit codes packed little-endian.
    pub(in crate::native_decode) fn ffmpeg_luma10_hashes(
        codec: crate::media::Codec,
        samples: &[Vec<u8>],
        count: usize,
        display_width: u32,
        display_height: u32,
    ) -> Option<Vec<String>> {
        hash_ffmpeg_luma(codec, samples, count, display_width, display_height, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_images_enter_their_role_layouts() {
        assert!(
            pool_initial_layout(true) == vk::ImageLayout::VIDEO_DECODE_DPB_KHR,
            "DPB images are reference/setup slots"
        );
        assert!(
            pool_initial_layout(false) == vk::ImageLayout::VIDEO_DECODE_DST_KHR,
            "distinct output images are decode destinations"
        );
    }

    #[test]
    fn session_initialization_transitions_every_reference_layer_but_one_output_layer() {
        for layered in [false, true] {
            for dpb in [false, true] {
                let barrier = pool_barrier(vk::Image::null(), dpb, layered);
                assert!(barrier.new_layout == pool_initial_layout(dpb));
                assert_eq!(
                    barrier.subresource_range.layer_count,
                    if dpb && layered {
                        vk::REMAINING_ARRAY_LAYERS
                    } else {
                        1
                    }
                );
                let access = barrier.dst_access_mask;
                assert!(access.contains(vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR));
                assert_eq!(
                    access.contains(vk::AccessFlags2::VIDEO_DECODE_READ_KHR),
                    dpb
                );
            }
        }
    }

    #[test]
    fn open_refuses_formats_lacking_decode_features() {
        let dpb = vk::FormatFeatureFlags::VIDEO_DECODE_DPB_KHR;
        let dst = vk::FormatFeatureFlags::VIDEO_DECODE_OUTPUT_KHR;
        let storage = vk::FormatFeatureFlags::STORAGE_IMAGE;
        assert!(
            !format_features_refused(dpb, dst),
            "distinct DPB format with VIDEO_DECODE_DPB alone suffices"
        );
        assert!(
            format_features_refused(dst, dpb),
            "DPB format without the DPB feature refuses"
        );
        assert!(
            format_features_refused(dpb | dst, dpb),
            "output format without the OUTPUT feature refuses"
        );
        assert!(
            format_features_refused(
                vk::FormatFeatureFlags::empty(),
                vk::FormatFeatureFlags::empty()
            ),
            "featureless picked formats refuse"
        );
        assert!(
            !format_features_refused(dpb | dst, dst),
            "complete picked formats open"
        );
        assert!(
            !format_features_refused(dpb | dst | storage, dst | storage),
            "extra features (incl. STORAGE) do not refuse"
        );
    }

    #[test]
    fn vk10_luma_codes_drop_the_high_bits_padding() {
        let plane: Vec<u8> = [0u16, 1 << 6, 512 << 6, 1023 << 6]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let expected: Vec<u8> = [0u16, 1, 512, 1023]
            .iter()
            .flat_map(|code| code.to_le_bytes())
            .collect();
        assert_eq!(test_helpers::vk10_luma_code_bytes(&plane), expected);
    }
}
