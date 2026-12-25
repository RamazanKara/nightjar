//! Vulkan video presenter plane images (`Planes`) and GPU-to-GPU image copies on SDL's Vulkan queue.

use std::ptr;

use ash::vk::{self, Handle};
use sdl3_sys::everything::*;

use crate::media::ffi::{av_frame_clone, AVFrame, AVHWFramesContext};
use crate::stream::pyrowave_sdk::zero_copy::{self, Features, SdlVulkan, TEXTURE_IMAGE_PROPERTY};
use crate::stream::stage_times::Stages;

use super::abi::{frame_fields, frame_now, Frame, FramesContext, VkFrame};
use super::device::{interleaved_sw_format, picture_sw_format, plane_format, sw_format};
#[cfg(target_os = "linux")]
use super::sample;
use super::sample_state::{
    acquire, acquire_stage, after_copy, is_external_queue_family, release, Held, HeldFrame,
    COPY_WAIT, SLOTS,
};
use super::vaapi_cuda::mapped_frames;

/// The presenter's two plane images on the renderer's device (R8 and R8G8, or R16 and R16G16 for
/// 10-bit, the chroma at half or full size), or the one image of a mapped 4:4:4 VAAPI picture
/// (`interleaved`), wrapped as SDL GPU textures for the plane shader, and the copies into them.
pub struct Planes {
    pub(super) device: ash::Device,
    pub(super) gpu: *mut SDL_GPUDevice,
    pub(super) queue: vk::Queue,
    pub(super) family: u32,
    pub(super) lock: *mut SDL_Mutex,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) ten_bit: bool,
    pub(super) chroma444: bool,
    /// One R8G8B8A8 or (10-bit) A2B10G10R10 image holding Y, Cb and Cr (`interleaved_444`).
    pub(super) interleaved: bool,
    images: Vec<(vk::Image, vk::DeviceMemory)>,
    textures: [*mut SDL_GPUTexture; 2],
    pub(super) pool: vk::CommandPool,
    slots: Vec<(vk::CommandBuffer, vk::Fence)>,
    next: usize,
    /// Mapped VAAPI pictures, each until its slot's copy is done.
    held: Held<HeldFrame>,
    /// The CPU time of each `copy`, waits for an earlier copy's slot included, summed up in the
    /// log when the planes go after a stream's worth of pictures.
    stages: Stages<1>,
    /// The barriers and submit infos of a copy, kept between copies: cleared and refilled, so a
    /// copy allocates none once they have grown.
    before: Vec<vk::ImageMemoryBarrier2<'static>>,
    after: Vec<vk::ImageMemoryBarrier2<'static>>,
    waits: Vec<vk::SemaphoreSubmitInfo<'static>>,
    signals: Vec<vk::SemaphoreSubmitInfo<'static>>,
    /// VA-API pictures sampled in place instead of copied (`Planes::sample`).
    #[cfg(target_os = "linux")]
    pub(super) sampling: Option<sample::Sampling>,
}

/// Whether a picture's stored Vulkan queue family may be copied on the renderer's `renderer_family`:
/// shared (`IGNORED`), already the renderer's family, or externally/foreign owned (`EXTERNAL` or
/// `FOREIGN_EXT`, which the copy acquires and releases around the transfer).
fn copy_family_allowed(owner: u32, renderer_family: u32) -> bool {
    owner == vk::QUEUE_FAMILY_IGNORED
        || owner == renderer_family
        || is_external_queue_family(owner)
}

/// The source aspect a plane copy reads: `PLANE_0`/`PLANE_1` of the one multi-planar image
/// (a mapped VA-API import, a Vulkan-video picture), or `COLOR` of each single-plane image
/// (separate per-plane images, or the one interleaved 4:4:4 image). Pure, so the copy's
/// aspect decision is testable without a GPU.
fn src_copy_aspect(separate: bool, interleaved: bool, plane: usize) -> vk::ImageAspectFlags {
    if separate || interleaved {
        vk::ImageAspectFlags::COLOR
    } else if plane == 0 {
        vk::ImageAspectFlags::PLANE_0
    } else {
        vk::ImageAspectFlags::PLANE_1
    }
}

/// The one copy region of a plane copy: `aspect`'s whole subresource at the origin
/// (`width` x `height`, the plane's extent) into the destination plane image's `COLOR`
/// subresource at the origin, mip 0, layer 0. Pure, like `src_copy_aspect`.
fn copy_region(aspect: vk::ImageAspectFlags, width: u32, height: u32) -> vk::ImageCopy {
    let layers = |aspect_mask| vk::ImageSubresourceLayers {
        aspect_mask,
        mip_level: 0,
        base_array_layer: 0,
        layer_count: 1,
    };
    vk::ImageCopy {
        src_subresource: layers(aspect),
        src_offset: vk::Offset3D::default(),
        dst_subresource: layers(vk::ImageAspectFlags::COLOR),
        dst_offset: vk::Offset3D::default(),
        extent: vk::Extent3D {
            width,
            height,
            depth: 1,
        },
    }
}

impl Planes {
    /// Plane images for `width` x `height` pictures on `gpu`'s device, wrapped as SDL textures.
    ///
    /// # Safety
    /// `gpu` must be the renderer's live SDL GPU device, which outlives the planes.
    pub unsafe fn new(
        gpu: *mut SDL_GPUDevice,
        width: u32,
        height: u32,
        ten_bit: bool,
        chroma444: bool,
    ) -> Result<Self, String> {
        // SAFETY: Caller guarantees `gpu` is the renderer's live SDL GPU device outliving the planes.
        unsafe { Self::make(gpu, width, height, ten_bit, chroma444, false, true) }
    }

    /// Lightweight `Planes` for native Vulkan decode sampling (`sample_vk_image`), which samples
    /// the decoder's leased images directly in place and never copies into intermediate planes:
    /// skips allocating the unused 4K copy-plane images, GPU textures, and copy slots.
    ///
    /// # Safety
    /// As `new`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub unsafe fn sampled_only(
        gpu: *mut SDL_GPUDevice,
        width: u32,
        height: u32,
        ten_bit: bool,
        chroma444: bool,
    ) -> Result<Self, String> {
        // SAFETY: Caller guarantees `gpu` is the renderer's live SDL GPU device outliving the planes.
        unsafe { Self::make(gpu, width, height, ten_bit, chroma444, false, false) }
    }

    /// The one image for mapped 4:4:4 VAAPI pictures (`interleaved_444`) of `width` x `height`,
    /// wrapped as an SDL texture.
    ///
    /// # Safety
    /// As `new`.
    pub unsafe fn interleaved(
        gpu: *mut SDL_GPUDevice,
        width: u32,
        height: u32,
        ten_bit: bool,
    ) -> Result<Self, String> {
        // SAFETY: Caller guarantees `gpu` is the renderer's live SDL GPU device outliving the planes.
        unsafe { Self::make(gpu, width, height, ten_bit, true, true, true) }
    }

    unsafe fn make(
        gpu: *mut SDL_GPUDevice,
        width: u32,
        height: u32,
        ten_bit: bool,
        chroma444: bool,
        interleaved: bool,
        allocate_copy: bool,
    ) -> Result<Self, String> {
        // SAFETY: Caller guarantees `gpu` is the renderer's live SDL GPU device outliving the planes.
        unsafe {
            let sdl = SdlVulkan::of_device(gpu)?;
            sdl.require(Features::video())?;
            let get_instance_proc_addr = zero_copy::get_instance_proc_addr()?;
            let instance = ash::Instance::load(
                &ash::StaticFn {
                    get_instance_proc_addr,
                },
                sdl.instance,
            );
            let memory = instance.get_physical_device_memory_properties(sdl.physical_device);
            let device = ash::Device::load(instance.fp_v1_0(), sdl.device);
            let mut planes = Self {
                device,
                gpu,
                queue: sdl.queue,
                family: sdl.family,
                lock: sdl.lock,
                width,
                height,
                ten_bit,
                chroma444,
                interleaved,
                images: Vec::new(),
                textures: [ptr::null_mut(); 2],
                pool: vk::CommandPool::null(),
                slots: Vec::new(),
                held: Held::new(),
                next: 0,
                stages: Stages::new(["copy"]),
                before: Vec::new(),
                after: Vec::new(),
                waits: Vec::new(),
                signals: Vec::new(),
                #[cfg(target_os = "linux")]
                sampling: None,
            };
            planes.pool = planes
                .device
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default()
                        .queue_family_index(sdl.family)
                        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                    None,
                )
                .map_err(|e| format!("a command pool cannot be created ({e})"))?;
            if !allocate_copy {
                return Ok(planes);
            }
            let buffers = planes
                .device
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(planes.pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(SLOTS as u32),
                )
                .map_err(|e| format!("command buffers cannot be allocated ({e})"))?;
            for buffer in buffers {
                let fence = planes
                    .device
                    .create_fence(
                        &vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED),
                        None,
                    )
                    .map_err(|e| format!("a fence cannot be created ({e})"))?;
                planes.slots.push((buffer, fence));
            }
            for plane in 0..planes.plane_count() {
                let (w, h) = planes.plane_size(plane);
                let image = planes
                    .device
                    .create_image(
                        &vk::ImageCreateInfo::default()
                            .image_type(vk::ImageType::TYPE_2D)
                            .format(planes.vk_format(plane))
                            .extent(vk::Extent3D {
                                width: w,
                                height: h,
                                depth: 1,
                            })
                            .mip_levels(1)
                            .array_layers(1)
                            .samples(vk::SampleCountFlags::TYPE_1)
                            .tiling(vk::ImageTiling::OPTIMAL)
                            .usage(
                                vk::ImageUsageFlags::SAMPLED
                                    | vk::ImageUsageFlags::TRANSFER_SRC
                                    | vk::ImageUsageFlags::TRANSFER_DST,
                            )
                            .sharing_mode(vk::SharingMode::EXCLUSIVE)
                            .initial_layout(vk::ImageLayout::UNDEFINED),
                        None,
                    )
                    .map_err(|e| format!("a {w}x{h} plane image cannot be created ({e})"))?;
                planes.images.push((image, vk::DeviceMemory::null()));
                let needs = planes.device.get_image_memory_requirements(image);
                let kinds = &memory.memory_types[..memory.memory_type_count as usize];
                let usable = |index: &usize| needs.memory_type_bits & (1 << index) != 0;
                let kind = (0..kinds.len())
                    .filter(usable)
                    .find(|&index| {
                        kinds[index]
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                    })
                    .or_else(|| (0..kinds.len()).find(usable))
                    .ok_or("no memory type holds the plane images")?;
                let allocated = planes
                    .device
                    .allocate_memory(
                        &vk::MemoryAllocateInfo::default()
                            .allocation_size(needs.size)
                            .memory_type_index(kind as u32),
                        None,
                    )
                    .map_err(|e| {
                        format!(
                            "{} bytes of plane memory cannot be allocated ({e})",
                            needs.size
                        )
                    })?;
                planes.images.last_mut().expect("pushed above").1 = allocated;
                planes
                    .device
                    .bind_image_memory(image, allocated, 0)
                    .map_err(|e| format!("the plane memory cannot be bound ({e})"))?;
                let props = SDL_CreateProperties();
                SDL_SetNumberProperty(
                    props,
                    TEXTURE_IMAGE_PROPERTY.as_ptr(),
                    image.as_raw() as i64,
                );
                // A sampler texture: SDL expects the image in SHADER_READ_ONLY_OPTIMAL, where the
                // copy leaves it.
                planes.textures[plane] = SDL_CreateGPUTexture(
                    gpu,
                    &SDL_GPUTextureCreateInfo {
                        r#type: SDL_GPU_TEXTURETYPE_2D,
                        format: planes.sdl_format(plane),
                        usage: SDL_GPU_TEXTUREUSAGE_SAMPLER,
                        width: w,
                        height: h,
                        layer_count_or_depth: 1,
                        num_levels: 1,
                        sample_count: SDL_GPU_SAMPLECOUNT_1,
                        props,
                    },
                );
                SDL_DestroyProperties(props);
                if planes.textures[plane].is_null() {
                    return Err(format!(
                        "the plane images cannot be wrapped as textures: {}",
                        crate::sdl::error()
                    ));
                }
                // Presenter trace (test builds): the wrap happens here, at `Planes`
                // creation and before any copy — these are the textures the plane pass
                // binds (`Planes::textures` at pass creation) and the images `copy`
                // below writes, so the mapped test's log can join wrap, copy
                // destination and draw handles.
                #[cfg(test)]
                eprintln!(
                    "nightjar-diag: presenter plane wrap plane {plane}: image {:#x} -> texture {:p} extent {w}x{height}",
                    image.as_raw(),
                    planes.textures[plane],
                );
            }
            Ok(planes)
        }
    }

    /// The luma texture and the chroma one, Cb and Cr interleaved, for the plane shader; the one
    /// texture twice for an interleaved picture.
    pub fn textures(&self) -> [*mut SDL_GPUTexture; 2] {
        if self.interleaved {
            [self.textures[0]; 2]
        } else {
            self.textures
        }
    }

    /// The planes' shape for frame generation; None when one image holds all colors.
    #[cfg(target_os = "linux")]
    pub fn shape(&self) -> Option<crate::stream::frame_gen::sdl_gpu::Shape> {
        (!self.interleaved).then(|| crate::stream::frame_gen::sdl_gpu::Shape {
            luma: self.plane_size(0),
            chroma: self.plane_size(1),
            deep: self.ten_bit,
            paired: true,
        })
    }

    fn plane_count(&self) -> usize {
        if self.interleaved {
            1
        } else {
            2
        }
    }

    pub(super) fn plane_size(&self, plane: usize) -> (u32, u32) {
        if plane == 0 || self.chroma444 {
            (self.width, self.height)
        } else {
            (self.width.div_ceil(2), self.height.div_ceil(2))
        }
    }

    fn vk_format(&self, plane: usize) -> vk::Format {
        plane_format(plane, self.ten_bit, self.interleaved).0
    }

    pub(super) fn sdl_format(&self, plane: usize) -> SDL_GPUTextureFormat {
        plane_format(plane, self.ten_bit, self.interleaved).1
    }

    /// Copies the two planes of `frame`, an NV12, P010, NV24 or P410 Vulkan picture of the planes'
    /// size, depth and chroma (or the one image of a mapped 4:4:4 VAAPI picture when
    /// `interleaved`), into the plane images, on SDL's queue ahead of SDL's next submission
    /// (`renderer` is flushed first, so nothing SDL recorded before reads the new picture). The
    /// picture is the decoder's again once the copy is done, which its semaphore tells FFmpeg.
    /// FFmpeg's images are shared by every queue family it was given (or made in SDL's alone), so
    /// no ownership moves; an imported one (a mapped VAAPI picture, `VaapiMap`) is acquired from
    /// outside Vulkan, released back to it after the copy (`release`), and kept until its copy is
    /// done; an image owned by another family is refused.
    ///
    /// # Safety
    /// `frame` must be a live Vulkan AVFrame made with `device_context` on this device, and
    /// `renderer` the live renderer of the planes' device, on its thread.
    pub unsafe fn copy(
        &mut self,
        renderer: *mut SDL_Renderer,
        frame: *const AVFrame,
    ) -> Result<(), String> {
        let started = std::time::Instant::now();
        // SAFETY: Caller guarantees `frame` is a live Vulkan AVFrame and `renderer` is the live renderer of `self`'s device.
        let copied = unsafe { self.copy_picture(renderer, frame) };
        self.stages.add(0, started);
        if copied.is_ok() {
            self.stages.commit();
        } else {
            self.stages.reset();
        }
        copied
    }

    /// Whether this presenter allocated GPU copy-plane images and command slots (`false` for
    /// [`Self::sampled_only`] native Vulkan presenters).
    pub fn has_copy_planes(&self) -> bool {
        !self.images.is_empty() && !self.slots.is_empty()
    }

    /// `copy`, untimed.
    unsafe fn copy_picture(
        &mut self,
        renderer: *mut SDL_Renderer,
        frame: *const AVFrame,
    ) -> Result<(), String> {
        // SAFETY: Caller guarantees `frame` and `renderer` satisfy `copy`'s safety contract.
        unsafe {
            if self.images.is_empty() || self.slots.is_empty() {
                return Err("copy planes were not allocated for this sampled-only Vulkan presenter".into());
            }
            let frames_ref = (*frame).hw_frames_ctx;
            let source = (*frame).data[0].cast::<VkFrame>();
            if frames_ref.is_null() || source.is_null() {
                return Err("the picture has no Vulkan frame".into());
            }
            // A copy overwrites the planes: the sampled picture's draws are done and it is given back first.
            #[cfg(target_os = "linux")]
            if !self.end_sampling() {
                return Err("the sampled VA-API pictures could not be given back".into());
            }
            let wanted = if self.interleaved {
                interleaved_sw_format(self.ten_bit)
            } else {
                picture_sw_format(self.ten_bit, self.chroma444)
            };
            if sw_format(frame) != wanted {
                return Err(format!(
                    "the picture's format {} is not the planes' format {wanted}",
                    sw_format(frame)
                ));
            }
            let now = frame_now(source);
            let sources = if now.img[1] == vk::Image::null() {
                1
            } else {
                2
            };
            if let Some(&family) = now.queue_family[..sources]
                .iter()
                .find(|&&family| !copy_family_allowed(family, self.family))
            {
                return Err(format!("the picture is owned by queue family {family}, not shared with the renderer's ({})", self.family));
            }
            let frames = (*frames_ref).data.cast::<AVHWFramesContext>();
            let vulkan_frames = &*(*frames).hwctx.cast::<FramesContext>();
            let (Some(lock_frame), Some(unlock_frame)) =
                (vulkan_frames.lock_frame, vulkan_frames.unlock_frame)
            else {
                return Err("FFmpeg's Vulkan frames context has no frame lock".into());
            };
            if !SDL_FlushRenderer(renderer) {
                return Err(format!(
                    "the renderer cannot be flushed before the copy: {}",
                    crate::sdl::error()
                ));
            }
            // Mapped pictures whose copies are done go back to the decoder.
            let device = &self.device;
            let slots = &self.slots;
            self.held.drop_finished(|slot| device.get_fence_status(slots[slot].1) == Ok(true));
            #[cfg(test)]
            let used_slot = self.next;
            let (commands, fence) = self.slots[self.next];
            match self.device.wait_for_fences(&[fence], true, COPY_WAIT.as_nanos() as u64) {
                Ok(()) => {}
                Err(vk::Result::TIMEOUT) => {
                    return Err(format!("an earlier picture's copy did not finish within {COPY_WAIT:?}: the Vulkan device may be hung or lost"))
                }
                Err(e) => return Err(format!("waiting for an earlier picture's copy failed ({e})")),
            }
            self.device
                .reset_command_buffer(commands, vk::CommandBufferResetFlags::empty())
                .map_err(|e| format!("the copy's command buffer cannot be reset ({e})"))?;
            drop(self.held.take(self.next));
            let imported = mapped_frames(&*(*frames_ref).data.cast::<AVHWFramesContext>());
            lock_frame(frames, source);
            let result = self.record_and_submit(commands, fence, &mut frame_fields(source));
            unlock_frame(frames, source);
            // Test builds: hash the copy's destination planes before the draw that follows
            // `copy` reads them (`diagnostic_dst_planes`).
            #[cfg(test)]
            if result.is_ok() {
                self.diagnostic_dst_planes(used_slot);
            }
            if result.is_ok() {
                if imported {
                    let clone = av_frame_clone(frame);
                    if clone.is_null() {
                        // Freed with the presenter's reference instead, which waits for the copy.
                        eprintln!("nightjar: a mapped VAAPI picture cannot be kept for its copy (out of memory); it is freed after the copy instead");
                    } else {
                        drop(self.held.hold(self.next, HeldFrame(clone)));
                    }
                }
                self.next = (self.next + 1) % self.slots.len();
            }
            result
        }
    }

    /// Under the frame's lock: waits for the picture's semaphores, copies and signals them one
    /// higher, with the layout the copy leaves its images in.
    unsafe fn record_and_submit(
        &mut self,
        commands: vk::CommandBuffer,
        fence: vk::Fence,
        source: &mut Frame,
    ) -> Result<(), String> {
        // SAFETY: Caller holds the frame lock on `source` and owns `commands`/`fence`.
        unsafe {
            let device = &self.device;
            // One multi-plane image, or one image per plane (`AV_VK_FRAME_FLAG_DISABLE_MULTIPLANE`).
            let separate = source.img[1] != vk::Image::null();
            let sources = if separate { 2 } else { 1 };
            let range = |aspect| vk::ImageSubresourceRange {
                aspect_mask: aspect,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            device
                .begin_command_buffer(
                    commands,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(|e| format!("the copy cannot be recorded ({e})"))?;
            let family = self.family;
            // Imported images (VA-API's surfaces) go back to their external/foreign owner after the copy.
            let mut external = [None; 2];
            for (index, slot) in external.iter_mut().enumerate().take(sources) {
                let qf = source.queue_family[index];
                if is_external_queue_family(qf) {
                    *slot = Some(qf);
                }
            }
            self.before.clear();
            self.before.extend((0..sources)
                .map(|index| {
                    let (old_layout, from, to) =
                        acquire(source.queue_family[index], source.layout[index], family);
                    let src_access = source.access.get(index);
                    let src_stage = acquire_stage(src_access);
                    vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(src_stage)
                        .src_access_mask(src_access)
                        .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                        .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                        .old_layout(old_layout)
                        .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                        .src_queue_family_index(from)
                        .dst_queue_family_index(to)
                        .image(source.img[index])
                        .subresource_range(range(vk::ImageAspectFlags::COLOR))
                }));
            // The planes' old contents go; the copy waits for SDL's reads of them before it.
            self.before.extend(self.images.iter().map(|&(image, _)| {
                vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(range(vk::ImageAspectFlags::COLOR))
            }));
            // Presenter trace (test builds): the bound source images and the acquire
            // barriers the copy actually submits — handle, claimed old layout and queue
            // families against the import's own stored state, so the NUC log can tell a
            // presenter reading a different image (or claiming a different layout) from
            // its diagnostic copy from one reading the same image the same way and still
            // getting black.
            #[cfg(test)]
            for barrier in self.before.iter().take(sources) {
                eprintln!(
                    "nightjar-diag: presenter copy acquire barrier: image {:#x} old_layout={} new_layout={} src_stage={:#x} dst_stage={:#x} src_access={:#x} dst_access={:#x} src_qf={} dst_qf={} aspect={:#x}",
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
            device.cmd_pipeline_barrier2(
                commands,
                &vk::DependencyInfo::default().image_memory_barriers(&self.before),
            );
            for plane in 0..self.plane_count() {
                let (width, height) = self.plane_size(plane);
                let (image, aspect) = if separate || self.interleaved {
                    (source.img[plane], vk::ImageAspectFlags::COLOR)
                } else {
                    (source.img[0], src_copy_aspect(separate, self.interleaved, plane))
                };
                let region = copy_region(aspect, width, height);
                #[cfg(test)]
                eprintln!(
                    "nightjar-diag: presenter plane copy {plane}: src image {:#x} -> dst plane image {:#x} extent {width}x{height} aspect {:#x} src_offset=({},{},{}) dst_offset=({},{},{}) separate={separate}",
                    image.as_raw(),
                    self.images[plane].0.as_raw(),
                    aspect.as_raw(),
                    region.src_offset.x,
                    region.src_offset.y,
                    region.src_offset.z,
                    region.dst_offset.x,
                    region.dst_offset.y,
                    region.dst_offset.z,
                );
                device.cmd_copy_image(
                    commands,
                    image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    self.images[plane].0,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[region],
                );
            }
            self.after.clear();
            self.after.extend(self
                .images
                .iter()
                .map(|&(image, _)| {
                    vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::COPY)
                        .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                        .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                        .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                        .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                        .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(image)
                        .subresource_range(range(vk::ImageAspectFlags::COLOR))
                }));
            self.after.extend((0..sources).filter_map(|index| {
                external[index].map(|ext_qf| release(source.img[index], family, ext_qf))
            }));
            device.cmd_pipeline_barrier2(
                commands,
                &vk::DependencyInfo::default().image_memory_barriers(&self.after),
            );
            device
                .end_command_buffer(commands)
                .map_err(|e| format!("the copy cannot be recorded ({e})"))?;

            self.waits.clear();
            self.waits.extend((0..sources).map(|index| {
                // External imports emit an acquire QFOT barrier at `ALL_COMMANDS`; match that stage
                // on the wait semaphore as well as on the release signal below.
                let stage = if external[index].is_some() {
                    vk::PipelineStageFlags2::ALL_COMMANDS
                } else {
                    vk::PipelineStageFlags2::COPY
                };
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(source.sem[index])
                    .value(source.sem_value[index])
                    .stage_mask(stage)
            }));
            self.signals.clear();
            self.signals.extend((0..sources).map(|index| {
                // External imports emit `release()` with `dst_stage_mask = NONE`; signal at
                // `ALL_COMMANDS` so the QFOT/layout release finishes before VA-API unblocks.
                let stage = if external[index].is_some() {
                    vk::PipelineStageFlags2::ALL_COMMANDS
                } else {
                    vk::PipelineStageFlags2::COPY
                };
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(source.sem[index])
                    .value(source.sem_value[index] + 1)
                    .stage_mask(stage)
            }));
            let buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(commands)];
            let submit = vk::SubmitInfo2::default()
                .wait_semaphore_infos(&self.waits)
                .command_buffer_infos(&buffers)
                .signal_semaphore_infos(&self.signals);
            device
                .reset_fences(&[fence])
                .map_err(|e| format!("the copy's fence cannot be reset ({e})"))?;
            SDL_LockMutex(self.lock);
            let submitted = device.queue_submit2(self.queue, &[submit], fence);
            SDL_UnlockMutex(self.lock);
            if let Err(e) = submitted {
                // Never submitted: the fence stays unsignalled, so the slot's next wait would time
                // out; signal it with an empty submission instead of leaving it.
                SDL_LockMutex(self.lock);
                let _ = device.queue_submit2(self.queue, &[], fence);
                SDL_UnlockMutex(self.lock);
                return Err(format!("the copy cannot be submitted ({e})"));
            }
            for index in 0..sources {
                source.sem_value[index] += 1;
                let (layout, owner) = after_copy(source.queue_family[index]);
                source.layout[index] = layout;
                source.queue_family[index] = owner;
                source.access.set(index, vk::AccessFlags::empty());
            }
            Ok(())
        }
    }

    /// Test-only diagnostic: `slot`'s copy has executed (its fence is waited here) and the
    /// draw that follows `copy` has not run yet, so copying each destination plane image
    /// (`Planes.images`, the separate R8/R8G8 textures the plane shader draws) to a tightly
    /// packed host buffer and hashing it (`diagnostic_hash`, the software planes' hash
    /// `stream::vulkan_tests_unix` prints) with its nonzero count convicts the stage where
    /// a mapped picture is lost: destination plane 0 equal to the software plane 0 with a
    /// black presented picture is the draw's binding, a black destination is this copy
    /// (regions, aspects or barriers), and plane 1 alone garbled is the chroma copy. The
    /// destination is left in `SHADER_READ_ONLY_OPTIMAL`, as the copy left it, and the
    /// source picture and its semaphores are untouched, so the draw after it is unaffected.
    /// Never fails the copy: errors print and the copy stands.
    #[cfg(test)]
    fn diagnostic_dst_planes(&self, slot: usize) {
        // SAFETY: `slot` is a copy slot of this device; its fence was signalled by the
        // copy just submitted from it.
        let waited = unsafe { self.device.wait_for_fences(&[self.slots[slot].1], true, COPY_WAIT.as_nanos() as u64) };
        if let Err(error) = waited {
            eprintln!("nightjar-diag: presenter dst diagnostic: slot {slot}'s copy fence cannot be waited ({error})");
            return;
        }
        eprintln!("nightjar-diag: presenter dst diagnostic: slot {slot} copy executed, destination planes before the draw (dst plane hash == software plane hash: copy correct, draw/binding convicted; dst black: copy convicted; dst plane 1 alone garbled: chroma copy convicted):");
        for plane in 0..self.plane_count() {
            match self.diagnostic_dst_plane(plane) {
                Ok(bytes) => {
                    let (image, _) = self.images[plane];
                    eprintln!(
                        "nightjar-diag: presenter dst plane {plane}: image {:#x} texture {:p} extent {:?} hash {:#018x} nonzero={}/{} first128={}",
                        image.as_raw(),
                        self.textures[plane],
                        self.plane_size(plane),
                        diagnostic_hash(&bytes),
                        bytes.iter().filter(|&&byte| byte != 0).count(),
                        bytes.len(),
                        diagnostic_hex(&bytes),
                    );
                }
                Err(error) => eprintln!("nightjar-diag: presenter dst plane {plane}: cannot be copied to host memory: {error}"),
            }
        }
    }

    /// Test-only: destination plane `plane` of `Planes::copy` copied to a tightly packed
    /// host buffer (its tight rows, samples as the plane image holds them), restoring the
    /// image to `SHADER_READ_ONLY_OPTIMAL` afterwards (`diagnostic_dst_planes`).
    #[cfg(test)]
    fn diagnostic_dst_plane(&self, plane: usize) -> Result<Vec<u8>, String> {
        // SAFETY: `self` is a live `Planes` of `self.gpu`'s device, on its thread; nothing
        // else uses the plane images here (the copy that filled them is fence-done and the
        // draw that samples them has not been recorded yet).
        unsafe {
            let sdl = SdlVulkan::of_device(self.gpu)?;
            let instance = ash::Instance::load(
                &ash::StaticFn {
                    get_instance_proc_addr: zero_copy::get_instance_proc_addr()?,
                },
                sdl.instance,
            );
            let (width, height) = self.plane_size(plane);
            let texel = diagnostic_texel_bytes(self.vk_format(plane));
            if texel == 0 {
                return Err(format!("plane {plane}'s format {} has no known texel size", self.vk_format(plane).as_raw()));
            }
            let size = (width as usize)
                .checked_mul(height as usize)
                .and_then(|texels| texels.checked_mul(texel))
                .ok_or_else(|| format!("plane {plane}'s destination size overflows"))?;
            let image = self.images[plane].0;
            let memory_types = instance.get_physical_device_memory_properties(sdl.physical_device);
            let pool = self
                .device
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default().queue_family_index(self.family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                    None,
                )
                .map_err(|e| format!("a diagnostic command pool cannot be created ({e})"))?;
            let commands = self
                .device
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default().command_pool(pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1),
                )
                .map_err(|e| format!("a diagnostic command buffer cannot be allocated ({e})"))?[0];
            let fence = self
                .device
                .create_fence(&vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None)
                .map_err(|e| format!("a diagnostic fence cannot be created ({e})"))?;
            let buffer = self
                .device
                .create_buffer(
                    &vk::BufferCreateInfo::default().size(size as u64).usage(vk::BufferUsageFlags::TRANSFER_DST).sharing_mode(vk::SharingMode::EXCLUSIVE),
                    None,
                )
                .map_err(|e| format!("a diagnostic staging buffer cannot be created ({e})"))?;
            let requirements = self.device.get_buffer_memory_requirements(buffer);
            let usable = |index: &usize| requirements.memory_type_bits & (1 << index) != 0;
            let kind = (0..memory_types.memory_type_count as usize)
                .filter(usable)
                .find(|&index| {
                    memory_types.memory_types[index]
                        .property_flags
                        .contains(vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)
                })
                .ok_or("no host-visible coherent memory type holds the diagnostic staging buffer")?;
            let memory = self
                .device
                .allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(requirements.size).memory_type_index(kind as u32), None)
                .map_err(|e| format!("diagnostic staging memory cannot be allocated ({e})"))?;
            self.device.bind_buffer_memory(buffer, memory, 0).map_err(|e| format!("diagnostic staging memory cannot be bound ({e})"))?;
            let range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            self.device.wait_for_fences(&[fence], true, COPY_WAIT.as_nanos() as u64).map_err(|e| format!("waiting for the diagnostic fence failed ({e})"))?;
            self.device.reset_fences(&[fence]).map_err(|e| format!("the diagnostic fence cannot be reset ({e})"))?;
            self.device.reset_command_buffer(commands, vk::CommandBufferResetFlags::empty()).map_err(|e| format!("the diagnostic command buffer cannot be reset ({e})"))?;
            self.device
                .begin_command_buffer(commands, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))
                .map_err(|e| format!("the diagnostic command buffer cannot be begun ({e})"))?;
            self.device.cmd_pipeline_barrier2(
                commands,
                &vk::DependencyInfo::default().image_memory_barriers(&[vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                    .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(range)]),
            );
            self.device.cmd_copy_image_to_buffer(
                commands,
                image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer,
                &[vk::BufferImageCopy::default()
                    .image_subresource(vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    })
                    .image_extent(vk::Extent3D { width, height, depth: 1 })],
            );
            self.device.cmd_pipeline_barrier2(
                commands,
                &vk::DependencyInfo::default().image_memory_barriers(&[vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COPY)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_READ)
                    .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(range)]),
            );
            self.device.end_command_buffer(commands).map_err(|e| format!("the diagnostic command buffer cannot be ended ({e})"))?;
            let buffers = [commands];
            let submit = vk::SubmitInfo::default().command_buffers(&buffers);
            SDL_LockMutex(self.lock);
            let submitted = self.device.queue_submit(self.queue, &[submit], fence);
            SDL_UnlockMutex(self.lock);
            submitted.map_err(|e| format!("the diagnostic copy cannot be submitted ({e})"))?;
            self.device.wait_for_fences(&[fence], true, COPY_WAIT.as_nanos() as u64).map_err(|e| format!("the diagnostic copy did not finish ({e})"))?;
            let mapped = self.device.map_memory(memory, 0, size as u64, vk::MemoryMapFlags::empty()).map_err(|e| format!("diagnostic staging memory cannot be mapped ({e})"))?;
            let bytes = std::slice::from_raw_parts(mapped.cast::<u8>(), size).to_vec();
            self.device.unmap_memory(memory);
            self.device.free_memory(memory, None);
            self.device.destroy_buffer(buffer, None);
            self.device.destroy_fence(fence, None);
            self.device.destroy_command_pool(pool, None);
            Ok(bytes)
        }
    }
}

impl Drop for Planes {
    fn drop(&mut self) {
        if self.stages.frames() >= crate::stream::stage_times::SUMMARY_FRAMES
            && let Some(summary) = self.stages.summary() {
                eprintln!("nightjar: Vulkan plane copy stages {summary} (CPU time)");
            }
        // SAFETY: Handles made in `new`; nothing is freed while the GPU may still use it.
        unsafe {
            #[cfg(target_os = "linux")]
            self.release_wrapped();
            for texture in self
                .textures
                .into_iter()
                .filter(|texture| !texture.is_null())
            {
                SDL_ReleaseGPUTexture(self.gpu, texture);
            }
            let fences: Vec<vk::Fence> = self.slots.iter().map(|&(_, fence)| fence).collect();
            // SDL destroys a texture's views once its last command is done, and the images must
            // outlive them; the copies must be done too.
            let idle = SDL_WaitForGPUIdle(self.gpu);
            let copied = fences.is_empty()
                || self
                    .device
                    .wait_for_fences(&fences, true, COPY_WAIT.as_nanos() as u64)
                    .is_ok();
            #[cfg(target_os = "linux")]
            self.drop_wrapped(idle && copied);
            if !idle || !copied {
                eprintln!(
                    "nightjar: the GPU did not finish with the Vulkan video planes ({}), so their images stay allocated",
                    crate::sdl::error()
                );
                return;
            }
            // The copies are done: the mapped pictures go back.
            drop(self.held.drain());
            for &(image, memory) in &self.images {
                self.device.destroy_image(image, None);
                if memory != vk::DeviceMemory::null() {
                    self.device.free_memory(memory, None);
                }
            }
            for fence in fences {
                self.device.destroy_fence(fence, None);
            }
            if self.pool != vk::CommandPool::null() {
                self.device.destroy_command_pool(self.pool, None);
            }
        }
    }
}

/// Test-only: FNV-1a over `bytes`, the hash `stream::vulkan_tests_unix` prints for the
/// software planes (`row_hash` there), so a destination hash compares directly with the
/// software plane's.
#[cfg(test)]
fn diagnostic_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Test-only: the first 128 bytes of `bytes` as hex, for the destination diagnostic lines.
#[cfg(test)]
fn diagnostic_hex(bytes: &[u8]) -> String {
    bytes.iter().take(128).map(|byte| format!("{byte:02x}")).collect()
}

/// Test-only: bytes a texel of a presenter plane format occupies in the tightly packed
/// host copy (`diagnostic_dst_plane`); 0 for a format no plane image takes.
#[cfg(test)]
fn diagnostic_texel_bytes(format: vk::Format) -> usize {
    match format {
        vk::Format::R8_UNORM => 1,
        vk::Format::R8G8_UNORM | vk::Format::R16_UNORM => 2,
        vk::Format::R16G16_UNORM | vk::Format::R8G8B8A8_UNORM | vk::Format::A2B10G10R10_UNORM_PACK32 => 4,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The copy's source-aspect decision by source shape: the mapped VA-API import and the
    /// Vulkan-video picture are the one combined multi-planar image (`PLANE_0`/`PLANE_1`),
    /// separate per-plane images and the interleaved 4:4:4 image are `COLOR` each.
    #[test]
    fn copy_aspects_follow_the_source_image_shape() {
        assert_eq!(src_copy_aspect(false, false, 0).as_raw(), vk::ImageAspectFlags::PLANE_0.as_raw(), "combined luma");
        assert_eq!(src_copy_aspect(false, false, 1).as_raw(), vk::ImageAspectFlags::PLANE_1.as_raw(), "combined chroma");
        assert_eq!(src_copy_aspect(true, false, 0).as_raw(), vk::ImageAspectFlags::COLOR.as_raw(), "separate luma image");
        assert_eq!(src_copy_aspect(true, false, 1).as_raw(), vk::ImageAspectFlags::COLOR.as_raw(), "separate chroma image");
        assert_eq!(src_copy_aspect(false, true, 0).as_raw(), vk::ImageAspectFlags::COLOR.as_raw(), "interleaved image");
    }

    /// The copy region covers the plane's own extent at the origin: source aspect as
    /// decided, destination always `COLOR` (the separate plane images), mip 0, layer 0.
    /// The NUC shape (128x128 NV12): luma full-size, chroma half-size.
    #[test]
    fn copy_region_covers_the_plane_at_the_origin_into_color() {
        let chroma = copy_region(src_copy_aspect(false, false, 1), 64, 64);
        assert_eq!(chroma.src_subresource.aspect_mask.as_raw(), vk::ImageAspectFlags::PLANE_1.as_raw());
        assert_eq!(chroma.dst_subresource.aspect_mask.as_raw(), vk::ImageAspectFlags::COLOR.as_raw());
        assert_eq!((chroma.src_offset.x, chroma.src_offset.y, chroma.src_offset.z), (0, 0, 0));
        assert_eq!((chroma.dst_offset.x, chroma.dst_offset.y, chroma.dst_offset.z), (0, 0, 0));
        assert_eq!((chroma.extent.width, chroma.extent.height, chroma.extent.depth), (64, 64, 1));
        assert_eq!(
            (chroma.src_subresource.mip_level, chroma.src_subresource.base_array_layer, chroma.src_subresource.layer_count),
            (0, 0, 1)
        );
        assert_eq!(
            (chroma.dst_subresource.mip_level, chroma.dst_subresource.base_array_layer, chroma.dst_subresource.layer_count),
            (0, 0, 1)
        );
        let luma = copy_region(src_copy_aspect(false, false, 0), 128, 128);
        assert_eq!(luma.src_subresource.aspect_mask.as_raw(), vk::ImageAspectFlags::PLANE_0.as_raw());
        assert_eq!((luma.extent.width, luma.extent.height), (128, 128));
        let separate = copy_region(src_copy_aspect(true, false, 1), 64, 64);
        assert_eq!(separate.src_subresource.aspect_mask.as_raw(), vk::ImageAspectFlags::COLOR.as_raw());
        assert_eq!((separate.extent.width, separate.extent.height), (64, 64));
    }

    /// The destination diagnostic's hash is FNV-1a, the software planes' hash in
    /// `stream::vulkan_tests_unix` (`row_hash`): known vectors, so the two stay comparable.
    #[test]
    fn diagnostic_hash_is_fnv1a() {
        assert_eq!(diagnostic_hash(&[]), 0xcbf2_9ce4_8422_2325);
        assert_eq!(diagnostic_hash(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    /// The plane formats' texel sizes in the tightly packed destination copy.
    #[test]
    fn diagnostic_texel_bytes_cover_the_plane_formats() {
        assert_eq!(diagnostic_texel_bytes(vk::Format::R8_UNORM), 1);
        assert_eq!(diagnostic_texel_bytes(vk::Format::R8G8_UNORM), 2);
        assert_eq!(diagnostic_texel_bytes(vk::Format::R16_UNORM), 2);
        assert_eq!(diagnostic_texel_bytes(vk::Format::R16G16_UNORM), 4);
        assert_eq!(diagnostic_texel_bytes(vk::Format::R8G8B8A8_UNORM), 4);
        assert_eq!(diagnostic_texel_bytes(vk::Format::A2B10G10R10_UNORM_PACK32), 4);
        assert_eq!(diagnostic_texel_bytes(vk::Format::R32_UINT), 0, "no plane image takes this format");
    }

    #[test]
    fn copy_accepts_ignored_renderer_external_and_foreign_queue_families() {
        assert!(copy_family_allowed(vk::QUEUE_FAMILY_IGNORED, 3));
        assert!(copy_family_allowed(3, 3));
        assert!(copy_family_allowed(vk::QUEUE_FAMILY_EXTERNAL, 3));
        assert!(copy_family_allowed(vk::QUEUE_FAMILY_FOREIGN_EXT, 3));
        assert!(!copy_family_allowed(7, 3));
    }
}
