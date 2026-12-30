//! Pure copy-slot tracking (`Held`, `HeldFrame`), external queue-family ownership barriers, and
//! in-place VA-API sampling eligibility and lifetime state machine (`SampleGpu`, `Sampled`).

use std::time::Duration;

use ash::vk;

use crate::media::ffi::{AVFrame, av_frame_free};

use super::device::picture_format;

/// How long the presenter waits for its copy of the picture before last to finish.
pub(super) const COPY_WAIT: Duration = Duration::from_secs(1);
/// Command buffers the copies take turns with.
pub(super) const SLOTS: usize = 3;

/// How many mapped VAAPI pictures the presenter keeps beyond the one it shows, each until its
/// copy is done (`Held`, one per copy slot): a VAAPI pool that maps gets this many more surfaces.
pub const MAPPED_HELD: i32 = SLOTS as i32;

/// Items kept per copy slot until that slot's copy is done: mapped VAAPI pictures, whose freeing
/// would otherwise wait on the presenter's thread for the copy just submitted, and which give
/// their VAAPI surface back to the decoder only once the GPU no longer reads it.
pub(super) struct Held<T> {
    items: Vec<(usize, T)>,
}

impl<T> Held<T> {
    pub(super) fn new() -> Self {
        Self { items: Vec::new() }
    }

    /// Keeps `item` for `slot`'s copy; what the slot held before comes back (its copy was waited
    /// for before the slot was used again).
    pub(super) fn hold(&mut self, slot: usize, item: T) -> Option<T> {
        let before = self.take(slot);
        self.items.push((slot, item));
        before
    }

    /// What `slot` held.
    pub(super) fn take(&mut self, slot: usize) -> Option<T> {
        let at = self.items.iter().position(|&(held, _)| held == slot)?;
        Some(self.items.swap_remove(at).1)
    }

    /// Drops entries whose slots are `done` in place without allocating.
    pub(super) fn drop_finished(&mut self, done: impl Fn(usize) -> bool) {
        self.items.retain_mut(|&mut (slot, _)| !done(slot));
    }

    /// What the slots whose copies are `done` held.
    #[cfg(test)]
    pub(super) fn release(&mut self, done: impl Fn(usize) -> bool) -> Vec<T> {
        let mut released = Vec::new();
        let mut index = 0;
        while index < self.items.len() {
            if done(self.items[index].0) {
                released.push(self.items.swap_remove(index).1);
            } else {
                index += 1;
            }
        }
        released
    }

    /// Everything still held, for after the device is idle.
    pub(super) fn drain(&mut self) -> Vec<T> {
        self.items.drain(..).map(|(_, item)| item).collect()
    }
}

/// A reference to a mapped picture, freed (unmapped) when dropped.
pub(super) struct HeldFrame(pub(super) *mut AVFrame);

impl Drop for HeldFrame {
    fn drop(&mut self) {
        // SAFETY: Our own reference (`av_frame_clone`).
        unsafe { av_frame_free(&mut self.0) };
    }
}

/// The layout a freshly imported external DMA-BUF image is acquired from on its first Vulkan use:
/// `GENERAL` (the canonical DRM PRIME / DMA-BUF interop layout). Vulkan's `VkImageCreateInfo`
/// requires `initialLayout = UNDEFINED` for DRM format modifier images, but transitioning populated
/// external memory out of `UNDEFINED` permits the driver to discard its contents (observed on Intel
/// ANV; Khronos Vulkan-Docs#2652). Acquiring directly from `GENERAL` preserves VA-API's decoded
/// pixels and avoids a map-time round-trip barrier submission.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) const fn fresh_import_layout() -> vk::ImageLayout {
    vk::ImageLayout::GENERAL
}

/// Whether `owner` names an external/foreign producer queue family (`VK_QUEUE_FAMILY_EXTERNAL` or
/// `VK_QUEUE_FAMILY_FOREIGN_EXT`) requiring a queue-family ownership acquire and release around
/// Vulkan use.
pub(super) const fn is_external_queue_family(owner: u32) -> bool {
    owner == vk::QUEUE_FAMILY_EXTERNAL || owner == vk::QUEUE_FAMILY_FOREIGN_EXT
}

/// The old layout and the queue families of a picture image's barrier before the copy or sample:
/// an imported image (`VK_QUEUE_FAMILY_FOREIGN_EXT` when enabled, else `VK_QUEUE_FAMILY_EXTERNAL`)
/// is acquired from outside Vulkan by the renderer's `family`, and released back after use
/// (`release`); FFmpeg's own images are shared and need no transfer. The old layout is the stored
/// one as-is: a kept VA-API import starts in `GENERAL` (`fresh_import_layout`), and a released or
/// reused one is in `GENERAL` too (`release` left it there, `ready_for_reuse` restores it).
pub(super) fn acquire(
    owner: u32,
    layout: vk::ImageLayout,
    family: u32,
) -> (vk::ImageLayout, u32, u32) {
    if is_external_queue_family(owner) {
        (layout, owner, family)
    } else {
        (layout, vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED)
    }
}

/// The stage an acquire barrier synchronises a picture's prior accesses at: always
/// `ALL_COMMANDS`, whatever `access` says. A mapped VA-API import carries no Vulkan access
/// (VA-API wrote it, outside Vulkan), and narrowing the stage to the reading stage then —
/// `COPY` for the plane copy, `FRAGMENT_SHADER` for sampling in place — made its pictures
/// read black on ANV through the presenter, while the same import copied to host memory
/// under `ALL_COMMANDS` (the mapped-VA-API diagnostic) and FFmpeg's Vulkan filter barriers
/// read it bit-perfect. Decode images carry their decode access and took `ALL_COMMANDS`
/// already, so only the empty-access branch changes.
pub(super) fn acquire_stage(access: vk::AccessFlags2) -> vk::PipelineStageFlags2 {
    let _ = access;
    vk::PipelineStageFlags2::ALL_COMMANDS
}

/// The barrier after the copy that gives an acquired imported `image` back to VA-API: from the
/// renderer's `family` to `external_family` (`VK_QUEUE_FAMILY_FOREIGN_EXT` or
/// `VK_QUEUE_FAMILY_EXTERNAL`), from the copy's `TRANSFER_SRC_OPTIMAL` to `GENERAL`, after the
/// copy's reads (a release's destination scope is the external owner's).
pub(super) fn release(
    image: vk::Image,
    family: u32,
    external_family: u32,
) -> vk::ImageMemoryBarrier2<'static> {
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::COPY)
        .src_access_mask(vk::AccessFlags2::TRANSFER_READ)
        .dst_stage_mask(vk::PipelineStageFlags2::NONE)
        .dst_access_mask(vk::AccessFlags2::NONE)
        .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
        .new_layout(vk::ImageLayout::GENERAL)
        .src_queue_family_index(family)
        .dst_queue_family_index(external_family)
        .image(image)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        })
}

/// The layout and owner a picture image of `owner` is left with after its copy, for the frame:
/// an imported one released to its external owner (`release`) in GENERAL; any other in
/// TRANSFER_SRC_OPTIMAL, its owner kept.
pub(super) fn after_copy(owner: u32) -> (vk::ImageLayout, u32) {
    if is_external_queue_family(owner) {
        (vk::ImageLayout::GENERAL, owner)
    } else {
        (vk::ImageLayout::TRANSFER_SRC_OPTIMAL, owner)
    }
}

/// Set to 0, decoded VA-API and Vulkan video pictures are copied into the presenter's planes
/// (`Planes::copy`) as before, instead of being sampled where the decoder wrote them.
pub const SAMPLE_ENVIRONMENT: &str = "NIGHTJAR_VIDEO_SAMPLE_PICTURES";

/// What `SAMPLE_ENVIRONMENT`'s value asks for: sampling, unless it is 0.
pub fn sample_switched_on(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_none_or(|value| value != "0")
}

/// How a decoded Linux video picture reaches the renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Sampled where the decoder wrote it, held until the draws that read it are fenced (`Sampled`).
    Sample,
    /// Copied into the presenter's planes (`Planes::copy`); the reason is logged once.
    Copy(&'static str),
}

/// What the route depends on, per stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Eligibility {
    /// `SAMPLE_ENVIRONMENT` does not turn sampling off.
    pub switched_on: bool,
    /// The driver samples the picture's format with its DRM modifier: `ImportDevice::check_importable`
    /// with SAMPLED usage passes.
    pub sampleable: bool,
    /// The VA-API pool has a surface beyond the ones the presenter holds (`SAMPLED_HELD`).
    pub spare_surface: bool,
    /// The consumer needs a copy that outlives the picture (the packed 4:4:4 rebuild reads its planes
    /// after the copy and keeps no picture).
    pub stable_copy: bool,
}

/// The first reason that rules sampling out, in the order they are checked; `Sample` when none does.
pub fn route(eligibility: Eligibility) -> Route {
    if !eligibility.switched_on {
        Route::Copy("NIGHTJAR_VIDEO_SAMPLE_PICTURES=0")
    } else if eligibility.stable_copy {
        Route::Copy("the consumer needs a copy that outlives the picture")
    } else if !eligibility.sampleable {
        Route::Copy("the driver does not sample this DMA-BUF format and modifier")
    } else if !eligibility.spare_surface {
        Route::Copy("the VA-API pool has no surface beyond the ones the presenter holds")
    } else {
        Route::Sample
    }
}

/// Surfaces a VA-API pool keeps beyond the decoder's when pictures are sampled: the shown picture
/// and the ones whose release is not fenced yet (at most `SLOTS` of them), so one more than
/// `MAPPED_HELD`.
pub const SAMPLED_HELD: i32 = MAPPED_HELD + 1;

/// The surfaces a VAAPI pool that maps keeps beyond the decoder's: `SAMPLED_HELD` when pictures are
/// sampled in place (`SAMPLE_ENVIRONMENT`), else `MAPPED_HELD`.
pub fn mapped_held() -> i32 {
    if sample_switched_on(std::env::var_os(SAMPLE_ENVIRONMENT).as_deref()) {
        SAMPLED_HELD
    } else {
        MAPPED_HELD
    }
}

/// How the log says the route.
pub fn describe_route(route: Route) -> String {
    match route {
        Route::Sample => "VA-API and Vulkan video pictures are sampled in place".into(),
        Route::Copy(why) => format!(
            "VA-API and Vulkan video pictures are copied into the presenter's planes: {why}"
        ),
    }
}

/// The GPU work a sampled picture takes, in the order it is queued on the renderer's queue.
pub trait SampleGpu {
    /// Submits what the renderer recorded (`SDL_FlushRenderer`), so every draw so far is ahead of
    /// what is queued after it.
    fn flush(&mut self) -> Result<(), String>;
    /// Blocks until the work last queued on `slot` has finished.
    fn wait(&mut self, slot: usize) -> Result<(), String>;
    /// Whether the work last queued on `slot` has finished.
    fn finished(&self, slot: usize) -> bool;
    /// Queues the barrier that hands the picture of `slot` to the renderer for sampling, after its decode.
    fn acquire(&mut self, slot: usize) -> Result<(), String>;
    /// Queues the barrier that gives the picture of `slot` back to the decoder behind the draws the
    /// last flush submitted, and signals `slot`'s fence once it is done.
    fn release(&mut self, slot: usize) -> Result<(), String>;
    /// Queues the acquire of `acquire_slot` and release of `release_slot` (signaling
    /// `release_slot`'s fence) in one submission. Defaults to calling `acquire` then `release`.
    fn swap(&mut self, acquire_slot: usize, release_slot: usize) -> Result<(), String> {
        self.acquire(acquire_slot)?;
        self.release(release_slot)
    }
}

/// The pictures the presenter samples in place. The shown one is held until the next picture is
/// shown; then its release is queued after the draws that read it (behind the flush), and the
/// picture is handed back to the decoder only once that release's fence has finished. Reuse
/// waits only for releases still pending, so at most `slots` pictures are held at once.
pub struct Sampled<P> {
    slots: usize,
    next: usize,
    /// The picture shown, and its slot.
    shown: Option<(P, usize)>,
    /// Released pictures whose fence has not been seen finished yet, and their slots.
    returning: Vec<(P, usize)>,
    /// Pictures whose release barrier submission failed; quarantined until teardown so
    /// `collect()` never returns an unreleased surface to the decoder early.
    quarantined: Vec<P>,
    /// Persistent error recorded once a release barrier fails so neither `show()` nor `finish()`
    /// falsely succeeds while unreleased pictures remain quarantined.
    quarantine_error: Option<String>,
}

impl<P> Sampled<P> {
    pub fn new(slots: usize) -> Self {
        Self {
            slots,
            next: 0,
            shown: None,
            returning: Vec::new(),
            quarantined: Vec::new(),
            quarantine_error: None,
        }
    }

    /// Pictures held: the shown one, those awaiting release fences, and any quarantined
    /// after a failed release submission.
    pub fn held(&self) -> usize {
        self.returning.len() + self.quarantined.len() + usize::from(self.shown.is_some())
    }

    /// Whether a failed release left quarantined pictures that may still be owned for sampling.
    pub fn has_quarantined(&self) -> bool {
        !self.quarantined.is_empty()
    }

    /// Shows `picture`: flushes the draws of the picture shown so far, samples `picture` on the next
    /// slot and queues the release of the one it replaces (combined in `swap`), then drops released
    /// pictures whose fence has finished in place. If `picture` cannot be sampled it comes back
    /// unshown with the error; a failed release quarantines the replaced picture (never returning
    /// it through `collect`) and poisons further `show()`/`finish()` calls.
    pub fn show(&mut self, gpu: &mut impl SampleGpu, picture: P) -> Result<(), (P, String)> {
        if let Some(error) = &self.quarantine_error {
            return Err((picture, error.clone()));
        }
        if let Err(error) = gpu.flush() {
            return Err((picture, error));
        }
        let slot = self.next;
        // Fresh slots and those already collected have no outstanding GPU work.
        if let Some(index) = self.returning.iter().position(|&(_, held)| held == slot) {
            if let Err(error) = gpu.wait(slot) {
                return Err((picture, error));
            }
            // Retire this use before reusing the slot, even if the swap fails.
            self.returning.swap_remove(index);
        }
        if let Some((old, old_slot)) = self.shown.take() {
            match gpu.swap(slot, old_slot) {
                Ok(()) => self.returning.push((old, old_slot)),
                Err(error) => {
                    self.quarantined.push(old);
                    self.quarantine_error.get_or_insert_with(|| error.clone());
                    return Err((picture, error));
                }
            }
        } else if let Err(error) = gpu.acquire(slot) {
            return Err((picture, error));
        }
        self.shown = Some((picture, slot));
        self.next = (slot + 1) % self.slots;
        self.collect(&*gpu);
        Ok(())
    }

    /// Ends the stream: releases the shown picture behind the last draws, then waits for every
    /// picture to come back and drops them in place. Always returns `Err` if any prior release
    /// failed and left pictures quarantined.
    pub fn finish(&mut self, gpu: &mut impl SampleGpu) -> Result<(), String> {
        if let Some((old, old_slot)) = self.shown.take() {
            match gpu.flush().and_then(|()| gpu.release(old_slot)) {
                Ok(()) => self.returning.push((old, old_slot)),
                Err(error) => {
                    self.quarantined.push(old);
                    self.quarantine_error.get_or_insert_with(|| error.clone());
                    return Err(error);
                }
            }
        }
        for &(_, slot) in &self.returning {
            gpu.wait(slot)?;
        }
        self.returning.clear();
        if let Some(error) = &self.quarantine_error {
            return Err(error.clone());
        }
        Ok(())
    }

    /// Drops released pictures whose fence has finished in place without allocating.
    fn collect(&mut self, gpu: &impl SampleGpu) {
        self.returning
            .retain_mut(|&mut (_, slot)| !gpu.finished(slot));
    }
}

/// Swapping a sampled frame with itself (e.g. duplicate `AVVkFrame` reference): release the old
/// slot FIRST (transitioning to `GENERAL` / `EXTERNAL` and signaling its semaphore/fence), then
/// acquire the incoming slot so the image ends in `SHADER_READ_ONLY_OPTIMAL` on the graphics queue.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn swap_same_frame(
    gpu: &mut impl SampleGpu,
    acquire_slot: usize,
    release_slot: usize,
) -> Result<(), String> {
    gpu.release(release_slot)?;
    gpu.acquire(acquire_slot)
}

/// The aspects a Vulkan-video picture's plane views are made with: `PLANE_0` and `PLANE_1` of
/// the one multi-planar image, or `COLOR` of each of the two single-plane images.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn plane_view_aspects(separate: bool) -> [vk::ImageAspectFlags; 2] {
    if separate {
        [vk::ImageAspectFlags::COLOR; 2]
    } else {
        [vk::ImageAspectFlags::PLANE_0, vk::ImageAspectFlags::PLANE_1]
    }
}

/// The aspects a combined VA-API import's plane views are made with: `PLANE_0` and `PLANE_1`
/// for a two-plane multi-planar image (`NV12`/`P010`), or `COLOR` for a one-plane image.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn import_plane_view_aspects(plane_count: u32) -> [vk::ImageAspectFlags; 2] {
    plane_view_aspects(plane_count != 2)
}

/// How many images a Vulkan-video picture is made of: one multi-planar image, or one per plane.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn vk_video_sources(separate: bool) -> usize {
    if separate { 2 } else { 1 }
}

/// Whether an image its owner field calls `owner` may be sampled on the renderer's queue
/// (`family`) in place: shared with every family, or already the renderer's. Any other owner
/// needs an ownership transfer the sampled acquire does not queue, so the picture is copied
/// instead (the copy refuses it visibly, as before).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn vk_video_family_sampleable(owner: u32, family: u32) -> bool {
    owner == vk::QUEUE_FAMILY_IGNORED || owner == family
}

/// Whether a native Vulkan Video picture (a `native_decode::vk_decode::OutputLease`: one
/// two-plane output image, 8-bit or 10-bit, 4:2:0 or 4:4:4) may be sampled in place by a
/// presenter whose own plane images are `planes_width` x `planes_height` of
/// `ten_bit`/`chroma444` shape — the presenter-side checks of
/// `Planes::sample_vk_image`, pure so the matrix is testable without a GPU. The
/// whole-picture format must be exactly the two-plane format of the planes' depth
/// and chroma (`picture_format`, the same constants the FFmpeg Vulkan path produces
/// and copies: `G8_B8R8_2PLANE_420_UNORM` /
/// `G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16`, or the 4:4:4 pair
/// `G8_B8R8_2PLANE_444_UNORM` / `G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16`, viewed
/// by the probe and the wrap through `plane_format` as `R8`/`R8G8` or
/// `R16`/`R16G16` — plane 1 at full resolution for 4:4:4, which `plane_size`
/// already yields from the planes' `chroma444`). Packed/interleaved 4:4:4
/// formats are never the two-plane constants, so they refuse here by
/// construction. `Err` says why not; the caller fails the picture visibly
/// (there is no copy fallback for a native picture). The queue family is not
/// a condition: the sampled acquire queues the ownership transfer when the
/// decode family differs from the presenter's (`native_vk_barrier_families`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn native_vk_sampleable(
    format: vk::Format,
    width: u32,
    height: u32,
    planes_width: u32,
    planes_height: u32,
    ten_bit: bool,
    chroma444: bool,
) -> Result<(), &'static str> {
    if format != picture_format(ten_bit, chroma444) {
        Err(match (ten_bit, chroma444) {
            (true, true) => "the native Vulkan picture is not the 10-bit 4:4:4 two-plane image",
            (true, false) => "the native Vulkan picture is not the 10-bit 4:2:0 two-plane image",
            (false, true) => "the native Vulkan picture is not the 8-bit 4:4:4 two-plane image",
            (false, false) => "the native Vulkan picture is not the 8-bit 4:2:0 two-plane image",
        })
    } else if (width, height) != (planes_width, planes_height) {
        Err("the native Vulkan picture is not the size of the presenter's planes")
    } else {
        Ok(())
    }
}

/// The queue-family pairs of a native Vulkan picture's sampled acquire and release:
/// `[acquire_src, acquire_dst, release_src, release_dst]`.
///
/// Native Vulkan Video output images are created `SharingMode::CONCURRENT` over
/// `[decode_family, copy_family, ...graphics_families]` whenever those families differ
/// (`vk_decode::output_sharing_families`), and `SharingMode::EXCLUSIVE` when every
/// consumer shares `decode_family`. Under `SharingMode::CONCURRENT` (or when both ends
/// are on one family), Vulkan forbids internal queue-family ownership transfers
/// (`VUID-VkImageMemoryBarrier2-image-04071`), so both barriers use
/// `VK_QUEUE_FAMILY_IGNORED`. Only an `EXCLUSIVE` image on a distinct family would
/// specify explicit `[decode, presenter]` / `[presenter, decode]` ownership transfer
/// pairs (and the presenter requires `native_vk_family_sampleable` before sampling so
/// a one-sided QFOT is never submitted).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn native_vk_barrier_families(
    sharing_mode: vk::SharingMode,
    decode_family: u32,
    presenter_family: u32,
) -> [u32; 4] {
    if sharing_mode == vk::SharingMode::CONCURRENT || decode_family == presenter_family {
        [vk::QUEUE_FAMILY_IGNORED; 4]
    } else {
        [
            decode_family,
            presenter_family,
            presenter_family,
            decode_family,
        ]
    }
}

/// Whether a native Vulkan Video output image (`decode_family`, `sharing_mode`, and
/// whether `presenter_family` is in its concurrent queue-family list) may be sampled
/// in place on `presenter_family` without an unmatched one-sided QFOT.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn native_vk_family_sampleable(
    decode_family: u32,
    presenter_family: u32,
    sharing_mode: vk::SharingMode,
    shared_with_presenter: bool,
) -> bool {
    decode_family == presenter_family
        || (sharing_mode == vk::SharingMode::CONCURRENT && shared_with_presenter)
}

/// The barrier recorded on the graphics/presenter queue to transition a native Vulkan
/// Video output image from `VIDEO_DECODE_DST_KHR` to `SHADER_READ_ONLY_OPTIMAL` for
/// fragment-shader sampling, paired with a timeline-semaphore wait at
/// `FRAGMENT_SHADER`.
///
/// Never specifies `VIDEO_DECODE_KHR` / `VIDEO_DECODE_WRITE_KHR` on the graphics queue
/// (`VUID-vkCmdPipelineBarrier2-srcStageMask-03849` /
/// `VUID-VkImageMemoryBarrier2-srcStageMask-03851`):
/// - For a QFOT acquire (`acquire[0] != acquire[1]`): `src_stage_mask = NONE`,
///   `src_access_mask = NONE` (`VUID-VkImageMemoryBarrier2-srcQueueFamilyIndex-03937`).
/// - For `CONCURRENT` or same-family (`acquire[0] == acquire[1]`):
///   `src_stage_mask = FRAGMENT_SHADER`, `src_access_mask = NONE`, chaining execution
///   with the submission's `FRAGMENT_SHADER` timeline-semaphore wait (whose signal/wait
///   pair already makes `VIDEO_DECODE_WRITE_KHR` available and visible).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn native_sampled_acquire_barrier(
    image: vk::Image,
    acquire: [u32; 2],
) -> vk::ImageMemoryBarrier2<'static> {
    let qfot = acquire[0] != acquire[1];
    let src_stage = if qfot {
        vk::PipelineStageFlags2::NONE
    } else {
        vk::PipelineStageFlags2::FRAGMENT_SHADER
    };
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(src_stage)
        .src_access_mask(vk::AccessFlags2::NONE)
        .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
        .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
        .old_layout(vk::ImageLayout::VIDEO_DECODE_DST_KHR)
        .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        .src_queue_family_index(acquire[0])
        .dst_queue_family_index(acquire[1])
        .image(image)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        })
}

/// The barrier recorded on the graphics/presenter queue to return a sampled native
/// Vulkan Video output image back to `VIDEO_DECODE_DST_KHR` behind the fragment draws
/// that read it. Uses `dst_stage_mask = NONE`, `dst_access_mask = NONE` (never naming
/// `VIDEO_DECODE_KHR` on the graphics queue) and relies on the slot's release fence
/// wait before `OutputLease` drops to synchronize reuse with the decode queue.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn native_sampled_release_barrier(
    image: vk::Image,
    release: [u32; 2],
) -> vk::ImageMemoryBarrier2<'static> {
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
        .src_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
        .dst_stage_mask(vk::PipelineStageFlags2::NONE)
        .dst_access_mask(vk::AccessFlags2::NONE)
        .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        .new_layout(vk::ImageLayout::VIDEO_DECODE_DST_KHR)
        .src_queue_family_index(release[0])
        .dst_queue_family_index(release[1])
        .image(image)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        })
}

/// Whether a cached VA-API import with `lent` active `Lent` frames can safely be mutated by
/// `ready_for_reuse` and lent again without aliasing a frame still held by the presenter/pacer.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn can_reuse_cached_import(lent: usize) -> bool {
    lent == 0
}

/// Whether `Planes::sampling.wrapped` must evict its cached SDL textures/imports because the
/// incoming import belongs to a new VA-API surface pool generation.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn should_evict_pool(current: Option<u64>, incoming: u64) -> bool {
    current.is_some_and(|prev| prev != incoming)
}

/// Which of the three mutually-exclusive sampling state machines is about to show a picture.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SamplingMode {
    Vaapi,
    FfmpegVulkan,
    NativeVulkan,
}

/// Whether switching to `target` finds an active held picture in *either* of the other two
/// sampling state machines so `end_sampling()` releases it before proceeding.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn other_sampling_held(
    target: SamplingMode,
    vaapi_held: usize,
    vk_held: usize,
    native_held: usize,
) -> bool {
    match target {
        SamplingMode::Vaapi => vk_held > 0 || native_held > 0,
        SamplingMode::FfmpegVulkan => vaapi_held > 0 || native_held > 0,
        SamplingMode::NativeVulkan => vaapi_held > 0 || vk_held > 0,
    }
}

/// Surfaces/images whose pictures are wrapped as SDL textures at most, per cache; a stream's
/// pool has a few dozen at the most.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) const WRAPPED_LIMIT: usize = 64;

/// Whether the native Vulkan texture cache must evict its entries because the incoming picture
/// belongs to a new decode session: entries of a dead session hold their slots (image, memory,
/// semaphore) alive, so without eviction each successive session's images accumulate past
/// `WRAPPED_LIMIT` and sampling then fails for the rest of the stream. Pure, like
/// `should_evict_pool`, so the decision is testable without SDL or a GPU.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn should_evict_native_generation(current: Option<u64>, incoming: u64) -> bool {
    current.is_some_and(|prev| prev != incoming)
}

/// Whether a cached native entry stamped with `entry_generation` belongs to another session
/// than the incoming picture's `incoming_generation` and may be evicted once no sampled picture
/// uses it (the caller ends sampling first, exactly as the VA-API eviction does).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn native_entry_stale(entry_generation: u64, incoming_generation: u64) -> bool {
    entry_generation != incoming_generation
}

/// The image keys of `entries` (image key, session generation) belonging to a session other
/// than `incoming_generation`: the entries `Planes::evict_native_wrapped` releases. Pure so the
/// selection is testable without SDL textures or a GPU.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn native_eviction_keys(
    entries: impl Iterator<Item = (usize, u64)>,
    incoming_generation: u64,
) -> Vec<usize> {
    entries
        .filter(|&(_, generation)| native_entry_stale(generation, incoming_generation))
        .map(|(key, _)| key)
        .collect()
}

/// Whether a wrapped-texture cache holding `entries` entries may take one more under `limit`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn native_cache_has_room(entries: usize, limit: usize) -> bool {
    entries < limit
}

/// What a sampled draw does to its plane pass when wrapped textures were evicted: the pass's
/// cached render states (keyed by the destroyed textures' pointers, which SDL may recycle for
/// the new textures) must be cleared before the draw, and a failed draw invalidates the pass
/// (back to copies) when the frame was evicted, sampled, or replaced a sampled frame. Returns
/// `(clear_states_before_draw, invalidate_if_draw_fails)`. Pure, so both presenter routes (the
/// VA-API draw in `stream::present::planes`, the native draw in `stream::present::upload`)
/// share one decision and it is testable without SDL or a GPU.
pub fn sampled_pass_actions(evicted: bool, had_sampled: bool, sampled_hit: bool) -> (bool, bool) {
    (evicted, evicted || had_sampled || sampled_hit)
}

/// Output images a native session of `dpb_slots` DPB slots leases over its life: the DPB ring
/// plus the session's output/display ring (`slots + 2`). With the session-side DPB cap of 60
/// that is 62 output images, inside the presenter's `WRAPPED_LIMIT` of 64 for one session —
/// the cache only stays bounded across sessions because a generation change evicts the dead
/// session's entries (`should_evict_native_generation`). Test-only arithmetic: the presenter
/// itself never needs the count, only the cap it checks entries against.
#[cfg(test)]
pub(super) fn native_output_count(dpb_slots: usize) -> usize {
    dpb_slots + 2
}

/// Builds the combined acquire (`incoming_image`) and release (`old_image`) barrier pair for
/// `NativeQueue::swap`, keeping each barrier scoped to its picture's queue-family transition.
pub(super) fn native_swap_barriers(
    incoming_image: vk::Image,
    incoming_families: [u32; 4],
    old_image: vk::Image,
    old_families: [u32; 4],
) -> [vk::ImageMemoryBarrier2<'static>; 2] {
    [
        native_sampled_acquire_barrier(incoming_image, [incoming_families[0], incoming_families[1]]),
        native_sampled_release_barrier(old_image, [old_families[2], old_families[3]]),
    ]
}

#[cfg(test)]
mod acquire_tests {
    use ash::vk::Handle as _;

    use super::*;

    /// A fresh DMA-BUF import starts in `GENERAL` (the canonical external DRM PRIME layout, never
    /// `UNDEFINED` whose transition permits discarding populated external memory per Vulkan-Docs#2652)
    /// and is acquired directly from its external/foreign queue family on first use.
    #[test]
    fn an_import_is_acquired_from_its_external_general_layout() {
        let families = |acquired: (vk::ImageLayout, u32, u32)| (acquired.0.as_raw(), acquired.1, acquired.2);
        assert_eq!(
            fresh_import_layout().as_raw(),
            vk::ImageLayout::GENERAL.as_raw(),
            "fresh external DMA-BUF import starts in GENERAL, never UNDEFINED"
        );
        for external in [vk::QUEUE_FAMILY_EXTERNAL, vk::QUEUE_FAMILY_FOREIGN_EXT] {
            assert_eq!(
                families(acquire(external, fresh_import_layout(), 3)),
                (vk::ImageLayout::GENERAL.as_raw(), external, 3),
                "external import acquired directly from GENERAL and its external/foreign queue family"
            );
            assert_eq!(after_copy(external).1, external);
            let rel = release(vk::Image::from_raw(0x10), 3, external);
            assert_eq!(rel.src_queue_family_index, 3);
            assert_eq!(rel.dst_queue_family_index, external);
            assert_eq!(rel.new_layout.as_raw(), vk::ImageLayout::GENERAL.as_raw());
        }
        assert_eq!(
            families(acquire(vk::QUEUE_FAMILY_IGNORED, vk::ImageLayout::UNDEFINED, 3)),
            (vk::ImageLayout::UNDEFINED.as_raw(), vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED),
            "shared image: layout as stored, no ownership transfer"
        );
    }

    /// An acquire synchronises at `ALL_COMMANDS` whatever access the picture carries: a
    /// mapped VA-API import's access is empty (VA-API wrote it outside Vulkan), and the
    /// narrow reading stage it used to take then (`COPY`/`FRAGMENT_SHADER`) is where its
    /// picture went black on ANV, while `ALL_COMMANDS` — the diagnostic copy's and
    /// FFmpeg's filter barriers' stage — reads it bit-perfect.
    #[test]
    fn an_acquire_always_synchronises_at_all_commands() {
        let all = vk::PipelineStageFlags2::ALL_COMMANDS.as_raw();
        assert_eq!(acquire_stage(vk::AccessFlags2::empty()).as_raw(), all, "a mapped import: no Vulkan access");
        assert_eq!(
            acquire_stage(vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR).as_raw(),
            all,
            "a decode image: its decode access changes nothing"
        );
    }

    #[test]
    fn other_sampling_held_checks_both_other_modes_on_every_transition() {
        assert!(!other_sampling_held(SamplingMode::Vaapi, 2, 0, 0));
        assert!(other_sampling_held(SamplingMode::Vaapi, 0, 1, 0));
        assert!(other_sampling_held(SamplingMode::Vaapi, 0, 0, 1));

        assert!(!other_sampling_held(SamplingMode::FfmpegVulkan, 0, 2, 0));
        assert!(other_sampling_held(SamplingMode::FfmpegVulkan, 1, 0, 0));
        assert!(other_sampling_held(SamplingMode::FfmpegVulkan, 0, 0, 1));

        assert!(!other_sampling_held(SamplingMode::NativeVulkan, 0, 0, 2));
        assert!(other_sampling_held(SamplingMode::NativeVulkan, 1, 0, 0));
        assert!(other_sampling_held(SamplingMode::NativeVulkan, 0, 1, 0));
    }

    #[test]
    fn sampled_releases_picture_immediately_when_finished_without_wait_wraparound() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Debug)]
        struct Token(Arc<AtomicUsize>);
        impl Drop for Token {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        struct FenceGpu {
            finished_slots: [bool; 3],
        }
        impl SampleGpu for FenceGpu {
            fn flush(&mut self) -> Result<(), String> {
                Ok(())
            }
            fn wait(&mut self, slot: usize) -> Result<(), String> {
                self.finished_slots[slot] = true;
                Ok(())
            }
            fn finished(&self, slot: usize) -> bool {
                self.finished_slots[slot]
            }
            fn acquire(&mut self, _slot: usize) -> Result<(), String> {
                Ok(())
            }
            fn release(&mut self, slot: usize) -> Result<(), String> {
                self.finished_slots[slot] = false;
                Ok(())
            }
        }

        let dropped_0 = Arc::new(AtomicUsize::new(0));
        let mut gpu = FenceGpu {
            finished_slots: [true, true, true],
        };
        let mut sampled = Sampled::new(3);
        sampled
            .show(&mut gpu, Arc::new(Token(dropped_0.clone())))
            .unwrap();
        // Frame 1 replaces frame 0 on slot 0 (which hasn't finished releasing yet).
        sampled
            .show(&mut gpu, Arc::new(Token(Arc::new(AtomicUsize::new(0)))))
            .unwrap();
        assert_eq!(dropped_0.load(Ordering::Relaxed), 0);
        // Mark slot 0's release finished before slot 0 wraps around: showing on slot 2
        // runs collect(), dropping frame 0 immediately without waiting for slot 0's wrap.
        gpu.finished_slots[0] = true;
        sampled
            .show(&mut gpu, Arc::new(Token(Arc::new(AtomicUsize::new(0)))))
            .unwrap();
        assert_eq!(dropped_0.load(Ordering::Relaxed), 1);
        sampled.finish(&mut gpu).unwrap();
        assert_eq!(sampled.held(), 0);
    }
}
