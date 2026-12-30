//! VA-API pictures sampled where VA-API wrote them, instead of copied into the presenter's planes
//! (`Planes::copy`): the presenter wraps the kept import's one combined image as the two plane
//! SDL textures (its `PLANE_0`/`PLANE_1` views, exactly as a native decode picture is wrapped), hands the
//! picture to the renderer with one barrier before its draws and back to VA-API with one after
//! them, and holds it between (`Sampled`). It follows how PyroWave's planes are sampled in place.
//! A surface the driver does not sample (`ImportRef::sampled`), or anything else this does not
//! take, is copied as before, picture by picture.
//!
//! Vulkan-video pictures are sampled the same way where the decode image lets the presenter view
//! its planes directly (`Planes::sample_vulkan_video`): a per-image probe creates the two plane
//! views once (`PLANE_0`/`PLANE_1` of the one multi-planar image, or `COLOR` of each single-plane
//! image; `R8`/`R8G8`, or `R16`/`R16G16` for 10-bit, the formats the copy path writes). Only when
//! both views can be made — the image was created mutable and sampled-capable, which FFmpeg's
//! frames context does not promise (see `device::frames_context`) — are its images wrapped as the
//! plane textures, the picture handed over behind its timeline semaphore and given back behind
//! the draws with the layout and semaphore value the copy leaves. Any failure is remembered for
//! that image and the picture is copied as before; this never fails the stream.
//!
//! The wrapped textures belong to the presenter (`Planes`), which holds the import they wrap:
//! the import's own drop runs on FFmpeg's thread, whenever the last picture of its surface goes.

use std::collections::HashMap;
use std::sync::Arc;

use smallvec::SmallVec;

use crate::native_decode::vk_decode::{OutputLease, PictureSlot};

use super::device::plane_format;
use super::imports::{ImportRef, import_of};
use super::sample_state::{
    SamplingMode, WRAPPED_LIMIT, acquire_stage, import_plane_view_aspects,
    is_external_queue_family, native_cache_has_room, native_eviction_keys,
    native_sampled_acquire_barrier, native_sampled_release_barrier, native_vk_barrier_families,
    native_vk_family_sampleable, native_vk_sampleable, other_sampling_held, plane_view_aspects,
    should_evict_native_generation, vk_video_family_sampleable, vk_video_sources,
};
use super::*;

type FrameLock = unsafe extern "C" fn(*mut AVHWFramesContext, *mut VkFrame);

/// An import's one combined image as the two plane SDL textures of the renderer's device
/// (both wrapping the same image handle, as `NativeWrapped`'s textures do).
struct Wrapped {
    /// Held so the images outlive the textures (the import is dropped by its last holder).
    _import: ImportRef,
    textures: [*mut SDL_GPUTexture; 2],
}

/// Keep the allocation pool alive under its SDL views. Holding an AVFrame here
/// instead prevents FFmpeg from reusing that picture for the entire cache lifetime.
struct VkPool {
    frames: super::finish::FramesRef,
    lock: FrameLock,
    unlock: FrameLock,
}

/// A native Vulkan Video picture's one output image as the presenter's two plane textures,
/// made on first use. The entry also holds the picture slot behind its lease (declared
/// after `textures`, and dropped only after the textures wrapping it have been released
/// — the textures are raw SDL pointers, so every teardown orders the explicit releases):
/// while the entry is cached, the slot keeps the output image, its memory and its
/// semaphore alive, so the image handle keying the cache cannot be destroyed and
/// recycled under the SDL textures still wrapping it — not even when the session dies.
/// Holding the *slot* (not the lease) is what keeps this from starving the session's
/// output pool: pool return stays driven by the picture lease's own drop, while the
/// slot allocation lives until cache, pool and lease are all gone. The sampled slot
/// state (`NativeQueue`) holds the picture lease until the release fence finishes.
/// `generation` stamps the session that decoded the picture: when a new session's
/// picture arrives, the dead session's entries are evicted (textures released, GPU
/// idle waited, slots dropped — `evict_native_wrapped`), so their images cannot
/// accumulate past `WRAPPED_LIMIT` or pin recycled handles across sessions.
struct NativeWrapped {
    textures: [*mut SDL_GPUTexture; 2],
    /// Non-optional by construction: `wrap_native` refuses a lease without a slot handle
    /// before making any texture, so an entry without this keep-alive cannot exist. Held
    /// unread (like `Wrapped::_import`): its drop, once the textures are released and the
    /// GPU idle, is what finally destroys the image.
    _slot: Arc<PictureSlot>,
    generation: u64,
}

/// The primitives of a native Vulkan picture the sampler needs — everything
/// `sample_vulkan_video` reads out of an FFmpeg `VkFrame`, supplied directly by the
/// decode session's lease instead: the image, its timeline semaphore and value (the
/// decode submit's signal), the decode queue family, and the image's sharing mode.
#[derive(Clone, Copy)]
struct NativePicture {
    image: vk::Image,
    semaphore: vk::Semaphore,
    value: u64,
    queue_family: u32,
    sharing_mode: vk::SharingMode,
}

/// One of the queue's turns: the barriers that acquire a picture, those that release one (with the
/// fence that tells when its release is done) and the picture metadata the slot's turn is about.
struct Slot {
    acquire: vk::CommandBuffer,
    release: vk::CommandBuffer,
    fence: vk::Fence,
    frame: *mut VkFrame,
    /// Metadata of the native Vulkan picture this slot sampled (`NativeQueue` only). The
    /// `Arc<OutputLease>` itself is owned solely by `Sampled<Arc<OutputLease>>` so `collect()`
    /// and `finish()` return the pool slot as soon as the release fence finishes.
    native_picture: Option<NativePicture>,
}

/// Bound repeated evictions for a pool larger than the texture cache.
const MAX_VK_EVICTIONS: u32 = 2;
const fn should_evict_vk_wrapped(entries: usize, limit: usize, evictions: u32) -> bool {
    entries >= limit && evictions < MAX_VK_EVICTIONS
}

/// What `Planes` keeps to sample pictures in place.
pub(super) struct Sampling {
    switched_on: bool,
    slots: Vec<Slot>,
    state: Sampled<HeldFrame>,
    wrapped: HashMap<usize, Wrapped>,
    /// Pool generation ID of the entries currently in `wrapped`; a new pool evicts old entries.
    pool_id: Option<u64>,
    /// True after `evict_wrapped` released old textures so `PlanesPass` clears `sampled_states`.
    wrapped_evicted: bool,
    renderer: *mut SDL_Renderer,
    /// The frames context and frame locks of the last picture shown, for releasing it at the end.
    locks: Option<(*mut AVHWFramesContext, FrameLock, FrameLock)>,
    /// Sampling failed on the device: pictures are copied from now on.
    off: bool,
    said_sample: bool,
    said_copy: bool,
    /// Vulkan-video pictures sampled where the decoder wrote them (`sample_vulkan_video`): their
    /// own slots and state, so a VA-API picture's release is never queued for one of them.
    vk_slots: Vec<Slot>,
    vk_state: Sampled<HeldFrame>,
    /// Only the in-flight pictures in `vk_state` hold individual frame references.
    vk_pool: Option<VkPool>,
    /// Vulkan-video images by their (first, second) handles: their plane textures and the probe
    /// whether the pair can be viewed directly at all (cached, so a picture whose images refuse
    /// is probed once, not per picture).
    vk_wrapped: HashMap<[vk::Image; 2], [*mut SDL_GPUTexture; 2]>,
    vk_probe: HashMap<[vk::Image; 2], bool>,
    /// Cache overflows within this pool. A new pool starts with a fresh allowance.
    vk_evictions: u32,
    /// Sampling a Vulkan-video picture failed on the device: such pictures are copied from now on.
    vk_off: bool,
    said_vk_sample: bool,
    said_vk_copy: bool,
    /// Native Vulkan Video pictures sampled where the session wrote them
    /// (`sample_vk_image`): their own slots and state, holding each picture's
    /// `OutputLease` until its release fence has finished.
    native_slots: Vec<Slot>,
    native_state: Sampled<Arc<OutputLease>>,
    /// Native output images by handle: the plane textures wrapping them, made once. The
    /// handle alone is a safe key only because each entry holds its picture's slot:
    /// the leased image stays alive (never destroyed) for exactly as long as its
    /// textures are cached, so no later session can alias this entry with a different
    /// image that happens to reuse the handle value. (The slot may re-enter the
    /// session's pool and be decoded into again once its picture lease drops — the
    /// textures then wrap the newer picture in the same image, as the FFmpeg path's
    /// per-surface textures do.) Entries of a dead session are evicted when a picture
    /// of a new generation arrives (`native_generation`, `evict_native_wrapped`).
    native_wrapped: HashMap<usize, NativeWrapped>,
    /// Session generation of the entries currently in `native_wrapped`; a new session
    /// generation evicts the dead session's entries (`evict_native_wrapped`).
    native_generation: Option<u64>,
    /// Sampling a native Vulkan picture failed on the device (or was refused): native
    /// pictures fail visibly from now on (there is no copy fallback for them).
    native_off: bool,
    said_native_sample: bool,
    said_native_copy: bool,
}

impl Sampling {
    pub(super) fn new() -> Self {
        Self {
            switched_on: sample_switched_on(std::env::var_os(SAMPLE_ENVIRONMENT).as_deref()),
            slots: Vec::new(),
            state: Sampled::new(SLOTS),
            wrapped: HashMap::new(),
            pool_id: None,
            wrapped_evicted: false,
            renderer: ptr::null_mut(),
            locks: None,
            off: false,
            said_sample: false,
            said_copy: false,
            vk_slots: Vec::new(),
            vk_state: Sampled::new(SLOTS),
            vk_pool: None,
            vk_wrapped: HashMap::new(),
            vk_probe: HashMap::new(),
            vk_evictions: 0,
            vk_off: false,
            said_vk_sample: false,
            said_vk_copy: false,
            native_slots: Vec::new(),
            native_state: Sampled::new(SLOTS),
            native_wrapped: HashMap::new(),
            native_generation: None,
            native_off: false,
            said_native_sample: false,
            said_native_copy: false,
        }
    }
}

/// The barrier that hands `image` of a kept import to the renderer for sampling.
fn sampled_acquire(
    source: &FrameNow,
    index: usize,
    family: u32,
) -> vk::ImageMemoryBarrier2<'static> {
    let (old_layout, from, to) = acquire(source.queue_family[index], source.layout[index], family);
    let src_stage = acquire_stage(source.access[index]);
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(src_stage)
        .src_access_mask(source.access[index])
        .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
        .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
        .old_layout(old_layout)
        .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        .src_queue_family_index(from)
        .dst_queue_family_index(to)
        .image(source.img[index])
        .subresource_range(color_range())
}

/// The barrier that gives a sampled `image` back to VA-API (`external_family`), behind the draws
/// that read it.
fn sampled_release(
    image: vk::Image,
    family: u32,
    external_family: u32,
) -> vk::ImageMemoryBarrier2<'static> {
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
        .src_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
        .dst_stage_mask(vk::PipelineStageFlags2::NONE)
        .dst_access_mask(vk::AccessFlags2::NONE)
        .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        .new_layout(vk::ImageLayout::GENERAL)
        .src_queue_family_index(family)
        .dst_queue_family_index(external_family)
        .image(image)
        .subresource_range(color_range())
}

fn color_range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    }
}

/// The renderer's queue as `Sampled` uses it.
struct Queue<'a> {
    device: &'a ash::Device,
    queue: vk::Queue,
    family: u32,
    lock: *mut SDL_Mutex,
    renderer: *mut SDL_Renderer,
    slots: &'a mut Vec<Slot>,
    /// The picture about to be shown, for `acquire`.
    incoming: *mut VkFrame,
    frames: *mut AVHWFramesContext,
    lock_frame: FrameLock,
    unlock_frame: FrameLock,
}

/// The semaphore waits, signals and fence of one barrier submission (`submit_barriers`).
/// Each slice carries its own lifetime, tied to its elements' (`SemaphoreSubmitInfo<'a>`
/// cannot elide in a struct field): `waits` and `signals` are independent caller arrays
/// (one is often the empty slice), and both borrows are only read synchronously inside
/// the `queue_submit2` call, outliving it from the caller's stack frame.
struct BarrierSubmit<'w, 's> {
    waits: &'w [vk::SemaphoreSubmitInfo<'w>],
    signals: &'s [vk::SemaphoreSubmitInfo<'s>],
    fence: vk::Fence,
}

/// Records `barriers` in `commands` and submits it on `queue` under `lock`, waiting and
/// signaling `submit`'s semaphores and `submit.fence` (the empty submission that keeps an
/// unsubmitted `fence` signalled, as `Queue::submit` did).
///
/// # Safety
/// `device`, `queue`, `commands` and `submit.fence` must belong to one live Vulkan device,
/// `commands` owned by this submission, and the semaphores valid timeline semaphores of
/// the device.
unsafe fn submit_barriers(
    device: &ash::Device,
    queue: vk::Queue,
    lock: *mut SDL_Mutex,
    commands: vk::CommandBuffer,
    barriers: &[vk::ImageMemoryBarrier2],
    submit: BarrierSubmit<'_, '_>,
) -> Result<(), String> {
    let BarrierSubmit {
        waits,
        signals,
        fence,
    } = submit;
    // SAFETY: Caller guarantees `commands`, `barriers`, `waits`, `signals`, and `fence` belong to `device`.
    unsafe {
        device
            .reset_command_buffer(commands, vk::CommandBufferResetFlags::empty())
            .map_err(|e| format!("a barrier's command buffer cannot be reset ({e})"))?;
        device
            .begin_command_buffer(
                commands,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(|e| format!("a barrier cannot be recorded ({e})"))?;
        device.cmd_pipeline_barrier2(
            commands,
            &vk::DependencyInfo::default().image_memory_barriers(barriers),
        );
        device
            .end_command_buffer(commands)
            .map_err(|e| format!("a barrier cannot be recorded ({e})"))?;
        let buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(commands)];
        let submit = vk::SubmitInfo2::default()
            .wait_semaphore_infos(waits)
            .command_buffer_infos(&buffers)
            .signal_semaphore_infos(signals);
        if fence != vk::Fence::null() {
            device
                .reset_fences(&[fence])
                .map_err(|e| format!("a fence cannot be reset ({e})"))?;
        }
        SDL_LockMutex(lock);
        let submitted = device.queue_submit2(queue, &[submit], fence);
        SDL_UnlockMutex(lock);
        if let Err(e) = submitted {
            if fence != vk::Fence::null() {
                // Never submitted: the fence would stay unsignalled and its slot's wait time out.
                SDL_LockMutex(lock);
                let _ = device.queue_submit2(queue, &[], fence);
                SDL_UnlockMutex(lock);
            }
            return Err(format!("a barrier cannot be submitted ({e})"));
        }
        Ok(())
    }
}

impl Queue<'_> {
    unsafe fn submit(
        &self,
        commands: vk::CommandBuffer,
        barriers: &[vk::ImageMemoryBarrier2],
        waits: &[vk::SemaphoreSubmitInfo],
        signals: &[vk::SemaphoreSubmitInfo],
        fence: vk::Fence,
    ) -> Result<(), String> {
        // SAFETY: Caller guarantees `commands`, `barriers`, `waits`, `signals`, and `fence` belong to `self.device`.
        unsafe {
            submit_barriers(
                self.device,
                self.queue,
                self.lock,
                commands,
                barriers,
                BarrierSubmit {
                    waits,
                    signals,
                    fence,
                },
            )
        }
    }
}

impl SampleGpu for Queue<'_> {
    fn flush(&mut self) -> Result<(), String> {
        // SAFETY: The presenter's live renderer, on its thread.
        if unsafe { SDL_FlushRenderer(self.renderer) } {
            Ok(())
        } else {
            Err(format!(
                "the renderer cannot flush: {}",
                crate::sdl::error()
            ))
        }
    }

    fn wait(&mut self, slot: usize) -> Result<(), String> {
        // SAFETY: A fence of this device.
        match unsafe {
            self.device.wait_for_fences(
                &[self.slots[slot].fence],
                true,
                COPY_WAIT.as_nanos() as u64,
            )
        } {
            Ok(()) => Ok(()),
            Err(vk::Result::TIMEOUT) => Err(format!(
                "an earlier picture's release did not finish within {COPY_WAIT:?}: the Vulkan device may be hung or lost"
            )),
            Err(e) => Err(format!(
                "waiting for an earlier picture's release failed ({e})"
            )),
        }
    }

    fn finished(&self, slot: usize) -> bool {
        // SAFETY: A fence of this device.
        unsafe { self.device.get_fence_status(self.slots[slot].fence) == Ok(true) }
    }

    fn acquire(&mut self, slot: usize) -> Result<(), String> {
        // SAFETY: `incoming` is the live frame of a picture the presenter holds; its lock is FFmpeg's.
        unsafe {
            (self.lock_frame)(self.frames, self.incoming);
            let source = &frame_now(self.incoming);
            // One barrier and semaphore for a combined import's one image (slot 0), as for a
            // multiplanar Vulkan-video picture; two only for a split per-plane frame.
            let sources = vk_video_sources(source.img[1] != vk::Image::null());
            let barriers: SmallVec<[_; 4]> = (0..sources)
                .map(|index| sampled_acquire(source, index, self.family))
                .collect();
            // Presenter trace (test builds): the bound source image and the acquire
            // barrier the sampled draw actually submits — against the import's stored
            // state its diagnostic copy reads, so the NUC log can tell a sampler bound
            // to a different image (or claiming a different layout) from one reading
            // the same image the same way and still getting black.
            #[cfg(test)]
            for barrier in &barriers {
                eprintln!(
                    "nightjar-diag: presenter sampled acquire barrier: image {:#x} old_layout={} new_layout={} src_stage={:#x} dst_stage={:#x} src_access={:#x} dst_access={:#x} src_qf={} dst_qf={} aspect={:#x}",
                    barrier.image.as_raw(),
                    barrier.old_layout.as_raw(),
                    barrier.new_layout.as_raw(),
                    barrier.src_stage_mask.as_raw(),
                    barrier.dst_stage_mask.as_raw(),
                    barrier.src_access_mask.as_raw(),
                    barrier.dst_access_mask.as_raw(),
                    barrier.src_queue_family_index,
                    barrier.dst_queue_family_index,
                    barrier.subresource_range.aspect_mask.as_raw(),
                );
            }
            let waits: SmallVec<[_; 2]> = (0..sources)
                .map(|index| {
                    // `sampled_acquire` uses `src_stage_mask = ALL_COMMANDS` for the external QFOT
                    // barrier, so the wait scope must cover `ALL_COMMANDS` (matching the release signal).
                    vk::SemaphoreSubmitInfo::default()
                        .semaphore(source.sem[index])
                        .value(source.sem_value[index])
                        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                })
                .collect();
            let result = self.submit(
                self.slots[slot].acquire,
                &barriers,
                &waits,
                &[],
                vk::Fence::null(),
            );
            (self.unlock_frame)(self.frames, self.incoming);
            if result.is_ok() {
                self.slots[slot].frame = self.incoming;
            }
            result
        }
    }

    fn release(&mut self, slot: usize) -> Result<(), String> {
        let frame = self.slots[slot].frame;
        if frame.is_null() {
            return Err("the picture to release was never acquired".into());
        }
        // SAFETY: The frame of a picture the presenter still holds; its lock is FFmpeg's.
        unsafe {
            (self.lock_frame)(self.frames, frame);
            let mut source = frame_fields(frame);
            let sources = vk_video_sources(source.img[1] != vk::Image::null());
            let ext_families: SmallVec<[_; 2]> = (0..sources)
                .map(|index| {
                    let qf = source.queue_family[index];
                    if is_external_queue_family(qf) {
                        qf
                    } else {
                        vk::QUEUE_FAMILY_EXTERNAL
                    }
                })
                .collect();
            let barriers: SmallVec<[_; 4]> = (0..sources)
                .map(|index| sampled_release(source.img[index], self.family, ext_families[index]))
                .collect();
            let signals: SmallVec<[_; 2]> = (0..sources)
                .map(|index| {
                    // `sampled_release` uses `dst_stage_mask = NONE` for the QFOT/layout release;
                    // signal at `ALL_COMMANDS` so the release transition finishes before VA-API unblocks.
                    vk::SemaphoreSubmitInfo::default()
                        .semaphore(source.sem[index])
                        .value(source.sem_value[index] + 1)
                        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                })
                .collect();
            let result = self.submit(
                self.slots[slot].release,
                &barriers,
                &[],
                &signals,
                self.slots[slot].fence,
            );
            if result.is_ok() {
                for (index, &ext_qf) in ext_families.iter().enumerate() {
                    source.sem_value[index] += 1;
                    source.layout[index] = vk::ImageLayout::GENERAL;
                    source.queue_family[index] = ext_qf;
                    source.access.set(index, vk::AccessFlags::empty());
                }
            }
            (self.unlock_frame)(self.frames, frame);
            self.slots[slot].frame = ptr::null_mut();
            result
        }
    }

    fn swap(&mut self, acquire_slot: usize, release_slot: usize) -> Result<(), String> {
        let old_frame = self.slots[release_slot].frame;
        if old_frame.is_null() {
            return Err("the picture to release was never acquired".into());
        }
        if old_frame == self.incoming {
            return swap_same_frame(self, acquire_slot, release_slot);
        }
        // SAFETY: Both `incoming` and `old_frame` are live frames held by the presenter; lock in
        // pointer order to avoid any AB-BA inversion.
        unsafe {
            let (first, second) = if (old_frame as usize) < (self.incoming as usize) {
                (old_frame, self.incoming)
            } else {
                (self.incoming, old_frame)
            };
            (self.lock_frame)(self.frames, first);
            (self.lock_frame)(self.frames, second);
            let incoming = frame_now(self.incoming);
            let mut old = frame_fields(old_frame);
            // Each picture's own image count: one barrier per image (a combined import's
            // one image covered whole, as `COLOR` covers every plane), never two barriers
            // on the same image.
            let incoming_sources = vk_video_sources(incoming.img[1] != vk::Image::null());
            let old_sources = vk_video_sources(old.img[1] != vk::Image::null());
            let old_ext_families: SmallVec<[_; 2]> = (0..old_sources)
                .map(|index| {
                    let qf = old.queue_family[index];
                    if is_external_queue_family(qf) {
                        qf
                    } else {
                        vk::QUEUE_FAMILY_EXTERNAL
                    }
                })
                .collect();
            let barriers: SmallVec<[_; 4]> = (0..incoming_sources)
                .map(|index| sampled_acquire(&incoming, index, self.family))
                .chain((0..old_sources).map(|index| {
                    sampled_release(old.img[index], self.family, old_ext_families[index])
                }))
                .collect();
            let waits: SmallVec<[_; 2]> = (0..incoming_sources)
                .map(|index| {
                    // `sampled_acquire` uses `src_stage_mask = ALL_COMMANDS` for the external QFOT
                    // barrier, so the wait scope must cover `ALL_COMMANDS`.
                    vk::SemaphoreSubmitInfo::default()
                        .semaphore(incoming.sem[index])
                        .value(incoming.sem_value[index])
                        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                })
                .collect();
            let signals: SmallVec<[_; 2]> = (0..old_sources)
                .map(|index| {
                    // `sampled_release` uses `dst_stage_mask = NONE` for the QFOT/layout release;
                    // signal at `ALL_COMMANDS` so the release transition finishes before VA-API unblocks.
                    vk::SemaphoreSubmitInfo::default()
                        .semaphore(old.sem[index])
                        .value(old.sem_value[index] + 1)
                        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                })
                .collect();
            let result = self.submit(
                self.slots[release_slot].release,
                &barriers,
                &waits,
                &signals,
                self.slots[release_slot].fence,
            );
            if result.is_ok() {
                for (index, &ext_qf) in old_ext_families.iter().enumerate() {
                    old.sem_value[index] += 1;
                    old.layout[index] = vk::ImageLayout::GENERAL;
                    old.queue_family[index] = ext_qf;
                    old.access.set(index, vk::AccessFlags::empty());
                }
                self.slots[acquire_slot].frame = self.incoming;
            }
            (self.unlock_frame)(self.frames, second);
            (self.unlock_frame)(self.frames, first);
            self.slots[release_slot].frame = ptr::null_mut();
            result
        }
    }
}

/// The barrier that hands one image of a Vulkan-video picture to the renderer for sampling: the
/// copy's acquire (`Planes::copy`'s `before`, to `TRANSFER_SRC_OPTIMAL`) with the presentation
/// destination instead, over the whole image — the `COLOR` range covers every plane of the one
/// multi-planar image, as it does for the copy.
fn vk_sampled_acquire(
    source: &FrameNow,
    index: usize,
    family: u32,
) -> vk::ImageMemoryBarrier2<'static> {
    let (old_layout, from, to) = acquire(source.queue_family[index], source.layout[index], family);
    let src_stage = acquire_stage(source.access[index]);
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(src_stage)
        .src_access_mask(source.access[index])
        .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
        .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
        .old_layout(old_layout)
        .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        .src_queue_family_index(from)
        .dst_queue_family_index(to)
        .image(source.img[index])
        .subresource_range(color_range())
}

/// The barrier that gives a sampled Vulkan-video `image` back to the decoder, behind the draws
/// that read it, in the layout `Planes::copy` leaves its sources in (`TRANSFER_SRC_OPTIMAL`), so
/// the decoder's next wait on the image's semaphore sees the picture exactly as after a copy.
/// The image stays with its owner (shared, or the renderer's family — `vk_video_family_sampleable`
/// refused every other), so no ownership moves.
fn vk_sampled_release(image: vk::Image) -> vk::ImageMemoryBarrier2<'static> {
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
        .src_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
        .dst_stage_mask(vk::PipelineStageFlags2::NONE)
        .dst_access_mask(vk::AccessFlags2::NONE)
        .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(color_range())
}

/// The renderer's queue as a sampled Vulkan-video picture uses it (`VkQueue` mirrors `Queue`:
/// the same flush, slot waits and fences; the acquire above and a release that stays inside
/// Vulkan instead of going back to VA-API).
struct VkQueue<'a> {
    device: &'a ash::Device,
    queue: vk::Queue,
    family: u32,
    lock: *mut SDL_Mutex,
    renderer: *mut SDL_Renderer,
    slots: &'a mut Vec<Slot>,
    /// The picture about to be shown, for `acquire`.
    incoming: *mut VkFrame,
    frames: *mut AVHWFramesContext,
    lock_frame: FrameLock,
    unlock_frame: FrameLock,
}

impl SampleGpu for VkQueue<'_> {
    fn flush(&mut self) -> Result<(), String> {
        // SAFETY: The presenter's live renderer, on its thread.
        if unsafe { SDL_FlushRenderer(self.renderer) } {
            Ok(())
        } else {
            Err(format!(
                "the renderer cannot flush: {}",
                crate::sdl::error()
            ))
        }
    }

    fn wait(&mut self, slot: usize) -> Result<(), String> {
        // SAFETY: A fence of this device.
        match unsafe {
            self.device.wait_for_fences(
                &[self.slots[slot].fence],
                true,
                COPY_WAIT.as_nanos() as u64,
            )
        } {
            Ok(()) => Ok(()),
            Err(vk::Result::TIMEOUT) => Err(format!(
                "an earlier picture's release did not finish within {COPY_WAIT:?}: the Vulkan device may be hung or lost"
            )),
            Err(e) => Err(format!(
                "waiting for an earlier picture's release failed ({e})"
            )),
        }
    }

    fn finished(&self, slot: usize) -> bool {
        // SAFETY: A fence of this device.
        unsafe { self.device.get_fence_status(self.slots[slot].fence) == Ok(true) }
    }

    fn acquire(&mut self, slot: usize) -> Result<(), String> {
        // SAFETY: `incoming` is the live frame of a picture the presenter holds; its lock is FFmpeg's.
        unsafe {
            (self.lock_frame)(self.frames, self.incoming);
            let source = frame_now(self.incoming);
            let sources = vk_video_sources(source.img[1] != vk::Image::null());
            let barriers: SmallVec<[_; 4]> = (0..sources)
                .map(|index| vk_sampled_acquire(&source, index, self.family))
                .collect();
            let waits: SmallVec<[_; 2]> = (0..sources)
                .map(|index| {
                    // `sampled_acquire` uses `src_stage_mask = ALL_COMMANDS` for the external QFOT
                    // barrier, so the wait scope must cover `ALL_COMMANDS` (matching the release signal).
                    vk::SemaphoreSubmitInfo::default()
                        .semaphore(source.sem[index])
                        .value(source.sem_value[index])
                        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                })
                .collect();
            // No signal: the release signals one higher, as the copy does, and the decoder's
            // next use waits on that value.
            let result = submit_barriers(
                self.device,
                self.queue,
                self.lock,
                self.slots[slot].acquire,
                &barriers,
                BarrierSubmit {
                    waits: &waits,
                    signals: &[],
                    fence: vk::Fence::null(),
                },
            );
            (self.unlock_frame)(self.frames, self.incoming);
            if result.is_ok() {
                self.slots[slot].frame = self.incoming;
            }
            result
        }
    }

    fn release(&mut self, slot: usize) -> Result<(), String> {
        let frame = self.slots[slot].frame;
        if frame.is_null() {
            return Err("the picture to release was never acquired".into());
        }
        // SAFETY: The frame of a picture the presenter still holds; its lock is FFmpeg's.
        unsafe {
            (self.lock_frame)(self.frames, frame);
            let now = frame_now(frame);
            let sources = vk_video_sources(now.img[1] != vk::Image::null());
            let mut source = frame_fields(frame);
            let barriers: SmallVec<[_; 4]> = (0..sources)
                .map(|index| vk_sampled_release(now.img[index]))
                .collect();
            let signals: SmallVec<[_; 2]> = (0..sources)
                .map(|index| {
                    // `vk_sampled_release` uses `dst_stage_mask = NONE`; signal at `ALL_COMMANDS`
                    // so the layout release finishes before the decoder unblocks.
                    vk::SemaphoreSubmitInfo::default()
                        .semaphore(now.sem[index])
                        .value(now.sem_value[index] + 1)
                        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                })
                .collect();
            let result = submit_barriers(
                self.device,
                self.queue,
                self.lock,
                self.slots[slot].release,
                &barriers,
                BarrierSubmit {
                    waits: &[],
                    signals: &signals,
                    fence: self.slots[slot].fence,
                },
            );
            if result.is_ok() {
                for index in 0..sources {
                    source.sem_value[index] += 1;
                    source.layout[index] = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
                    source.access.set(index, vk::AccessFlags::empty());
                }
            }
            (self.unlock_frame)(self.frames, frame);
            self.slots[slot].frame = ptr::null_mut();
            result
        }
    }

    fn swap(&mut self, acquire_slot: usize, release_slot: usize) -> Result<(), String> {
        let old_frame = self.slots[release_slot].frame;
        if old_frame.is_null() {
            return Err("the picture to release was never acquired".into());
        }
        if old_frame == self.incoming {
            return swap_same_frame(self, acquire_slot, release_slot);
        }
        // SAFETY: Both `incoming` and `old_frame` are live frames held by the presenter;
        // lock in pointer order to avoid any AB-BA inversion.
        unsafe {
            let (first, second) = if (old_frame as usize) < (self.incoming as usize) {
                (old_frame, self.incoming)
            } else {
                (self.incoming, old_frame)
            };
            (self.lock_frame)(self.frames, first);
            (self.lock_frame)(self.frames, second);
            let incoming = frame_now(self.incoming);
            let mut old = frame_fields(old_frame);
            let old_snapshot = frame_now(old_frame);
            let incoming_sources = vk_video_sources(incoming.img[1] != vk::Image::null());
            let old_sources = vk_video_sources(old_snapshot.img[1] != vk::Image::null());
            let barriers = vk_swap_barriers(&incoming, self.family, &old_snapshot);
            let waits: SmallVec<[_; 2]> = (0..incoming_sources)
                .map(|index| incoming_acquire_wait(incoming.sem[index], incoming.sem_value[index]))
                .collect();
            let signals: SmallVec<[_; 2]> = (0..old_sources)
                .map(|index| {
                    vk::SemaphoreSubmitInfo::default()
                        .semaphore(old_snapshot.sem[index])
                        .value(old_snapshot.sem_value[index] + 1)
                        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                })
                .collect();
            let result = submit_barriers(
                self.device,
                self.queue,
                self.lock,
                self.slots[release_slot].release,
                &barriers,
                BarrierSubmit {
                    waits: &waits,
                    signals: &signals,
                    fence: self.slots[release_slot].fence,
                },
            );
            if result.is_ok() {
                for index in 0..old_sources {
                    old.sem_value[index] += 1;
                    old.layout[index] = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
                    old.access.set(index, vk::AccessFlags::empty());
                }
                self.slots[acquire_slot].frame = self.incoming;
            }
            (self.unlock_frame)(self.frames, second);
            (self.unlock_frame)(self.frames, first);
            self.slots[release_slot].frame = ptr::null_mut();
            result
        }
    }
}

/// Builds the combined acquire (`incoming`) + release (`old`) barrier slice for `VkQueue::swap`.
fn vk_swap_barriers(
    incoming: &FrameNow,
    family: u32,
    old: &FrameNow,
) -> SmallVec<[vk::ImageMemoryBarrier2<'static>; 4]> {
    let incoming_sources = vk_video_sources(incoming.img[1] != vk::Image::null());
    let old_sources = vk_video_sources(old.img[1] != vk::Image::null());
    (0..incoming_sources)
        .map(|index| vk_sampled_acquire(incoming, index, family))
        .chain((0..old_sources).map(|index| vk_sampled_release(old.img[index])))
        .collect()
}

/// The barrier that hands a native Vulkan picture's output image to the renderer for
/// sampling (`VIDEO_DECODE_DST_KHR` -> `SHADER_READ_ONLY_OPTIMAL`). Delegates to
/// [`native_sampled_acquire_barrier`] so the exact stage, access and queue-family masks
/// are shared with unit tests and never place `VIDEO_DECODE_KHR` on the graphics queue.
fn native_sampled_acquire(
    picture: NativePicture,
    acquire: [u32; 2],
) -> vk::ImageMemoryBarrier2<'static> {
    native_sampled_acquire_barrier(picture.image, acquire)
}

/// The barrier that gives a sampled native output image back to its decode session,
/// behind the draws that read it, in the layout the next decode into it expects
/// (`VIDEO_DECODE_DST_KHR`). No semaphore is signalled: the session owns its timeline
/// semaphore and signals it once per decode; the slot fence plus the lease count are
/// what gate the image's reuse instead.
fn native_sampled_release(
    picture: NativePicture,
    release: [u32; 2],
) -> vk::ImageMemoryBarrier2<'static> {
    native_sampled_release_barrier(picture.image, release)
}

/// The renderer's queue as a sampled native Vulkan picture uses it (`NativeQueue` mirrors
/// `VkQueue`: the same flush, slot waits and fences, with the acquire and release above
/// in place of the FFmpeg frame's; `Sampled<Arc<OutputLease>>` owns the lease lifetime).
struct NativeQueue<'a> {
    device: &'a ash::Device,
    queue: vk::Queue,
    family: u32,
    lock: *mut SDL_Mutex,
    renderer: *mut SDL_Renderer,
    slots: &'a mut Vec<Slot>,
    /// The picture about to be shown, for `acquire`; `None` when only releasing.
    incoming: Option<NativePicture>,
}

impl SampleGpu for NativeQueue<'_> {
    fn flush(&mut self) -> Result<(), String> {
        // SAFETY: The presenter's live renderer, on its thread.
        if unsafe { SDL_FlushRenderer(self.renderer) } {
            Ok(())
        } else {
            Err(format!(
                "the renderer cannot flush: {}",
                crate::sdl::error()
            ))
        }
    }

    fn wait(&mut self, slot: usize) -> Result<(), String> {
        // SAFETY: A fence of this device.
        match unsafe {
            self.device.wait_for_fences(
                &[self.slots[slot].fence],
                true,
                COPY_WAIT.as_nanos() as u64,
            )
        } {
            Ok(()) => Ok(()),
            Err(vk::Result::TIMEOUT) => Err(format!(
                "an earlier picture's release did not finish within {COPY_WAIT:?}: the Vulkan device may be hung or lost"
            )),
            Err(e) => Err(format!(
                "waiting for an earlier picture's release failed ({e})"
            )),
        }
    }

    fn finished(&self, slot: usize) -> bool {
        // SAFETY: A fence of this device.
        unsafe { self.device.get_fence_status(self.slots[slot].fence) == Ok(true) }
    }

    fn acquire(&mut self, slot: usize) -> Result<(), String> {
        let Some(incoming) = self.incoming else {
            return Err("the native picture to acquire was not given".into());
        };
        let families =
            native_vk_barrier_families(incoming.sharing_mode, incoming.queue_family, self.family);
        let barrier = native_sampled_acquire(incoming, [families[0], families[1]]);
        let waits = [vk::SemaphoreSubmitInfo::default()
            .semaphore(incoming.semaphore)
            .value(incoming.value)
            .stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)];
        // SAFETY: `incoming` is the live leased picture of a session on this device;
        // `Sampled<Arc<OutputLease>>` holds its `OutputLease` across both shown and release.
        let result = unsafe {
            submit_barriers(
                self.device,
                self.queue,
                self.lock,
                self.slots[slot].acquire,
                &[barrier],
                BarrierSubmit {
                    waits: &waits,
                    signals: &[],
                    fence: vk::Fence::null(),
                },
            )
        };
        if result.is_ok() {
            self.slots[slot].native_picture = Some(incoming);
        }
        result
    }

    fn release(&mut self, slot: usize) -> Result<(), String> {
        let Some(picture) = self.slots[slot].native_picture else {
            return Err("the picture to release was never acquired".into());
        };
        let families =
            native_vk_barrier_families(picture.sharing_mode, picture.queue_family, self.family);
        let barrier = native_sampled_release(picture, [families[2], families[3]]);
        // SAFETY: `Sampled<Arc<OutputLease>>` keeps the picture's `OutputLease` alive until its
        // release fence finishes (`collect` or `finish`).
        unsafe {
            submit_barriers(
                self.device,
                self.queue,
                self.lock,
                self.slots[slot].release,
                &[barrier],
                BarrierSubmit {
                    waits: &[],
                    signals: &[],
                    fence: self.slots[slot].fence,
                },
            )?;
        }
        self.slots[slot].native_picture = None;
        Ok(())
    }

    fn swap(&mut self, acquire_slot: usize, release_slot: usize) -> Result<(), String> {
        let Some(incoming) = self.incoming else {
            return Err("the native picture to acquire was not given".into());
        };
        let Some(old) = self.slots[release_slot].native_picture else {
            return Err("the picture to release was never acquired".into());
        };
        if old.image == incoming.image {
            return swap_same_frame(self, acquire_slot, release_slot);
        }
        let acq_families =
            native_vk_barrier_families(incoming.sharing_mode, incoming.queue_family, self.family);
        let rel_families =
            native_vk_barrier_families(old.sharing_mode, old.queue_family, self.family);
        let barriers = sample_state::native_swap_barriers(
            incoming.image,
            acq_families,
            old.image,
            rel_families,
        );
        let waits = [vk::SemaphoreSubmitInfo::default()
            .semaphore(incoming.semaphore)
            .value(incoming.value)
            .stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)];
        // SAFETY: Both `incoming` and `old` are live leased pictures whose `OutputLease`s stay
        // alive inside `Sampled<Arc<OutputLease>>` until `wait(release_slot)` finishes.
        let result = unsafe {
            submit_barriers(
                self.device,
                self.queue,
                self.lock,
                self.slots[release_slot].release,
                &barriers,
                BarrierSubmit {
                    waits: &waits,
                    signals: &[],
                    fence: self.slots[release_slot].fence,
                },
            )
        };
        if result.is_ok() {
            self.slots[release_slot].native_picture = None;
            self.slots[acquire_slot].native_picture = Some(incoming);
        }
        result
    }
}

impl Planes {
    /// Hands a picture the decoder wrote (`frame`) to the renderer for sampling in place, and
    /// returns the textures of its two images for the plane shader, or `None` when it is to be
    /// copied (`copy`), say why once: sampling is off, the picture is no kept VA-API import, the
    /// driver does not sample its format and modifier, or its size is not the planes'. A
    /// Vulkan-video picture with no VA-API import is sampled by `sample_vulkan_video` where its
    /// decode images can be viewed directly, and copied otherwise. The picture is held until the
    /// next one is shown; the renderer's draws so far are flushed first, then the shown picture
    /// is released to its decoder behind them (`Sampled::show`).
    ///
    /// # Safety
    /// `frame` must be a live Vulkan AVFrame made with `device_context` on this device, and
    /// `renderer` the live renderer of the planes' device, on its thread. Non-mapped
    /// pictures must come from the context's own pool (Vulkan decode or
    /// `CudaMap`'s `av_hwframe_get_buffer`). VA-API imports use `mapped_frames`.
    pub unsafe fn sample(
        &mut self,
        renderer: *mut SDL_Renderer,
        frame: *const AVFrame,
    ) -> Result<Option<[*mut SDL_GPUTexture; 2]>, String> {
        // SAFETY: Caller guarantees `frame` is a live Vulkan AVFrame and `renderer` is the live renderer on its thread.
        unsafe {
            if self.interleaved {
                return Ok(None);
            }
            let frames_ref = (*frame).hw_frames_ctx;
            let source = (*frame).data[0].cast::<VkFrame>();
            if frames_ref.is_null() || source.is_null() {
                return Ok(None);
            }
            let frames = (*frames_ref).data.cast::<AVHWFramesContext>();
            // A decoder restart or switch to mapped VA-API can replace the
            // pool without changing the presenter's dimensions or format.
            if self
                .sampling
                .as_ref()
                .and_then(|s| s.vk_pool.as_ref())
                .is_some_and(|pool| pool.frames.context() != frames)
            {
                self.retire_vk_pool()?;
            }
            let sampling = self.sampling.get_or_insert_with(Sampling::new);
            if sampling.off {
                return Ok(None);
            }
            let mapped = mapped_frames(&*frames);
            let import = if mapped { import_of(frame) } else { None };
            let eligibility = Eligibility {
                switched_on: sampling.switched_on,
                sampleable: import.as_ref().is_some_and(ImportRef::sampled),
                spare_surface: true,
                stable_copy: false,
            };
            let why = match route(eligibility) {
                Route::Copy(_) if import.is_none() && sampling.switched_on => {
                    Route::Copy("the picture is not a kept VA-API import")
                }
                route => route,
            };
            // The VA-API route, as before. A 4:4:4 picture is never a sampled VA-API import
            // (those planes are the interleaved ones above); its Vulkan-video pictures still are
            // sampled below.
            let vaapi = matches!(why, Route::Sample) && import.is_some() && !self.chroma444;
            if !vaapi {
                // A Vulkan-video picture (no VA-API import of it) sampled where the decoder
                // wrote it, when its images can be viewed directly; mapped pictures stay with
                // the copy that releases them to VA-API.
                if !mapped
                    && let Some(textures) =
                        self.sample_vulkan_video(renderer, frame, frames, source)?
                {
                    return Ok(Some(textures));
                }
                let sampling = self.sampling.as_mut().expect("made above");
                if !sampling.said_copy {
                    sampling.said_copy = true;
                    note(&describe_route(why));
                }
                return Ok(None);
            }
            let import = import.expect("the VA-API route has its import");
            if import.size() != (self.width, self.height)
                || sw_format(frame) != picture_sw_format(self.ten_bit, false)
            {
                return Ok(None);
            }
            let vulkan_frames = &*(*frames).hwctx.cast::<FramesContext>();
            let (Some(lock_frame), Some(unlock_frame)) =
                (vulkan_frames.lock_frame, vulkan_frames.unlock_frame)
            else {
                return Ok(None);
            };
            if self
                .sampling
                .as_ref()
                .is_some_and(|s| should_evict_pool(s.pool_id, import.pool_id()))
                && !self.evict_wrapped(import.pool_id())
            {
                return Ok(None);
            }
            if let Some(sampling) = self.sampling.as_mut()
                && sampling.pool_id.is_none()
            {
                sampling.pool_id = Some(import.pool_id());
            }
            let Some(textures) = self.wrap(&import) else {
                return Ok(None);
            };
            let held = av_frame_clone(frame);
            if held.is_null() {
                return Ok(None);
            }
            let held = HeldFrame(held);
            // Any sampled Vulkan-video or native-Vulkan picture shown so far goes back first;
            // the swap below would otherwise release only the VA-API one.
            if self.sampling.as_ref().is_some_and(|s| {
                other_sampling_held(
                    SamplingMode::Vaapi,
                    s.state.held(),
                    s.vk_state.held(),
                    s.native_state.held(),
                )
            }) && !self.end_sampling()
            {
                return Err(
                    "earlier sampled pictures could not be released before switching to VA-API"
                        .into(),
                );
            }
            let Planes {
                device,
                queue,
                family,
                lock,
                sampling,
                pool,
                ..
            } = self;
            let sampling = sampling.as_mut().expect("made above");
            if sampling.slots.is_empty()
                && let Err(error) = Self::make_slots(device, *pool, &mut sampling.slots)
            {
                note(&format!("VA-API pictures are copied: {error}"));
                sampling.off = true;
                return Ok(None);
            }
            sampling.renderer = renderer;
            sampling.locks = Some((frames, lock_frame, unlock_frame));
            let mut gpu = Queue {
                device,
                queue: *queue,
                family: *family,
                lock: *lock,
                renderer,
                slots: &mut sampling.slots,
                incoming: source,
                frames,
                lock_frame,
                unlock_frame,
            };
            match sampling.state.show(&mut gpu, held) {
                Ok(()) => {
                    if !sampling.said_sample {
                        sampling.said_sample = true;
                        note(&describe_route(Route::Sample));
                    }
                    Ok(Some(textures))
                }
                Err((_, error)) => {
                    // A device that fails here is not sampled on again. If the failure quarantined
                    // an unreleased picture (e.g. a failed swap/release), abort this frame with
                    // `Err` rather than falling through to `Planes::copy`, which could alias an
                    // image still owned for sampling.
                    let quarantined = sampling.state.has_quarantined();
                    sampling.off = true;
                    if quarantined {
                        note(&format!(
                            "VA-API sampling release failed ({error}); aborting frame rather than copying an unreleased surface"
                        ));
                        return Err(format!("VA-API sampling release failed: {error}"));
                    }
                    note(&format!(
                        "VA-API pictures are copied from now on: sampling failed ({error})"
                    ));
                    Ok(None)
                }
            }
        }
    }

    /// Hands the Vulkan-video picture `frame` to the renderer for sampling where the decoder
    /// wrote it, and returns the textures of its two planes, or `None` when it is to be copied
    /// (`copy`), say why once. Unlike a mapped VA-API picture there is no kept import to wrap:
    /// the decode images themselves are wrapped, after a probe has made both plane views of them
    /// once (cached per image pair, success or failure). The picture is held until the next one
    /// is shown; its acquires wait on its timeline semaphores at the fragment stage and its
    /// release signals them one higher, leaving the layout the copy leaves (`VkQueue`).
    ///
    /// # Safety
    /// As `sample`: `frame` is a live Vulkan-video AVFrame on this device, `frames` its frames
    /// context and `source` its `AVVkFrame`, `renderer` live on its thread.
    unsafe fn sample_vulkan_video(
        &mut self,
        renderer: *mut SDL_Renderer,
        frame: *const AVFrame,
        frames: *mut AVHWFramesContext,
        source: *mut VkFrame,
    ) -> Result<Option<[*mut SDL_GPUTexture; 2]>, String> {
        // SAFETY: Caller guarantees `frame`, `frames` and `source` agree, are live, and `renderer` is live on its thread.
        unsafe {
            let Some(sampling) = self.sampling.as_mut() else {
                return Ok(None);
            };
            if !sampling.switched_on || sampling.vk_off {
                return Ok(None);
            }
            if (*frames).pool.is_null() {
                return Ok(None);
            }
            if sw_format(frame) != picture_sw_format(self.ten_bit, self.chroma444) {
                return Ok(None);
            }
            if u32::try_from((*frame).width).ok() != Some(self.width)
                || u32::try_from((*frame).height).ok() != Some(self.height)
            {
                return Ok(None);
            }
            let now = frame_now(source);
            let separate = now.img[1] != vk::Image::null();
            let sources = vk_video_sources(separate);
            if now.img[0] == vk::Image::null()
                || (0..sources).any(|index| now.sem[index] == vk::Semaphore::null())
                || (0..sources)
                    .any(|index| !vk_video_family_sampleable(now.queue_family[index], self.family))
            {
                return Ok(None);
            }
            let vulkan_frames = &*(*frames).hwctx.cast::<FramesContext>();
            if !vulkan_frames.usage.contains(vk::ImageUsageFlags::SAMPLED)
                || (!separate
                    && !vulkan_frames
                        .img_flags
                        .contains(vk::ImageCreateFlags::MUTABLE_FORMAT))
            {
                return Ok(None);
            }
            let (Some(lock_frame), Some(unlock_frame)) =
                (vulkan_frames.lock_frame, vulkan_frames.unlock_frame)
            else {
                return Ok(None);
            };
            if sampling.vk_pool.is_none() {
                let Some(pool) = super::finish::FramesRef::retain((*frame).hw_frames_ctx) else {
                    return Ok(None);
                };
                sampling.vk_pool = Some(VkPool {
                    frames: pool,
                    lock: lock_frame,
                    unlock: unlock_frame,
                });
            }
            let images = [now.img[0], now.img[1]];
            let textures = match sampling.vk_wrapped.get(&images).copied() {
                Some(textures) => Some(textures),
                None if !self.probe_vk_video(images, separate) => return Ok(None),
                None => self.wrap_vk_video(images, separate),
            };
            let Some(textures) = textures else {
                let sampling = self.sampling.as_mut().expect("sampling active");
                if sampling.vk_off {
                    return Err("cannot retire Vulkan video textures".into());
                }
                sampling.vk_off = true;
                self.retire_vk_pool()?;
                return Ok(None);
            };
            let held = av_frame_clone(frame);
            if held.is_null() {
                return Ok(None);
            }
            let held = HeldFrame(held);
            // Any sampled VA-API or native-Vulkan picture shown so far goes back first.
            if self.sampling.as_ref().is_some_and(|s| {
                other_sampling_held(
                    SamplingMode::FfmpegVulkan,
                    s.state.held(),
                    s.vk_state.held(),
                    s.native_state.held(),
                )
            }) && !self.end_sampling()
            {
                return Err(
                    "earlier sampled pictures could not be released before switching to Vulkan video"
                        .into(),
                );
            }
            let Planes {
                device,
                queue,
                family,
                lock,
                sampling,
                pool,
                ..
            } = self;
            let sampling = sampling.as_mut().expect("made above");
            if sampling.vk_slots.is_empty()
                && let Err(error) = Self::make_slots(device, *pool, &mut sampling.vk_slots)
            {
                note(&format!("Vulkan-video pictures are copied: {error}"));
                sampling.vk_off = true;
                self.retire_vk_pool()?;
                return Ok(None);
            }
            sampling.renderer = renderer;
            let mut gpu = VkQueue {
                device,
                queue: *queue,
                family: *family,
                lock: *lock,
                renderer,
                slots: &mut sampling.vk_slots,
                incoming: source,
                frames,
                lock_frame,
                unlock_frame,
            };
            match sampling.vk_state.show(&mut gpu, held) {
                Ok(()) => {
                    if !sampling.said_vk_sample {
                        sampling.said_vk_sample = true;
                        note("Vulkan-video pictures are sampled in place on the renderer's device");
                    }
                    Ok(Some(textures))
                }
                Err((_, error)) => {
                    let quarantined = sampling.vk_state.has_quarantined();
                    sampling.vk_off = true;
                    if quarantined {
                        note(&format!(
                            "Vulkan-video sampling release failed ({error}); aborting frame rather than copying an unreleased picture"
                        ));
                        return Err(format!("Vulkan-video sampling release failed: {error}"));
                    }
                    note(&format!(
                        "Vulkan-video pictures are copied from now on: sampling failed ({error})"
                    ));
                    self.retire_vk_pool()?;
                    Ok(None)
                }
            }
        }
    }

    /// Hands a native Vulkan Video picture (a decode session's leased output image,
    /// `width` x `height` coded) to the renderer for sampling where the session wrote it,
    /// and returns the textures of its two planes. The primitives entry for sessions
    /// that decode on this device without FFmpeg: everything `sample_vulkan_video`
    /// reads from an `AVVkFrame` (images, semaphore, value, queue family, layout) is
    /// supplied by the lease instead, with the layout fixed by the decode submit that
    /// left the image in `VIDEO_DECODE_DST_KHR`. Unlike the FFmpeg entry there is no
    /// copy fallback — a native picture on another device, of another shape, or on a
    /// device that fails sampling is an `Err` the presenter fails visibly on. The
    /// picture's lease is held in its sampled slot until its release fence has finished
    /// (`NativeQueue`), so the session cannot decode into the image under the presenter.
    ///
    /// # Safety
    /// `lease` must be a live lease of a session on this device, `width`/`height` its
    /// coded extent, and `renderer` the live renderer of the planes' device, on its thread.
    pub unsafe fn sample_vk_image(
        &mut self,
        renderer: *mut SDL_Renderer,
        lease: &Arc<OutputLease>,
        width: u32,
        height: u32,
    ) -> Result<[*mut SDL_GPUTexture; 2], String> {
        // SAFETY: Caller guarantees `lease` is a live native picture on this device and
        // `renderer` is the live renderer on its thread.
        unsafe {
            if self.interleaved {
                return Err(
                    "native Vulkan pictures need the two-plane presenter, not the interleaved 4:4:4 planes"
                        .into(),
                );
            }
            let sampling = self.sampling.get_or_insert_with(Sampling::new);
            if sampling.native_off {
                return Err(
                    "native Vulkan video sampling failed on this device; falling back to FFmpeg"
                        .into(),
                );
            }
            if !sampling.switched_on {
                return Err(format!(
                    "in-place sampling is off ({SAMPLE_ENVIRONMENT}=0); a native Vulkan picture cannot be copied instead"
                ));
            }
            native_vk_sampleable(
                lease.format(),
                width,
                height,
                self.width,
                self.height,
                self.ten_bit,
                self.chroma444,
            )
            .map_err(|why| why.to_owned())?;
            if lease.device() != self.device.handle() {
                return Err(
                    "the native Vulkan picture is on a different Vulkan device than the renderer's; sampling it would be invalid"
                        .into(),
                );
            }
            if lease.image() == vk::Image::null() || lease.semaphore() == vk::Semaphore::null() {
                return Err("the native Vulkan picture has no image or semaphore".into());
            }
            if !native_vk_family_sampleable(
                lease.queue_family(),
                self.family,
                lease.sharing_mode(),
                lease.shared_with(self.family),
            ) {
                return Err(format!(
                    "the native Vulkan picture (decode family {}, sharing mode {}) is not shared with the renderer's queue family {}; refusing an unmatched ownership transfer",
                    lease.queue_family(),
                    lease.sharing_mode().as_raw(),
                    self.family
                ));
            }
            // A new session's picture: the dead session's wrapped textures (and the
            // slots keeping their images alive) go first, before the probe below keys
            // the incoming image — eviction is what lets the dead images' handles be
            // recycled without aliasing a cached texture or probe answer. Exactly as
            // the VA-API path evicts a retired pool before wrapping (`evict_wrapped`).
            if self.sampling.as_ref().is_some_and(|s| {
                should_evict_native_generation(s.native_generation, lease.generation())
            }) && !self.evict_native_wrapped(lease.generation())
            {
                return Err(
                    "an earlier native session's wrapped pictures could not be retired; falling back to FFmpeg"
                        .into(),
                );
            }
            let sampling = self.sampling.as_mut().expect("sampling active");
            let key = lease.image().as_raw() as usize;
            let textures = if let Some(wrapped) = sampling.native_wrapped.get(&key) {
                wrapped.textures
            } else {
                // A failed probe is cached too. Stamp its generation before probing
                // so a new session cannot inherit an answer for a recycled handle.
                sampling.native_generation = Some(lease.generation());
                if !self.probe_vk_video([lease.image(), vk::Image::null()], false) {
                    return Err(
                        "a native Vulkan decode picture's planes cannot be viewed directly (its image was not created mutable and sampled); falling back to FFmpeg"
                            .into(),
                    );
                }
                let Some(textures) = self.wrap_native(lease) else {
                    return Err(
                        "a native Vulkan decode picture cannot be wrapped as textures; falling back to FFmpeg"
                            .into(),
                    );
                };
                textures
            };
            // Any sampled VA-API or FFmpeg Vulkan-video picture shown so far goes back first.
            if self.sampling.as_ref().is_some_and(|s| {
                other_sampling_held(
                    SamplingMode::NativeVulkan,
                    s.state.held(),
                    s.vk_state.held(),
                    s.native_state.held(),
                )
            }) && !self.end_sampling()
            {
                return Err("an earlier sampled picture could not be given back".into());
            }
            let Planes {
                device,
                queue,
                family,
                lock,
                sampling,
                pool,
                ..
            } = self;
            let sampling = sampling.as_mut().expect("made above");
            if sampling.native_slots.is_empty()
                && let Err(error) = Self::make_slots(device, *pool, &mut sampling.native_slots)
            {
                note(&format!(
                    "native Vulkan pictures cannot be sampled: {error}"
                ));
                sampling.native_off = true;
                return Err(error);
            }
            sampling.renderer = renderer;
            let mut gpu = NativeQueue {
                device,
                queue: *queue,
                family: *family,
                lock: *lock,
                renderer,
                slots: &mut sampling.native_slots,
                incoming: Some(NativePicture {
                    image: lease.image(),
                    semaphore: lease.semaphore(),
                    value: lease.semaphore_value(),
                    queue_family: lease.queue_family(),
                    sharing_mode: lease.sharing_mode(),
                }),
            };
            match sampling.native_state.show(&mut gpu, Arc::clone(lease)) {
                Ok(()) => {
                    if !sampling.said_native_sample {
                        sampling.said_native_sample = true;
                        note(
                            "native Vulkan pictures are sampled in place on the renderer's device",
                        );
                    }
                    Ok(textures)
                }
                Err((_, error)) => {
                    // The picture is not shown: a device that fails here is not sampled on again.
                    note(&format!(
                        "native Vulkan pictures cannot be sampled from now on: sampling failed ({error})"
                    ));
                    sampling.native_off = true;
                    Err(error)
                }
            }
        }
    }

    /// Wraps `image` as an SDL sampler texture whose Vulkan image view targets `aspect`
    /// (`COLOR` for single-plane images, `PLANE_0`/`PLANE_1` for multi-planar images — omitting
    /// the aspect on a multi-planar image makes SDL create a `COLOR` view that aliases plane 0's
    /// luma as chroma on drivers such as Mesa RADV).
    unsafe fn wrap_plane_texture(
        &self,
        image: vk::Image,
        aspect: vk::ImageAspectFlags,
        plane: usize,
        width: u32,
        height: u32,
    ) -> *mut SDL_GPUTexture {
        // SAFETY: Caller guarantees `self.gpu` is live and `image` belongs to `self.gpu`'s Vulkan device.
        unsafe {
            let props = SDL_CreateProperties();
            SDL_SetNumberProperty(
                props,
                TEXTURE_IMAGE_PROPERTY.as_ptr(),
                image.as_raw() as i64,
            );
            SDL_SetNumberProperty(
                props,
                TEXTURE_IMAGE_ASPECT_PROPERTY.as_ptr(),
                aspect.as_raw() as i64,
            );
            let texture = SDL_CreateGPUTexture(
                self.gpu,
                &SDL_GPUTextureCreateInfo {
                    r#type: SDL_GPU_TEXTURETYPE_2D,
                    format: self.sdl_format(plane),
                    usage: SDL_GPU_TEXTUREUSAGE_SAMPLER,
                    width,
                    height,
                    layer_count_or_depth: 1,
                    num_levels: 1,
                    sample_count: SDL_GPU_SAMPLECOUNT_1,
                    props,
                },
            );
            SDL_DestroyProperties(props);
            texture
        }
    }

    /// The textures wrapping a native session's one multi-planar output image (viewed by
    /// SDL with each plane's format and aspect), made on first use and kept by image handle together
    /// with the lease's slot handle, which keeps that image allocation alive for as long
    /// as the textures wrapping it are cached (see `NativeWrapped`) without holding the
    /// slot out of the session's pool; none (with the reason noted once) when the
    /// textures cannot be made or too many images are wrapped. The caller evicts a dead
    /// session's entries first (`evict_native_wrapped`), so a cached entry here always
    /// belongs to the lease's own session. Every failure path releases the textures it
    /// made and drops the slot handle it took: no entry is cached without its keep-alive
    /// and no texture or slot `Arc` leaks out of a failed wrap.
    unsafe fn wrap_native(&mut self, lease: &Arc<OutputLease>) -> Option<[*mut SDL_GPUTexture; 2]> {
        let image = lease.image();
        let key = image.as_raw() as usize;
        let sampling = self.sampling.as_mut()?;
        if !native_cache_has_room(sampling.native_wrapped.len(), WRAPPED_LIMIT) {
            if !sampling.said_native_copy {
                sampling.said_native_copy = true;
                note(
                    "native Vulkan pictures cannot be sampled: too many decoder pictures are wrapped",
                );
            }
            return None;
        }
        // The slot handle must exist for the cache entry to be safe (it is what keeps
        // the image alive under its textures); it is `Some` whenever a lease is alive,
        // which the caller guarantees — refuse the wrap before making any texture,
        // rather than cache an entry without its keep-alive. Taking it first also
        // means every failure below drops it with the textures it releases.
        let Some(slot) = lease.slot_handle() else {
            let sampling = self.sampling.as_mut()?;
            if !sampling.said_native_copy {
                sampling.said_native_copy = true;
                note(
                    "native Vulkan pictures cannot be sampled: a decode picture has no slot to keep its image alive under its textures",
                );
            }
            return None;
        };
        let aspects = plane_view_aspects(false);
        // SAFETY: Caller guarantees `self.gpu` is live and `image` belongs to `self.gpu`'s Vulkan device.
        unsafe {
            let mut textures = [ptr::null_mut(); 2];
            for (plane, texture) in textures.iter_mut().enumerate() {
                let (width, height) = self.plane_size(plane);
                *texture = self.wrap_plane_texture(image, aspects[plane], plane, width, height);
            }
            if textures.iter().any(|texture| texture.is_null()) {
                let error = crate::sdl::error();
                // The partial textures go first, then the slot handle: nothing is
                // cached for a failed wrap, so the caller's lease is untouched.
                for texture in textures.into_iter().filter(|texture| !texture.is_null()) {
                    SDL_ReleaseGPUTexture(self.gpu, texture);
                }
                drop(slot);
                let sampling = self.sampling.as_mut()?;
                if !sampling.said_native_copy {
                    sampling.said_native_copy = true;
                    note(&format!(
                        "native Vulkan pictures cannot be sampled: a decode picture cannot be wrapped as textures: {error}"
                    ));
                }
                return None;
            }
            let Some(sampling) = self.sampling.as_mut() else {
                for texture in textures {
                    SDL_ReleaseGPUTexture(self.gpu, texture);
                }
                drop(slot);
                return None;
            };
            sampling.native_wrapped.insert(
                key,
                NativeWrapped {
                    textures,
                    _slot: slot,
                    generation: lease.generation(),
                },
            );
            Some(textures)
        }
    }

    /// Whether the decode images `images` (one multi-planar image, or one per plane) can be
    /// viewed directly as the two planes — both plane views made once per image pair (the
    /// aspects of `plane_view_aspects`, the formats `Planes` uses for its own plane images, so
    /// 10-bit is `R16`/`R16G16` as in the copy), then destroyed: SDL makes its own views when it
    /// wraps the images as textures, so the probe only proves the images were created for it
    /// (mutable format, sampled-capable format features). The answer, either way, is cached, and
    /// a refusal is said once and copied from then on.
    unsafe fn probe_vk_video(&mut self, images: [vk::Image; 2], separate: bool) -> bool {
        if let Some(&ok) = self.sampling.as_ref().and_then(|s| s.vk_probe.get(&images)) {
            return ok;
        }
        // SAFETY: Caller guarantees `self.device` is live and `images` belong to it.
        let result = unsafe { self.probe_plane_views(images, separate) };
        let ok = result.is_ok();
        let sampling = self.sampling.as_mut().expect("made above");
        sampling.vk_probe.insert(images, ok);
        if let Err(error) = result
            && !sampling.said_vk_copy
        {
            sampling.said_vk_copy = true;
            note(&format!(
                "Vulkan-video pictures are copied into the presenter's planes: a decode picture's planes cannot be viewed directly ({error})"
            ));
        }
        ok
    }

    /// Wrap a cache miss. The current pool owns the images until the views retire.
    unsafe fn wrap_vk_video(
        &mut self,
        images: [vk::Image; 2],
        separate: bool,
    ) -> Option<[*mut SDL_GPUTexture; 2]> {
        let sampling = self.sampling.as_mut()?;
        if sampling.vk_wrapped.len() >= WRAPPED_LIMIT {
            if should_evict_vk_wrapped(
                sampling.vk_wrapped.len(),
                WRAPPED_LIMIT,
                sampling.vk_evictions,
            ) {
                // SAFETY: Caller guarantees `self.gpu` and `self.device` are live on the presenting thread.
                if !unsafe { self.evict_vk_wrapped() } {
                    return None;
                }
            } else {
                if !sampling.said_vk_copy {
                    sampling.said_vk_copy = true;
                    note(
                        "Vulkan-video pictures are copied into the presenter's planes: too many decoder pictures are wrapped",
                    );
                }
                return None;
            }
        }
        // SAFETY: Caller guarantees `self.gpu` is live and `images` belong to `self.gpu`'s Vulkan device.
        unsafe {
            let aspects = plane_view_aspects(separate);
            let mut textures = [ptr::null_mut(); 2];
            for (plane, texture) in textures.iter_mut().enumerate() {
                let (width, height) = self.plane_size(plane);
                let image = if separate { images[plane] } else { images[0] };
                *texture = self.wrap_plane_texture(image, aspects[plane], plane, width, height);
            }
            if textures.iter().any(|texture| texture.is_null()) {
                let error = crate::sdl::error();
                for texture in textures.into_iter().filter(|texture| !texture.is_null()) {
                    SDL_ReleaseGPUTexture(self.gpu, texture);
                }
                let sampling = self.sampling.as_mut()?;
                sampling.vk_probe.insert(images, false);
                if !sampling.said_vk_copy {
                    sampling.said_vk_copy = true;
                    note(&format!(
                        "Vulkan-video pictures are copied into the presenter's planes: a decode picture cannot be wrapped as textures: {error}"
                    ));
                }
                return None;
            }
            self.sampling.as_mut()?.vk_wrapped.insert(images, textures);
            Some(textures)
        }
    }

    unsafe fn make_slots(
        device: &ash::Device,
        pool: vk::CommandPool,
        slots: &mut Vec<Slot>,
    ) -> Result<(), String> {
        // SAFETY: Caller guarantees `device` and `pool` are live Vulkan handles.
        unsafe {
            let buffers = device
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(2 * SLOTS as u32),
                )
                .map_err(|e| format!("command buffers cannot be allocated ({e})"))?;
            for pair in buffers.chunks(2) {
                let fence = device
                    .create_fence(
                        &vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED),
                        None,
                    )
                    .map_err(|e| format!("a fence cannot be created ({e})"))?;
                slots.push(Slot {
                    acquire: pair[0],
                    release: pair[1],
                    fence,
                    frame: ptr::null_mut(),
                    native_picture: None,
                });
            }
            Ok(())
        }
    }

    /// Match SDL's sampler-only plane views. The image may also be a decode
    /// target, but the individual R8 and R8G8 formats cannot inherit that usage.
    ///
    /// # Safety
    /// The image or pair of separate images must belong to `self.device`.
    unsafe fn probe_plane_views(
        &self,
        images: [vk::Image; 2],
        separate: bool,
    ) -> Result<(), vk::Result> {
        for (plane, aspect) in plane_view_aspects(separate).into_iter().enumerate() {
            let image = if separate { images[plane] } else { images[0] };
            let mut usage =
                vk::ImageViewUsageCreateInfo::default().usage(vk::ImageUsageFlags::SAMPLED);
            let info = vk::ImageViewCreateInfo::default()
                .push_next(&mut usage)
                .image(image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(plane_format(plane, self.ten_bit, false).0)
                .subresource_range(
                    vk::ImageSubresourceRange::default()
                        .aspect_mask(aspect)
                        .level_count(1)
                        .layer_count(1),
                );
            // SAFETY: The caller owns the live images. No commands use these probe views.
            unsafe {
                let view = self.device.create_image_view(&info, None)?;
                self.device.destroy_image_view(view, None);
            }
        }
        Ok(())
    }

    /// The textures wrapping `import`'s one combined image (both planes wrapping the same
    /// handle, as a native picture's do), made on first use; none (with the reason logged
    /// once) when the textures cannot be made, its planes cannot be viewed directly, or
    /// too many surfaces are wrapped.
    unsafe fn wrap(&mut self, import: &ImportRef) -> Option<[*mut SDL_GPUTexture; 2]> {
        let key = import.key();
        let sampling = self.sampling.as_mut()?;
        if let Some(wrapped) = sampling.wrapped.get(&key) {
            return Some(wrapped.textures);
        }
        if sampling.wrapped.len() >= WRAPPED_LIMIT {
            if !sampling.said_copy {
                sampling.said_copy = true;
                note(
                    "VA-API pictures are copied into the presenter's planes: too many decoder surfaces are wrapped",
                );
            }
            return None;
        }
        let image = import.image();
        // A two-plane import's planes are SDL views of the one combined image: prove both
        // plane views can be made before wrapping (a one-plane import wraps as COLOR).
        if import.plane_count() == 2 {
            // SAFETY: Caller guarantees `self.gpu`/`self.device` are live and `image` belongs to it.
            if unsafe { self.probe_plane_views([image, vk::Image::null()], false) }.is_err() {
                let sampling = self.sampling.as_mut()?;
                if !sampling.said_copy {
                    sampling.said_copy = true;
                    note(
                        "VA-API pictures are copied into the presenter's planes: the combined import's planes cannot be viewed directly",
                    );
                }
                return None;
            }
        }
        let aspects = import_plane_view_aspects(import.plane_count());
        let mut textures = [ptr::null_mut(); 2];
        // SAFETY: Caller guarantees `self.gpu` is live and `import`'s image belongs to `self.gpu`'s Vulkan device.
        unsafe {
            for (plane, texture) in textures.iter_mut().enumerate() {
                let (width, height) = layer_extent(plane, import.size().0, import.size().1);
                *texture = self.wrap_plane_texture(image, aspects[plane], plane, width, height);
                // Presenter trace (test builds): which image each plane texture is
                // bound to, at what size — the sampled draw reads through these SDL
                // textures, not through the import handle directly.
                #[cfg(test)]
                eprintln!(
                    "nightjar-diag: presenter sampled wrap plane {plane}: image {:#x} aspect {:#x} -> texture {:p} size {width}x{height}",
                    image.as_raw(),
                    aspects[plane].as_raw(),
                    *texture,
                );
            }
            if textures.iter().any(|texture| texture.is_null()) {
                let error = crate::sdl::error();
                for texture in textures.into_iter().filter(|texture| !texture.is_null()) {
                    SDL_ReleaseGPUTexture(self.gpu, texture);
                }
                let sampling = self.sampling.as_mut()?;
                if !sampling.said_copy {
                    sampling.said_copy = true;
                    note(&format!(
                        "VA-API pictures are copied into the presenter's planes: a decoder surface cannot be wrapped as textures: {error}"
                    ));
                }
                return None;
            }
        }
        #[cfg(test)]
        eprintln!(
            "nightjar-diag: presenter sampled wrap: import key {key:#x} image {:#x} planes={} layouts={:?} textures [{:p}, {:p}] size {:?}",
            image.as_raw(),
            import.plane_count(),
            import.layouts(),
            textures[0],
            textures[1],
            import.size(),
        );
        self.sampling.as_mut()?.wrapped.insert(
            key,
            Wrapped {
                _import: import.clone(),
                textures,
            },
        );
        Some(textures)
    }

    #[cfg(test)]
    pub(crate) fn cached_video_images(&self) -> Option<usize> {
        let sampling = self.sampling.as_ref()?;
        sampling.vk_pool.as_ref()?;
        Some(sampling.vk_wrapped.len())
    }

    /// Whether sampling evicted any wrapped textures, so `PlanesPass` must
    /// destroy its cached `sampled_states`. Cleared when read.
    pub fn take_wrapped_evicted(&mut self) -> bool {
        self.sampling
            .as_mut()
            .is_some_and(|s| std::mem::take(&mut s.wrapped_evicted))
    }

    /// On decoder replacement or permanent copy fallback, release the
    /// context only after the last in-flight picture and all views have retired.
    unsafe fn retire_vk_pool(&mut self) -> Result<(), String> {
        // SAFETY: As in `sample_vulkan_video`, we are on the live renderer's thread.
        if !unsafe { self.evict_vk_wrapped() } {
            return Err("cannot retire the previous Vulkan video pool".into());
        }
        let sampling = self.sampling.as_mut().expect("sampling active");
        sampling.vk_probe.clear();
        sampling.vk_evictions = 0;
        sampling.vk_pool = None;
        Ok(())
    }

    /// Retire the views on pool replacement or cache overflow. Keep the pool
    /// itself alive through the device wait, even if the decoder has closed.
    unsafe fn evict_vk_wrapped(&mut self) -> bool {
        // SAFETY: Caller guarantees `self.gpu` and `self.device` are live on the presenting thread.
        unsafe {
            if !self.end_sampling() {
                if let Some(sampling) = self.sampling.as_mut() {
                    sampling.vk_off = true;
                }
                return false;
            }
            let old = match self.sampling.as_mut() {
                Some(sampling) => std::mem::take(&mut sampling.vk_wrapped),
                None => return false,
            };
            // Even a failed first wrap can have queued one plane for deferred
            // destruction. Finish that work before dropping the backing pool.
            for textures in old.values() {
                for &texture in textures {
                    SDL_ReleaseGPUTexture(self.gpu, texture);
                }
            }
            let idle = SDL_WaitForGPUIdle(self.gpu);
            if let Some(sampling) = self.sampling.as_mut() {
                sampling.wrapped_evicted = true;
                sampling.vk_evictions = sampling.vk_evictions.saturating_add(1);
                if !idle {
                    sampling.vk_off = true;
                }
            }
            if !idle {
                note(
                    "the GPU did not go idle while retiring Vulkan-video wrapped textures; keeping their frames allocated",
                );
                // The pool owns all images referenced by the pending views.
                if let Some(sampling) = self.sampling.as_mut() {
                    std::mem::forget(sampling.vk_pool.take());
                }
                return false;
            }
            drop(old);
            true
        }
    }

    /// Evicts wrapped textures belonging to a retired VA-API surface pool after releasing any
    /// sampled picture and waiting for the GPU to finish reading them.
    unsafe fn evict_wrapped(&mut self, next_pool_id: u64) -> bool {
        // SAFETY: Caller guarantees `self.gpu` and `self.device` are live on the presenting thread.
        unsafe {
            if !self.end_sampling() {
                if let Some(sampling) = self.sampling.as_mut() {
                    sampling.off = true;
                }
                return false;
            }
            let old = match self.sampling.as_mut() {
                Some(sampling) => std::mem::take(&mut sampling.wrapped),
                None => return false,
            };
            for wrapped in old.values() {
                for texture in wrapped.textures {
                    SDL_ReleaseGPUTexture(self.gpu, texture);
                }
            }
            let idle = SDL_WaitForGPUIdle(self.gpu);
            if let Some(sampling) = self.sampling.as_mut() {
                sampling.wrapped_evicted = true;
                sampling.pool_id = Some(next_pool_id);
                if !idle {
                    sampling.off = true;
                }
            }
            if !idle {
                note(
                    "the GPU did not go idle while retiring VA-API wrapped textures; keeping their imports allocated",
                );
                std::mem::forget(old);
                return false;
            }
            drop(old);
            true
        }
    }

    /// Evicts native wrapped entries of a dead decode session (`next_generation` is the new
    /// session's), exactly as `evict_wrapped` retires a VA-API pool: sampled pictures are
    /// given back and their release fences waited first — so no evicted texture is in use by
    /// the current sampled frame, and the `NativeQueue` lease-hold semantics are kept — then
    /// the stale entries' SDL textures are released, the GPU is waited idle, and only then
    /// are the entries (and their slot `Arc`s) dropped, so an image is never destroyed under
    /// a pending SDL view of it. False (with native sampling off) when a release failed or
    /// the GPU did not go idle; the entries then stay allocated rather than be freed under
    /// the views. Probe answers keyed by a dead session's (single-image) handles are dropped
    /// too, so a recycled handle cannot hit a stale probe.
    unsafe fn evict_native_wrapped(&mut self, next_generation: u64) -> bool {
        // SAFETY: Caller guarantees `self.gpu` and `self.device` are live on the presenting thread.
        unsafe {
            if !self.end_sampling() {
                if let Some(sampling) = self.sampling.as_mut() {
                    sampling.native_off = true;
                }
                note(
                    "a sampled native Vulkan picture could not be given back while retiring the previous session's wrapped pictures on the renderer's device",
                );
                return false;
            }
            // Ended sampling: no sampled native picture is held any more (the fence waits
            // in `finish` dropped its lease), so every stale entry is safe to evict. The
            // `sampling` borrow lives in this block only; below, the stale entries (still
            // holding their slot Arcs) are released while `self.gpu` is used directly.
            let mut stale = HashMap::new();
            {
                let Some(sampling) = self.sampling.as_mut() else {
                    return false;
                };
                // Single-image probe answers (native pictures, and multi-planar FFmpeg
                // ones) of the dead session cannot outlive a generation change: their
                // handles — cached textures' images and images only ever probed — may be
                // recycled by the new session's images. This runs even when no entry is
                // stale (a session whose wraps all failed still probed its images).
                // Dropping a multi-planar FFmpeg answer costs one reprobe of that pair.
                sampling
                    .vk_probe
                    .retain(|images, _| images[1] != vk::Image::null());
                let stale_keys = native_eviction_keys(
                    sampling
                        .native_wrapped
                        .iter()
                        .map(|(&key, wrapped)| (key, wrapped.generation)),
                    next_generation,
                );
                if stale_keys.is_empty() {
                    sampling.native_generation = Some(next_generation);
                    return true;
                }
                for key in &stale_keys {
                    if let Some(wrapped) = sampling.native_wrapped.remove(key) {
                        stale.insert(*key, wrapped);
                    }
                }
            }
            for wrapped in stale.values() {
                for texture in wrapped.textures {
                    if !texture.is_null() {
                        SDL_ReleaseGPUTexture(self.gpu, texture);
                    }
                }
            }
            let idle = SDL_WaitForGPUIdle(self.gpu);
            if let Some(sampling) = self.sampling.as_mut() {
                sampling.wrapped_evicted = true;
                sampling.native_generation = Some(next_generation);
                if !idle {
                    sampling.native_off = true;
                }
            }
            if !idle {
                note(
                    "the GPU did not go idle while retiring a dead native session's wrapped textures; keeping their images allocated",
                );
                std::mem::forget(stale);
                return false;
            }
            // Idle: SDL's deferred view destruction is done, so dropping the entries
            // releases their slot `Arc`s (and, with the session gone, their images).
            drop(stale);
            true
        }
    }

    /// Gives the shown pictures back to their decoders behind the renderer's draws so far and
    /// waits for every held picture to come back; before the planes are copied into (the copy
    /// overwrites what a sampled picture's draws may still need) and before they are dropped.
    /// False when a release failed (the device may be lost).
    pub(super) unsafe fn end_sampling(&mut self) -> bool {
        let Planes {
            device,
            queue,
            family,
            lock,
            sampling,
            ..
        } = self;
        let Some(sampling) = sampling.as_mut() else {
            return true;
        };
        if sampling.state.held() == 0
            && sampling.vk_state.held() == 0
            && sampling.native_state.held() == 0
        {
            return true;
        }
        let mut done = true;
        if sampling.state.held() > 0 {
            let Some((frames, lock_frame, unlock_frame)) = sampling.locks else {
                return false;
            };
            if sampling.slots.is_empty() || sampling.renderer.is_null() {
                return false;
            }
            let mut gpu = Queue {
                device,
                queue: *queue,
                family: *family,
                lock: *lock,
                renderer: sampling.renderer,
                slots: &mut sampling.slots,
                incoming: ptr::null_mut(),
                frames,
                lock_frame,
                unlock_frame,
            };
            match sampling.state.finish(&mut gpu) {
                Ok(()) => {}
                Err(error) => {
                    note(&format!(
                        "the sampled VA-API pictures could not be given back: {error}"
                    ));
                    done = false;
                }
            }
        }
        if sampling.vk_state.held() > 0 {
            let Some(pool) = &sampling.vk_pool else {
                return false;
            };
            if sampling.vk_slots.is_empty() || sampling.renderer.is_null() {
                return false;
            }
            let mut gpu = VkQueue {
                device,
                queue: *queue,
                family: *family,
                lock: *lock,
                renderer: sampling.renderer,
                slots: &mut sampling.vk_slots,
                incoming: ptr::null_mut(),
                frames: pool.frames.context(),
                lock_frame: pool.lock,
                unlock_frame: pool.unlock,
            };
            match sampling.vk_state.finish(&mut gpu) {
                Ok(()) => {}
                Err(error) => {
                    note(&format!(
                        "the sampled Vulkan-video pictures could not be given back: {error}"
                    ));
                    done = false;
                }
            }
        }
        if sampling.native_state.held() > 0 {
            if sampling.native_slots.is_empty() || sampling.renderer.is_null() {
                return false;
            }
            let mut gpu = NativeQueue {
                device,
                queue: *queue,
                family: *family,
                lock: *lock,
                renderer: sampling.renderer,
                slots: &mut sampling.native_slots,
                incoming: None,
            };
            match sampling.native_state.finish(&mut gpu) {
                Ok(()) => {}
                Err(error) => {
                    note(&format!(
                        "the sampled native Vulkan pictures could not be given back: {error}"
                    ));
                    done = false;
                }
            }
            for slot in &mut sampling.native_slots {
                slot.native_picture = None;
            }
        }
        done
    }

    /// What `Drop` does for sampling before it waits for the device: gives the pictures back and
    /// releases the wrapped textures (SDL destroys their views once its last command is done).
    pub(super) unsafe fn release_wrapped(&mut self) {
        // SAFETY: Caller guarantees `self.gpu` and `self.device` are live and on the presenting thread.
        unsafe {
            self.end_sampling();
            if let Some(sampling) = &self.sampling {
                for wrapped in sampling.wrapped.values() {
                    for texture in wrapped.textures {
                        SDL_ReleaseGPUTexture(self.gpu, texture);
                    }
                }
                for textures in sampling.vk_wrapped.values() {
                    for &texture in textures {
                        SDL_ReleaseGPUTexture(self.gpu, texture);
                    }
                }
                // Native textures are released here, before any lease drops: each
                // entry's lease stays in the cache until `drop_wrapped` (after the
                // caller has waited for the device to go idle, so SDL's deferred
                // view destruction is done) drops or forgets the map. Dropping a
                // lease here could destroy its image while such a view is pending.
                for wrapped in sampling.native_wrapped.values() {
                    for texture in wrapped.textures {
                        SDL_ReleaseGPUTexture(self.gpu, texture);
                    }
                }
            }
        }
    }

    /// What `Drop` does for sampling once the device is idle (`idle`): lets the imports go; with
    /// the device not idle their images stay allocated.
    pub(super) unsafe fn drop_wrapped(&mut self, idle: bool) {
        let Some(sampling) = self.sampling.take() else {
            return;
        };
        let Sampling {
            slots,
            wrapped,
            state,
            vk_slots,
            vk_pool,
            vk_state,
            native_slots,
            native_wrapped,
            native_state,
            ..
        } = sampling;
        if !idle {
            // The GPU is not confirmed idle (and a failed release may never have advanced its
            // timeline value): keep held/quarantined backing frames, wrapped imports, and fences
            // alive rather than letting the decoder recycle or Vulkan destroy in-use memory.
            std::mem::forget(state);
            std::mem::forget(vk_state);
            std::mem::forget(native_state);
            std::mem::forget(slots);
            std::mem::forget(vk_slots);
            std::mem::forget(native_slots);
            std::mem::forget(wrapped);
            std::mem::forget(vk_pool);
            std::mem::forget(native_wrapped);
            return;
        }
        drop(state);
        drop(vk_state);
        // The sampled state's lease clones go here, but every cached native entry
        // holds its own clone, so no output image is freed yet.
        drop(native_state);
        let waits: Vec<vk::Fence> = slots
            .iter()
            .chain(vk_slots.iter())
            .chain(native_slots.iter())
            .map(|slot| slot.fence)
            .collect();
        for fence in waits {
            // SAFETY: Caller guarantees `self.device` is idle and owns these fences.
            unsafe { self.device.destroy_fence(fence, None) };
        }
        drop(wrapped);
        drop(vk_pool);
        // Last, and only once the device is idle: the native textures were already
        // released by `release_wrapped`, so dropping the entries now drops their
        // leases strictly after the SDL textures wrapping their images.
        drop(native_wrapped);
    }
}

fn incoming_acquire_wait(semaphore: vk::Semaphore, value: u64) -> vk::SemaphoreSubmitInfo<'static> {
    vk::SemaphoreSubmitInfo::default()
        .semaphore(semaphore)
        .value(value)
        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
}

#[cfg(test)]
mod swap_tests {
    use super::*;

    fn zero_frame_now(image: vk::Image) -> FrameNow {
        let mut img = [vk::Image::null(); 8];
        img[0] = image;
        FrameNow {
            img,
            mem: [vk::DeviceMemory::null(); 8],
            access: [vk::AccessFlags2::empty(); 8],
            layout: [vk::ImageLayout::UNDEFINED; 8],
            sem: [vk::Semaphore::null(); 8],
            sem_value: [0; 8],
            queue_family: [0; 8],
            internal: ptr::null_mut(),
        }
    }

    #[test]
    fn vk_swap_barriers_combine_acquire_and_release() {
        let mut incoming = zero_frame_now(vk::Image::from_raw(0x111));
        incoming.layout[0] = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
        incoming.queue_family[0] = vk::QUEUE_FAMILY_IGNORED;
        incoming.access[0] = vk::AccessFlags2::TRANSFER_READ;

        let old = zero_frame_now(vk::Image::from_raw(0x222));

        let barriers = vk_swap_barriers(&incoming, 0, &old);
        assert_eq!(barriers.len(), 2);
        assert_eq!(barriers[0].image, vk::Image::from_raw(0x111));
        assert_eq!(
            barriers[0].new_layout.as_raw(),
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw()
        );
        assert_eq!(barriers[1].image, vk::Image::from_raw(0x222));
        assert_eq!(
            barriers[1].old_layout.as_raw(),
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw()
        );
        assert_eq!(
            barriers[1].new_layout.as_raw(),
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL.as_raw()
        );
    }

    #[test]
    fn incoming_acquire_wait_uses_all_commands_stage() {
        let info = incoming_acquire_wait(vk::Semaphore::from_raw(0x333), 9);
        assert_eq!(info.semaphore, vk::Semaphore::from_raw(0x333));
        assert_eq!(info.value, 9);
        assert_eq!(
            info.stage_mask.as_raw(),
            vk::PipelineStageFlags2::ALL_COMMANDS.as_raw()
        );
    }

    #[test]
    fn vk_wrapped_evicts_at_limit_up_to_cap() {
        assert!(!should_evict_vk_wrapped(
            WRAPPED_LIMIT - 1,
            WRAPPED_LIMIT,
            0
        ));
        assert!(should_evict_vk_wrapped(WRAPPED_LIMIT, WRAPPED_LIMIT, 0));
        assert!(should_evict_vk_wrapped(WRAPPED_LIMIT, WRAPPED_LIMIT, 1));
        assert!(!should_evict_vk_wrapped(
            WRAPPED_LIMIT,
            WRAPPED_LIMIT,
            MAX_VK_EVICTIONS
        ));
    }
}
