//! Draws the GPU decoder's planes through SDL's GPU renderer (brief G3, Linux).
//!
//! The planes the SDK decoded sit in images on the renderer's own device (`zero_copy.rs`) or in
//! CPU buffers (`gpu_planes::Lease`). This pass draws a full-target rectangle with
//! `pyrowave-planes.spv`, the `planes` entry of pyrowave.hlsl, which converts the planes to the
//! same linear RGB as the CPU path. Images are sampled in place: each plane set is wrapped as
//! three SDL sampler textures with a render state of its own, the presenter holds the shown
//! picture's set (`gpu_planes::Handover`) in SHADER_READ_ONLY_OPTIMAL and gives it back, in
//! GENERAL with the reuse value signalled behind the last draw that read it, when the next picture
//! replaces it. With `NIGHTJAR_PYROWAVE_SAMPLE_PLANES=0` (`PlaneHandoff::Copy`) the images are
//! copied on the GPU into three persistent R8 or R16 UNORM textures of the pass instead and the
//! set goes back behind the copy, as before; CPU buffers are always uploaded into those textures.
//! Nothing here waits for the GPU: the layout changes, copies and draws are ordered by the
//! renderer's own queue.

use std::collections::VecDeque;
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sdl3_sys::everything::*;

use super::gpu_planes::{Handover, Lease, Planes, SetGpu};
use super::pyrowave_sdk::GpuConfig;
use super::pyrowave_sdk::zero_copy::{PlaneHandoff, SharedImages, TEXTURE_IMAGE_PROPERTY};
use super::stage_times::Stages;

mod fill;
#[cfg(test)]
use fill::high_bit_planes;
use fill::{fill_planes, fill_semi_planar, semi_planar};

mod direct;
#[cfg(target_os = "linux")]
mod moved;
#[cfg(test)]
use direct::{
    DIRECT_FLAG, GAMMA22_TARGET_FLAG, MASK_ROW_BYTES, PQ_TARGET_FLAG, SRGB_TARGET_FLAG,
    direct_uniforms,
};
pub use direct::{SdlLook, Uniforms};

fn device_of(renderer: *mut SDL_Renderer) -> *mut SDL_GPUDevice {
    crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER).cast()
}

fn plane_format(ten_bit: bool) -> SDL_GPUTextureFormat {
    if ten_bit {
        SDL_GPU_TEXTUREFORMAT_R16_UNORM
    } else {
        SDL_GPU_TEXTUREFORMAT_R8_UNORM
    }
}

fn chroma_format(ten_bit: bool) -> SDL_GPUTextureFormat {
    if ten_bit {
        SDL_GPU_TEXTUREFORMAT_R16G16_UNORM
    } else {
        SDL_GPU_TEXTUREFORMAT_R8G8_UNORM
    }
}

/// # Safety
/// `device` must be a live GPU device of the calling thread's renderer.
unsafe fn create_shader(device: *mut SDL_GPUDevice) -> *mut SDL_GPUShader {
    // SAFETY: Caller guarantees `device` is a live GPU device on its renderer's thread.
    unsafe { SDL_CreateGPUShader(device, &super::shader::Shader::Planes.info()) }
}

pub struct PlanesPass {
    renderer: *mut SDL_Renderer,
    device: *mut SDL_GPUDevice,
    shader: *mut SDL_GPUShader,
    sampler: *mut SDL_GPUSampler,
    textures: [*mut SDL_GPUTexture; 3],
    transfer: *mut SDL_GPUTransferBuffer,
    /// The render state drawing `textures` (null when the pass samples the decoder's images).
    state: *mut SDL_GPURenderState,
    /// The plane textures `state` draws (`bind`).
    bound: [*mut SDL_GPUTexture; 3],
    /// The width and height of each plane texture.
    sizes: [(u32, u32); 3],
    sample_bytes: usize,
    /// Two-plane NV12/P010 upload (`R8`/`R16` luma + `R8G8`/`R16G16` interleaved chroma, shader flag 256).
    semi_planar: bool,
    /// The decoder's images wrapped as textures of this device, per plane set, for the planes
    /// they belong to.
    wrapped: Option<Wrapped>,
    /// The set the shown picture is sampled from, in place (`PlaneHandoff::Sample`).
    handover: Handover<Lease>,
    #[cfg(pyrowave_metal)]
    metal_held: Option<Lease>,
    /// The render states drawing the wrapped images of VA-API pictures sampled in place
    /// (`vulkan_video::Planes::sample`), by their luma texture, made on first use, with the
    /// textures they draw. The textures belong to the presenter's planes, which outlive the pass.
    sampled_states:
        std::collections::HashMap<usize, (*mut SDL_GPURenderState, [*mut SDL_GPUTexture; 3])>,
    /// The state of the picture sampled last, which the next draw uses; null: the planes' copies.
    sampled_active: *mut SDL_GPURenderState,
    /// Frame generation's predicted picture, drawn in place of the shown one.
    #[cfg(target_os = "linux")]
    moved: Option<moved::Moved>,
    /// Last fragment uniforms uploaded per live `SDL_GPURenderState` (keyed by pointer, bitwise
    /// equality) so unchanged frames skip SDL's per-call uniform allocation/copy. Cleared whenever
    /// any render state is destroyed or recreated.
    last_uniforms: std::collections::HashMap<usize, direct::UniformsBits>,
    /// Frame Warp's HUD mask (`hudMask`, the fourth sampler slot), `MASK_ROW_BYTES` by
    /// `MASK_ROWS` R8 texels, made with the first mask a draw shifts with (`upload_mask`);
    /// null until then, the luma plane standing in.
    mask: *mut SDL_GPUTexture,
    /// The HUD the mask texture holds.
    mask_made: Option<Arc<super::frame_warp::Hud>>,
    /// A mask could not be made or uploaded (said once): the HUD moves with the picture.
    mask_failed: bool,
    /// Non-blocking lagging-semaphore liveness tracker for PyroWave decode timelines.
    decode_watchdog: DecodeWatchdog,
}

#[derive(Default)]
struct DecodeWatchdog {
    pending: VecDeque<(u64, Instant)>,
}

impl DecodeWatchdog {
    fn clear(&mut self) {
        self.pending.clear();
    }

    fn check_and_track(
        &mut self,
        completed: u64,
        value: u64,
        deadline: Duration,
        now: Instant,
    ) -> Option<(u64, Duration)> {
        while self
            .pending
            .front()
            .is_some_and(|&(pending_value, _)| pending_value <= completed)
        {
            self.pending.pop_front();
        }
        if let Some(&(oldest_value, oldest_at)) = self.pending.front() {
            let elapsed = now.saturating_duration_since(oldest_at);
            if elapsed > deadline {
                return Some((oldest_value, elapsed));
            }
        }
        if value > completed
            && self.pending.len() < 1024
            && self
                .pending
                .back()
                .is_none_or(|&(last_value, _)| value > last_value)
        {
            self.pending.push_back((value, now));
        }
        None
    }
}

/// The decoder's plane images as SDL textures of the pass's device.
struct Wrapped {
    planes: Arc<Planes>,
    /// Per set, its three planes.
    sets: Vec<[*mut SDL_GPUTexture; 3]>,
    /// Sampling in place: per set, the render state drawing it (empty when the pass copies).
    states: Vec<*mut SDL_GPURenderState>,
}

/// The renderer's queue as `Handover` uses it, for the sets of `images`.
struct Sets<'a> {
    renderer: *mut SDL_Renderer,
    images: &'a SharedImages,
    decode_value: u64,
}

impl SetGpu for Sets<'_> {
    fn flush(&mut self) -> Result<(), String> {
        // SAFETY: The pass's live renderer, on its thread.
        if unsafe { SDL_FlushRenderer(self.renderer) } {
            Ok(())
        } else {
            Err(format!(
                "the renderer cannot flush: {}",
                crate::sdl::error()
            ))
        }
    }

    fn sampled(&mut self, set: usize) -> Result<(), String> {
        self.images.sampled(set, self.decode_value)
    }

    fn returned(&mut self, set: usize) -> Result<u64, String> {
        self.images.returned(set)
    }
}

impl PlanesPass {
    /// Whether the plane shader can be built on `device`, for a probe.
    ///
    /// # Safety
    /// `device` must be the live `SDL_GPUDevice` of a renderer, used on its own thread.
    pub unsafe fn compiles(device: *mut SDL_GPUDevice, ten_bit: bool) -> Result<(), String> {
        if device.is_null() {
            return Err("PyroWave GPU decoding needs the SDL GPU renderer".to_owned());
        }
        // SAFETY: Caller guarantees `device` is a live SDL_GPUDevice on its own thread.
        unsafe {
            if !SDL_GPUTextureSupportsFormat(
                device,
                plane_format(ten_bit),
                SDL_GPU_TEXTURETYPE_2D,
                SDL_GPU_TEXTUREUSAGE_SAMPLER,
            ) {
                return Err(format!(
                    "the GPU renderer cannot sample {} planes",
                    if ten_bit { "R16" } else { "R8" }
                ));
            }
            let shader = create_shader(device);
            if shader.is_null() {
                return Err(format!(
                    "the PyroWave plane shader does not load: {}",
                    crate::sdl::error()
                ));
            }
            SDL_ReleaseGPUShader(device, shader);
        }
        Ok(())
    }

    /// The pass for planes shaped like `config`, drawing on `renderer`'s GPU device.
    ///
    /// # Safety
    /// `renderer` must be the live SDL GPU renderer of the calling thread.
    pub unsafe fn new(renderer: *mut SDL_Renderer, config: GpuConfig) -> Result<Self, String> {
        // SAFETY: Caller guarantees `renderer` is live on the calling thread.
        unsafe {
            Self::with_planes(
                renderer,
                [0, 1, 2].map(|plane| config.plane_size(plane)),
                config.ten_bit,
            )
        }
    }

    /// The pass for the decoder's `planes`: one without plane textures of its own when it samples
    /// the decoder's images in place, else `new`.
    ///
    /// # Safety
    /// As `new`.
    pub unsafe fn for_planes(renderer: *mut SDL_Renderer, planes: &Planes) -> Result<Self, String> {
        let config = planes.config();
        // SAFETY: Caller guarantees `renderer` is live on the calling thread.
        unsafe {
            if !samples_in_place(planes) {
                return Self::new(renderer, config);
            }
            Self::shader_only(
                renderer,
                [0, 1, 2].map(|plane| config.plane_size(plane)),
                if config.ten_bit { 2 } else { 1 },
            )
        }
    }

    /// Whether the pass reads `planes` the way it was made for (`for_planes`): in place, or from
    /// its own textures.
    pub fn suits(&self, planes: &Planes) -> bool {
        #[cfg(pyrowave_metal)]
        if let Some(held) = &self.metal_held {
            return std::ptr::eq(held.planes().as_ref(), planes);
        }
        samples_in_place(planes) == self.textures[0].is_null()
    }

    /// The pass for software-decoded planar pictures shaped like `layout`.
    ///
    /// # Safety
    /// `renderer` must be the live SDL GPU renderer of the calling thread.
    pub unsafe fn for_frames(
        renderer: *mut SDL_Renderer,
        layout: crate::media::PlanarLayout,
    ) -> Result<Self, String> {
        // SAFETY: Caller guarantees `renderer` is live on the calling thread.
        unsafe {
            Self::with_planes(
                renderer,
                [0, 1, 2].map(|plane| layout.plane_size(plane)),
                layout.ten_bit,
            )
        }
    }

    /// The pass for semi-planar NV12/P010 pictures: uploads luma (`R8`/`R16`) and interleaved
    /// chroma (`R8G8`/`R16G16`) directly without CPU shifts or UV deinterleaving (shader flag 256).
    ///
    /// # Safety
    /// `renderer` must be the live SDL GPU renderer of the calling thread.
    pub unsafe fn for_semi_planar(
        renderer: *mut SDL_Renderer,
        layout: crate::media::PlanarLayout,
    ) -> Result<Self, String> {
        let sizes = [layout.plane_size(0), layout.plane_size(1), (0, 0)];
        // SAFETY: Caller guarantees `renderer` is live on the calling thread.
        unsafe {
            let mut pass = Self::shader_only(renderer, sizes, if layout.ten_bit { 2 } else { 1 })?;
            pass.semi_planar = true;
            let device = pass.device;
            for (plane, format) in [plane_format(layout.ten_bit), chroma_format(layout.ten_bit)]
                .into_iter()
                .enumerate()
            {
                let (width, height) = sizes[plane];
                pass.textures[plane] = SDL_CreateGPUTexture(
                    device,
                    &SDL_GPUTextureCreateInfo {
                        r#type: SDL_GPU_TEXTURETYPE_2D,
                        format,
                        usage: SDL_GPU_TEXTUREUSAGE_SAMPLER,
                        width,
                        height,
                        layer_count_or_depth: 1,
                        num_levels: 1,
                        sample_count: SDL_GPU_SAMPLECOUNT_1,
                        ..Default::default()
                    },
                );
                if pass.textures[plane].is_null() {
                    return Err(format!(
                        "a {width}x{height} semi-planar texture cannot be created: {}",
                        crate::sdl::error()
                    ));
                }
            }
            // Allocate the CPU staging transfer buffer lazily in `ensure_transfer` so Apple
            // GPU-blit callers (`draw_vt444_metal`) avoid ~50 MB of unused staging memory at 4K 10-bit.
            pass.bind(
                renderer,
                [pass.textures[0], pass.textures[1], pass.textures[1]],
            )?;
            Ok(pass)
        }
    }

    /// Blits a native 4:4:4 biplanar VideoToolbox `CVPixelBufferRef` directly into this
    /// semi-planar pass's Metal textures on SDL's shared command queue (zero CPU lock/readback)
    /// and draws them over `target`. Returns `Ok(true)` when the GPU blit path ran, `Ok(false)`
    /// when SDL GPU did not expose its Metal queue/cycle hooks (caller falls back to CPU lock),
    /// or `Err` on a GPU or draw failure.
    ///
    /// # Safety
    /// `renderer` and `target` must be live on the calling thread, this pass must have been
    /// created via [`Self::for_semi_planar`] on `renderer`, and `pixel_buffer` must be a live
    /// retained `CVPixelBufferRef`.
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    pub unsafe fn draw_vt444_metal(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        pixel_buffer: *mut std::ffi::c_void,
        parameters: &[u32; 8],
    ) -> Result<bool, String> {
        if !self.semi_planar || self.textures[0].is_null() || self.textures[1].is_null() {
            return Ok(false);
        }
        // SAFETY: `self.device` is the live Metal `SDL_GPUDevice` of `renderer`.
        let (queue, write) = unsafe {
            let props = SDL_GetGPUDeviceProperties(self.device);
            if props.0 == 0 {
                return Ok(false);
            }
            (
                SDL_GetPointerProperty(
                    props,
                    c"SDL.gpu.device.metal.command_queue".as_ptr(),
                    ptr::null_mut(),
                ),
                SDL_GetPointerProperty(
                    props,
                    c"SDL.gpu.device.metal.texture_for_write".as_ptr(),
                    ptr::null_mut(),
                ),
            )
        };
        if queue.is_null() || write.is_null() {
            return Ok(false);
        }
        // Flush any previous draw referencing `self.textures` before cycling/blitting on the
        // same Metal command queue, matching `draw_shared` and `pyrowave_metal`.
        // SAFETY: `renderer` is live on the calling thread.
        if !unsafe { SDL_FlushRenderer(renderer) } {
            return Err(format!(
                "the renderer cannot flush: {}",
                crate::sdl::error()
            ));
        }
        type TextureForWrite = unsafe extern "C" fn(
            *mut std::ffi::c_void,
            *mut std::ffi::c_void,
        ) -> *mut std::ffi::c_void;
        // SAFETY: `write` is `METAL_TextureForWrite` from `metal-gpu-textures.patch`.
        let for_write =
            unsafe { std::mem::transmute::<*mut std::ffi::c_void, TextureForWrite>(write) };
        // SAFETY: all pointers are live on the presenting thread; the ObjC bridge retains
        // `pixel_buffer` until the GPU blit command buffer completes.
        match unsafe {
            super::macos_vt::native::blit_vt444_gpu(
                self.device.cast(),
                queue,
                for_write,
                self.textures[0].cast(),
                self.textures[1].cast(),
                pixel_buffer,
            )
        } {
            super::macos_vt::native::Vt444GpuBlit::Committed => {
                // SAFETY: `renderer` and `target` are live; same-queue FIFO orders the blit
                // ahead of this draw.
                unsafe { self.convert(renderer, target, parameters, None)? };
                Ok(true)
            }
            super::macos_vt::native::Vt444GpuBlit::Unavailable => Ok(false),
            super::macos_vt::native::Vt444GpuBlit::GpuError => Err(
                "direct VideoToolbox 4:4:4 Metal GPU blit failed; falling back to FFmpeg".into(),
            ),
        }
    }

    /// The pass for Vulkan video pictures: it draws `textures`, the luma and the interleaved chroma
    /// of `vulkan_video::Planes`, which the presenter copies each picture into on the GPU, with
    /// flag 256 (`draw_bound`); it has no textures or upload of its own.
    ///
    /// # Safety
    /// `renderer` must be the live SDL GPU renderer of the calling thread, and `textures` live
    /// textures of its device that outlive the pass.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub unsafe fn for_vulkan(
        renderer: *mut SDL_Renderer,
        textures: [*mut SDL_GPUTexture; 2],
    ) -> Result<Self, String> {
        // SAFETY: Caller guarantees `renderer` and `textures` are live and `textures` outlive the pass.
        unsafe {
            let mut pass = Self::shader_only(renderer, [(0, 0); 3], 1)?;
            pass.bind(renderer, [textures[0], textures[1], textures[1]])?;
            Ok(pass)
        }
    }

    /// The pass for native Vulkan video pictures sampled directly in place (`draw_sampled_textures`):
    /// allocates only the shared shader/sampler without binding copy-plane textures or a copy render
    /// state, saving the unused 4K copy-plane allocation.
    ///
    /// # Safety
    /// `renderer` must be the live SDL GPU renderer of the calling thread.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub unsafe fn for_vulkan_sampled(renderer: *mut SDL_Renderer) -> Result<Self, String> {
        // SAFETY: Caller guarantees `renderer` is live on the calling thread.
        unsafe { Self::shader_only(renderer, [(0, 0); 3], 1) }
    }

    /// Draws the textures a `for_vulkan` pass was made with, converted, over all of `target`
    /// (null: nothing yet, `draw_direct` draws them later).
    ///
    /// # Safety
    /// `renderer` and `target` must be live and the pass the one made on this renderer.
    pub unsafe fn draw_bound(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        parameters: &[u32; 8],
    ) -> Result<(), String> {
        // SAFETY: Caller guarantees `renderer` and `target` are live and match this pass.
        unsafe { self.convert(renderer, target, parameters, None) }
    }

    /// The next draws read the planes `vulkan_video::Planes::copy` copied into (what `for_vulkan` bound).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn use_copy(&mut self) {
        self.sampled_active = ptr::null_mut();
    }

    /// Whether the pass is currently bound to draw a VA-API picture sampled in place.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn is_sampling(&self) -> bool {
        !self.sampled_active.is_null()
    }

    /// Destroys every cached render state made for VA-API sampled textures (after the caller
    /// already waited for GPU idle and released those textures across a VA-API pool reopen).
    ///
    /// # Safety
    /// No in-flight GPU work may still reference the render states' textures.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub unsafe fn clear_sampled_states(&mut self) {
        self.sampled_active = ptr::null_mut();
        for (_, (state, _)) in self.sampled_states.drain() {
            self.last_uniforms.remove(&(state as usize));
            // SAFETY: Caller guarantees GPU is idle and `state` was created on `self.renderer`.
            unsafe { SDL_DestroyGPURenderState(state) };
        }
    }

    /// The next draws read `textures`, the wrapped images of the VA-API picture sampled last
    /// (`vulkan_video::Planes::sample`), and draws them over all of `target` as `draw_bound` does
    /// (null: `draw_direct` or a later `draw_bound` draws them).
    ///
    /// # Safety
    /// As `draw_bound`, and `textures` live textures of the renderer's device that outlive the pass.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub unsafe fn draw_sampled_textures(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        textures: [*mut SDL_GPUTexture; 2],
        parameters: &[u32; 8],
    ) -> Result<(), String> {
        // SAFETY: NV12 binds the same interleaved chroma texture to both chroma samplers.
        unsafe {
            self.draw_sampled_planes(
                renderer,
                target,
                [textures[0], textures[1], textures[1]],
                parameters,
            )
        }
    }

    unsafe fn draw_sampled_planes(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        textures: [*mut SDL_GPUTexture; 3],
        parameters: &[u32; 8],
    ) -> Result<(), String> {
        let key = textures[0] as usize;
        // SAFETY: Caller guarantees `renderer`, `target`, and `textures` are live and outlive the pass.
        unsafe {
            let state = match self.sampled_states.get(&key) {
                Some(&(state, _)) => state,
                None => {
                    let state = self.make_state(renderer, textures)?;
                    self.sampled_states.insert(key, (state, textures));
                    state
                }
            };
            self.sampled_active = state;
            self.convert(renderer, target, parameters, None)
        }
    }

    unsafe fn with_planes(
        renderer: *mut SDL_Renderer,
        sizes: [(u32, u32); 3],
        ten_bit: bool,
    ) -> Result<Self, String> {
        // SAFETY: Caller guarantees `renderer` is live on the calling thread.
        unsafe {
            let mut pass = Self::shader_only(renderer, sizes, if ten_bit { 2 } else { 1 })?;
            let device = pass.device;
            for (plane, texture) in pass.textures.iter_mut().enumerate() {
                let (width, height) = sizes[plane];
                *texture = SDL_CreateGPUTexture(
                    device,
                    &SDL_GPUTextureCreateInfo {
                        r#type: SDL_GPU_TEXTURETYPE_2D,
                        format: plane_format(ten_bit),
                        usage: SDL_GPU_TEXTUREUSAGE_SAMPLER,
                        width,
                        height,
                        layer_count_or_depth: 1,
                        num_levels: 1,
                        sample_count: SDL_GPU_SAMPLECOUNT_1,
                        ..Default::default()
                    },
                );
                if texture.is_null() {
                    return Err(format!(
                        "a {width}x{height} plane texture cannot be created: {}",
                        crate::sdl::error()
                    ));
                }
            }
            let bytes: usize = (0..3).map(|plane| pass.plane_bytes(plane)).sum();
            pass.transfer = SDL_CreateGPUTransferBuffer(
                device,
                &SDL_GPUTransferBufferCreateInfo {
                    usage: SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD,
                    size: bytes as u32,
                    ..Default::default()
                },
            );
            if pass.transfer.is_null() {
                return Err(format!(
                    "the plane transfer buffer cannot be created: {}",
                    crate::sdl::error()
                ));
            }
            pass.bind(renderer, pass.textures)?;
            Ok(pass)
        }
    }

    /// The pass's shader and sampler, without textures or a render state yet.
    unsafe fn shader_only(
        renderer: *mut SDL_Renderer,
        sizes: [(u32, u32); 3],
        sample_bytes: usize,
    ) -> Result<Self, String> {
        let device = device_of(renderer);
        if device.is_null() {
            return Err("it needs the SDL GPU renderer".into());
        }
        let mut pass = Self {
            renderer,
            device,
            shader: ptr::null_mut(),
            sampler: ptr::null_mut(),
            textures: [ptr::null_mut(); 3],
            transfer: ptr::null_mut(),
            state: ptr::null_mut(),
            bound: [ptr::null_mut(); 3],
            sizes,
            sample_bytes,
            semi_planar: false,
            #[cfg(pyrowave_metal)]
            metal_held: None,
            wrapped: None,
            handover: Handover::default(),
            sampled_states: Default::default(),
            sampled_active: ptr::null_mut(),
            #[cfg(target_os = "linux")]
            moved: None,
            last_uniforms: Default::default(),
            mask: ptr::null_mut(),
            mask_made: None,
            mask_failed: false,
            decode_watchdog: DecodeWatchdog::default(),
        };
        // SAFETY: `device` is the live GPU device of `renderer` on the calling thread.
        unsafe {
            pass.shader = create_shader(device);
            if pass.shader.is_null() {
                return Err(format!(
                    "the plane shader does not load: {}",
                    crate::sdl::error()
                ));
            }
            pass.sampler = SDL_CreateGPUSampler(
                device,
                &SDL_GPUSamplerCreateInfo {
                    min_filter: SDL_GPU_FILTER_LINEAR,
                    mag_filter: SDL_GPU_FILTER_LINEAR,
                    mipmap_mode: SDL_GPU_SAMPLERMIPMAPMODE_NEAREST,
                    address_mode_u: SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE,
                    address_mode_v: SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE,
                    address_mode_w: SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE,
                    ..Default::default()
                },
            );
            if pass.sampler.is_null() {
                return Err(format!(
                    "the plane sampler cannot be created: {}",
                    crate::sdl::error()
                ));
            }
        }
        // The shader reads the mask only while Frame Warp shifts with one, so its texture waits
        // for the first (`upload_mask`): until then the slot holds a plane.
        Ok(pass)
    }

    /// The render state drawing `textures` in the shader's three plane slots.
    unsafe fn bind(
        &mut self,
        renderer: *mut SDL_Renderer,
        textures: [*mut SDL_GPUTexture; 3],
    ) -> Result<(), String> {
        let old = self.state;
        // SAFETY: Caller guarantees `renderer` and `textures` are live on the calling thread.
        self.state = unsafe { self.make_state(renderer, textures) }?;
        if !old.is_null() {
            self.last_uniforms.remove(&(old as usize));
        }
        self.last_uniforms.remove(&(self.state as usize));
        self.bound = textures;
        Ok(())
    }

    /// Makes every render state again, now that the mask texture exists for their fourth slot:
    /// those made before it hold a plane there. SDL flushes what was queued with a state before
    /// it lets the state go.
    unsafe fn rebind_mask(&mut self) -> Result<(), String> {
        let renderer = self.renderer;
        // Clear the uniform cache BEFORE destroying/replacing any render state so a partial
        // failure (after earlier states were destroyed and recycled by SDL) can never inherit a
        // stale cache hit on a replacement state.
        self.last_uniforms.clear();
        // Made again by the next predicted picture; this one is drawn as it came.
        #[cfg(target_os = "linux")]
        self.drop_moved();
        // SAFETY: `renderer` and its render states are live on the calling thread.
        unsafe {
            if !self.state.is_null() {
                let state = self.make_state(renderer, self.bound)?;
                SDL_DestroyGPURenderState(std::mem::replace(&mut self.state, state));
            }
            let sets = self
                .wrapped
                .as_ref()
                .map(|wrapped| wrapped.sets.clone())
                .unwrap_or_default();
            for (set, textures) in sets.into_iter().enumerate() {
                let Some(old) = self
                    .wrapped
                    .as_ref()
                    .and_then(|wrapped| wrapped.states.get(set).copied())
                else {
                    break;
                };
                if old.is_null() {
                    continue;
                }
                let state = self.make_state(renderer, textures)?;
                if let Some(wrapped) = self.wrapped.as_mut() {
                    wrapped.states[set] = state;
                }
                SDL_DestroyGPURenderState(old);
            }
            let sampled: Vec<_> = self
                .sampled_states
                .iter()
                .map(|(&key, &made)| (key, made))
                .collect();
            for (key, (old, textures)) in sampled {
                let state = self.make_state(renderer, textures)?;
                self.sampled_states.insert(key, (state, textures));
                if self.sampled_active == old {
                    self.sampled_active = state;
                }
                SDL_DestroyGPURenderState(old);
            }
        }
        Ok(())
    }

    unsafe fn make_state(
        &self,
        renderer: *mut SDL_Renderer,
        textures: [*mut SDL_GPUTexture; 3],
    ) -> Result<*mut SDL_GPURenderState, String> {
        // The fourth slot is Frame Warp's HUD mask; the shader loads it, so the sampler is any.
        let mask = if self.mask.is_null() {
            textures[0]
        } else {
            self.mask
        };
        let bindings = [textures[0], textures[1], textures[2], mask].map(|texture| {
            SDL_GPUTextureSamplerBinding {
                texture,
                sampler: self.sampler,
            }
        });
        // SAFETY: Caller guarantees `renderer` and `textures` are live on the calling thread.
        let state = unsafe {
            SDL_CreateGPURenderState(
                renderer,
                &SDL_GPURenderStateCreateInfo {
                    fragment_shader: self.shader,
                    num_sampler_bindings: 4,
                    sampler_bindings: bindings.as_ptr(),
                    ..Default::default()
                },
            )
        };
        if state.is_null() {
            return Err(format!(
                "the plane render state cannot be created: {}",
                crate::sdl::error()
            ));
        }
        Ok(state)
    }

    /// The render state the next draw uses: the held set's when the pass samples the decoder's
    /// images in place, else the one of its own textures (null before the first picture).
    fn active_state(&self) -> *mut SDL_GPURenderState {
        #[cfg(target_os = "linux")]
        if let Some(moved) = self.moved.as_ref().filter(|moved| moved.shown) {
            return moved.state;
        }
        if !self.sampled_active.is_null() {
            return self.sampled_active;
        }
        match (&self.wrapped, self.handover.held()) {
            (Some(wrapped), Some(set)) if set < wrapped.states.len() => wrapped.states[set],
            _ => self.state,
        }
    }

    /// Copies or samples the planes of `lease` (on the GPU, or as an upload) and draws them,
    /// converted, over all of `target` (the renderer's RGBA64F picture texture; null: at present
    /// time, `draw_direct`). `parameters` are the shader's constants. The CPU time of filling and
    /// submitting the copy (or the layout change) goes to `stages`' upload, that of the conversion
    /// to its passes (the GPU runs on after the submit returns).
    ///
    /// # Safety
    /// `renderer` and `target` must be live and the pass the one made on this renderer.
    pub unsafe fn draw(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        lease: &Lease,
        decode_value: u64,
        parameters: &[u32; 8],
        stages: &mut Stages<2>,
    ) -> Result<(), String> {
        #[cfg(pyrowave_metal)]
        if let Some(textures) = lease.planes().metal_textures() {
            // Flush draws of the previous set before returning its lease. SDL cycles textures
            // still referenced by a command buffer. The decode is already on SDL's Metal queue.
            // SAFETY: The lease keeps this decoder's textures alive across redraws and the
            // renderer owns the device on which they were created.
            unsafe {
                if !SDL_FlushRenderer(renderer) {
                    return Err(crate::sdl::error());
                }
                // Clear cached state pointer before replacing the Metal lease so a failure
                // in `hand_over` or `draw_sampled_planes` never leaves `sampled_active` stale.
                self.sampled_active = ptr::null_mut();
                self.metal_held = Some(
                    lease
                        .hand_over()
                        .ok_or("the Metal plane set was already returned")?,
                );
                let step = Instant::now();
                self.draw_sampled_planes(renderer, target, textures.set(lease.set()), parameters)?;
                stages.add(super::pyrowave_gpu::PASSES, step);
                return Ok(());
            }
        }
        if let Some(images) = lease.planes().images() {
            let images = images.clone();
            if !self.suits(lease.planes()) {
                return Err(
                    "the plane pass was made for the other way of reading the decoder's images"
                        .into(),
                );
            }
            // SAFETY: Caller guarantees `renderer` and `target` are live and match this pass.
            return unsafe {
                if images.handoff() == PlaneHandoff::Sample {
                    self.draw_sampled(
                        renderer,
                        target,
                        lease,
                        decode_value,
                        &images,
                        parameters,
                        stages,
                    )
                } else {
                    self.draw_shared(
                        renderer,
                        target,
                        lease,
                        decode_value,
                        &images,
                        parameters,
                        stages,
                    )
                }
            };
        }
        if self.textures[0].is_null() {
            return Err("the plane pass was made for the decoder's images, not CPU planes".into());
        }
        let bytes = [0, 1, 2].map(|plane| self.plane_bytes(plane));
        let fill = |mapped: *mut u8, offsets: [usize; 3]| {
            lease.with_buffers(|buffers| {
                for (plane, buffer) in buffers.iter().enumerate() {
                    // SAFETY: `mapped` holds at least `offsets[plane] + bytes[plane]` bytes and `buffer` holds `bytes[plane]`.
                    unsafe {
                        ptr::copy_nonoverlapping(
                            buffer.as_ptr(),
                            mapped.add(offsets[plane]),
                            bytes[plane],
                        );
                    }
                }
            });
        };
        // SAFETY: Caller guarantees `renderer` and `target` are live; `draw_with` maps `transfer` for `bytes`.
        unsafe { self.draw_with(renderer, target, parameters, Some(stages), fill) }
    }

    /// `draw` for a set in the decoder's images: copies it into the plane textures on the GPU,
    /// signals the reuse timeline behind the copy and gives the set back with that value, so the
    /// decoder can write it again as soon as the copy is done, not after the draw.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_shared(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        lease: &Lease,
        decode_value: u64,
        images: &SharedImages,
        parameters: &[u32; 8],
        stages: &mut Stages<2>,
    ) -> Result<(), String> {
        let step = Instant::now();
        // SAFETY: Caller guarantees `renderer` and `target` are live on the calling thread.
        unsafe {
            if !SDL_FlushRenderer(renderer) {
                return Err(format!(
                    "the renderer cannot flush: {}",
                    crate::sdl::error()
                ));
            }
            let sources = self.wrap(lease.planes(), images)?.sets[lease.set()];
            if decode_value > 0 {
                let completed = images.decode_completed()?;
                if let Some((stalled, elapsed)) = self.decode_watchdog.check_and_track(
                    completed,
                    decode_value,
                    Duration::from_secs(2),
                    Instant::now(),
                ) {
                    return Err(format!(
                        "the PyroWave decode (semaphore value {stalled}) did not finish within {elapsed:?}: the Vulkan device may be hung or lost"
                    ));
                }
                if completed < decode_value {
                    images.wait_decode_gpu(decode_value)?;
                }
            }
            let commands = SDL_AcquireGPUCommandBuffer(self.device);
            if commands.is_null() {
                return Err(format!(
                    "no GPU command buffer for the plane copy: {}",
                    crate::sdl::error()
                ));
            }
            let copy = SDL_BeginGPUCopyPass(commands);
            for (plane, source) in sources.into_iter().enumerate() {
                let (width, height) = self.sizes[plane];
                SDL_CopyGPUTextureToTexture(
                    copy,
                    &SDL_GPUTextureLocation {
                        texture: source,
                        ..Default::default()
                    },
                    &SDL_GPUTextureLocation {
                        texture: self.textures[plane],
                        ..Default::default()
                    },
                    width,
                    height,
                    1,
                    true,
                );
            }
            SDL_EndGPUCopyPass(copy);
            if !SDL_SubmitGPUCommandBuffer(commands) {
                return Err(format!(
                    "the plane copy cannot be submitted: {}",
                    crate::sdl::error()
                ));
            }
            lease.finish_draw(images.signal_reuse())?;
            stages.add(super::pyrowave_gpu::UPLOAD, step);
            self.convert(renderer, target, parameters, Some(stages))
        }
    }

    /// `draw` for a set sampled in place: takes the picture's lease over, makes the set readable
    /// and gives the set it replaces back behind the draws recorded so far (`Handover::show`),
    /// then draws from it (now, into `target`, or at present time).
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_sampled(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        lease: &Lease,
        decode_value: u64,
        images: &Arc<SharedImages>,
        parameters: &[u32; 8],
        stages: &mut Stages<2>,
    ) -> Result<(), String> {
        let step = Instant::now();
        // SAFETY: Caller guarantees `renderer` and `target` are live on the calling thread.
        unsafe {
            self.wrap(lease.planes(), images)?;
            if decode_value > 0 {
                let completed = images.decode_completed()?;
                if let Some((stalled, elapsed)) = self.decode_watchdog.check_and_track(
                    completed,
                    decode_value,
                    Duration::from_secs(2),
                    Instant::now(),
                ) {
                    return Err(format!(
                        "the PyroWave decode (semaphore value {stalled}) did not finish within {elapsed:?}: the Vulkan device may be hung or lost"
                    ));
                }
            }
            let next = lease
                .hand_over()
                .ok_or("the picture's plane set was given back already")?;
            self.handover.show(
                &mut Sets {
                    renderer,
                    images: images.as_ref(),
                    decode_value,
                },
                next,
            )?;
            stages.add(super::pyrowave_gpu::UPLOAD, step);
            self.convert(renderer, target, parameters, Some(stages))
        }
    }

    /// The textures wrapping each plane set of `planes`' images (and, sampled in place, a render
    /// state per set), made on first use. Those of earlier planes (an earlier decoder's) are
    /// released first, the set held from them given back.
    unsafe fn wrap(
        &mut self,
        planes: &Arc<Planes>,
        images: &SharedImages,
    ) -> Result<&Wrapped, String> {
        // SAFETY: `self.renderer`, `self.device`, and `images` are live on the calling thread.
        unsafe {
            if self
                .wrapped
                .as_ref()
                .is_some_and(|wrapped| !Arc::ptr_eq(&wrapped.planes, planes))
            {
                self.unwrap();
            }
            if self.wrapped.is_none() {
                let config = images.config();
                let sampled = images.handoff() == PlaneHandoff::Sample;
                // Sampled, SDL expects the image in SHADER_READ_ONLY_OPTIMAL whenever it draws it (the
                // held set is, `SharedImages::sampled`); as compute storage, in GENERAL, where the
                // decoder leaves it, for the copy.
                let usage = if sampled {
                    SDL_GPU_TEXTUREUSAGE_SAMPLER
                } else {
                    SDL_GPU_TEXTUREUSAGE_COMPUTE_STORAGE_WRITE
                };
                // Kept as it is made, so `unwrap` releases what was made on a failure.
                self.wrapped = Some(Wrapped {
                    planes: planes.clone(),
                    sets: Vec::new(),
                    states: Vec::new(),
                });
                for set in 0..config.slots {
                    let mut textures = [ptr::null_mut(); 3];
                    for (plane, texture) in textures.iter_mut().enumerate() {
                        let (width, height) = config.plane_size(plane);
                        let props = SDL_CreateProperties();
                        SDL_SetNumberProperty(
                            props,
                            TEXTURE_IMAGE_PROPERTY.as_ptr(),
                            ash::vk::Handle::as_raw(images.image(set, plane)) as i64,
                        );
                        *texture = SDL_CreateGPUTexture(
                            self.device,
                            &SDL_GPUTextureCreateInfo {
                                r#type: SDL_GPU_TEXTURETYPE_2D,
                                format: plane_format(config.ten_bit),
                                usage,
                                width,
                                height,
                                layer_count_or_depth: 1,
                                num_levels: 1,
                                sample_count: SDL_GPU_SAMPLECOUNT_1,
                                props,
                            },
                        );
                        SDL_DestroyProperties(props);
                    }
                    let failed = textures.iter().any(|texture| texture.is_null());
                    if let Some(wrapped) = self.wrapped.as_mut() {
                        wrapped.sets.push(textures);
                    }
                    let state = if failed || !sampled {
                        Ok(ptr::null_mut())
                    } else {
                        self.make_state(self.renderer, textures)
                    };
                    match state {
                        Ok(state) if !failed => {
                            if sampled && let Some(wrapped) = self.wrapped.as_mut() {
                                wrapped.states.push(state);
                            }
                        }
                        outcome => {
                            let error = outcome.err().unwrap_or_else(crate::sdl::error);
                            self.unwrap();
                            return Err(format!(
                                "the decoder's plane images cannot be wrapped as textures: {error}"
                            ));
                        }
                    }
                }
            }
        }
        self.wrapped
            .as_ref()
            .ok_or_else(|| "the decoder's plane images are not wrapped".into())
    }

    /// Gives the set the shown picture is sampled from back to the decoder, behind the draws
    /// recorded so far (flushed first).
    unsafe fn give_back_held(&mut self) {
        let Some(images) = self
            .wrapped
            .as_ref()
            .and_then(|wrapped| wrapped.planes.images().cloned())
        else {
            return;
        };
        self.handover.finish(&mut Sets {
            renderer: self.renderer,
            images: images.as_ref(),
            decode_value: 0,
        });
    }

    /// Gives the held set back, releases the wrapped textures and their render states and lets
    /// the images go. SDL destroys a texture's views only once its last command is done, and the
    /// images must outlive them, so this waits for that.
    unsafe fn unwrap(&mut self) {
        // SAFETY: `self.renderer` and `self.device` outlive the wrapped resources on this thread.
        unsafe {
            self.give_back_held();
            self.decode_watchdog.clear();
            let Some(Wrapped {
                planes,
                sets,
                states,
            }) = self.wrapped.take()
            else {
                return;
            };
            for state in states.into_iter().filter(|state| !state.is_null()) {
                self.last_uniforms.remove(&(state as usize));
                SDL_DestroyGPURenderState(state);
            }
            for texture in sets
                .into_iter()
                .flatten()
                .filter(|texture| !texture.is_null())
            {
                SDL_ReleaseGPUTexture(self.device, texture);
            }
            let idle = SDL_WaitForGPUIdle(self.device);
            if !idle {
                // The views may still be in use: keep the images rather than free them under the GPU.
                eprintln!(
                    "nightjar: the GPU did not go idle after the PyroWave planes ({}), so their images stay allocated",
                    crate::sdl::error()
                );
                std::mem::forget(planes);
            }
        }
    }

    /// Uploads the planes of a software-decoded planar picture (row by row: FFmpeg pads its rows),
    /// or of an NV12 or P010 one (`PlanarLayout::of_semi_planar`), and draws them, converted, over
    /// all of `target`.
    ///
    /// # Safety
    /// `renderer` and `target` must be live, the pass the one made on this renderer for pictures
    /// shaped like `info`, and `info` the description of a live frame.
    pub unsafe fn draw_frame(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        info: &crate::media::FrameInfo,
        parameters: &[u32; 8],
    ) -> Result<(), String> {
        let planes = if semi_planar(info) { 2 } else { 3 };
        if let Some(plane) =
            (0..planes).find(|&plane| info.data[plane].is_null() || info.linesize[plane] <= 0)
        {
            return Err(format!("plane {plane} of the picture is missing"));
        }
        let (sizes, sample_bytes, fast_semi) = (self.sizes, self.sample_bytes, self.semi_planar);
        let fill = |mapped, offsets: [usize; 3]| {
            // SAFETY: `info` matches `sizes` and `mapped` holds the packed planes at `offsets`.
            unsafe {
                if fast_semi {
                    fill_semi_planar(
                        info,
                        [sizes[0], sizes[1]],
                        sample_bytes,
                        mapped,
                        [offsets[0], offsets[1]],
                    );
                } else {
                    fill_planes(info, sizes, sample_bytes, mapped, offsets);
                }
            }
        };
        // SAFETY: Caller guarantees `renderer`, `target`, and `info` are live and match `sizes`.
        unsafe { self.draw_with(renderer, target, parameters, None, fill) }
    }

    /// The bytes of plane `plane` in the transfer buffer (tightly packed rows).
    fn plane_bytes(&self, plane: usize) -> usize {
        let (width, height) = self.sizes[plane];
        let channels = if self.semi_planar && plane == 1 { 2 } else { 1 };
        width as usize * height as usize * self.sample_bytes * channels
    }

    /// Ensures the CPU upload transfer buffer is allocated (lazy for semi-planar passes).
    unsafe fn ensure_transfer(&mut self) -> Result<(), String> {
        if !self.transfer.is_null() {
            return Ok(());
        }
        let count = if self.semi_planar { 2 } else { 3 };
        let bytes: usize = (0..count).map(|plane| self.plane_bytes(plane)).sum();
        // SAFETY: `self.device` is live on the calling thread.
        self.transfer = unsafe {
            SDL_CreateGPUTransferBuffer(
                self.device,
                &SDL_GPUTransferBufferCreateInfo {
                    usage: SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD,
                    size: bytes as u32,
                    ..Default::default()
                },
            )
        };
        if self.transfer.is_null() {
            return Err(format!(
                "the plane transfer buffer cannot be created: {}",
                crate::sdl::error()
            ));
        }
        Ok(())
    }

    /// Fills the transfer buffer with `fill` (given the mapped buffer and each plane's offset in
    /// it), uploads it into the plane textures and draws them over `target`.
    unsafe fn draw_with(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        parameters: &[u32; 8],
        mut stages: Option<&mut Stages<2>>,
        fill: impl FnOnce(*mut u8, [usize; 3]),
    ) -> Result<(), String> {
        let step = Instant::now();
        // SAFETY: Caller guarantees `renderer` and `target` are live on the calling thread.
        unsafe {
            self.ensure_transfer()?;
            if !SDL_FlushRenderer(renderer) {
                return Err(format!(
                    "the renderer cannot flush: {}",
                    crate::sdl::error()
                ));
            }
            let mapped = SDL_MapGPUTransferBuffer(self.device, self.transfer, true).cast::<u8>();
            if mapped.is_null() {
                return Err(format!(
                    "the plane transfer buffer cannot be mapped: {}",
                    crate::sdl::error()
                ));
            }
            let mut offsets = [0usize; 3];
            for plane in 1..3 {
                offsets[plane] = offsets[plane - 1] + self.plane_bytes(plane - 1);
            }
            fill(mapped, offsets);
            SDL_UnmapGPUTransferBuffer(self.device, self.transfer);
            let commands = SDL_AcquireGPUCommandBuffer(self.device);
            if commands.is_null() {
                return Err(format!(
                    "no GPU command buffer for the plane upload: {}",
                    crate::sdl::error()
                ));
            }
            let copy = SDL_BeginGPUCopyPass(commands);
            let count = if self.semi_planar { 2 } else { 3 };
            for (plane, offset) in offsets.into_iter().enumerate().take(count) {
                let (width, height) = self.sizes[plane];
                SDL_UploadToGPUTexture(
                    copy,
                    &SDL_GPUTextureTransferInfo {
                        transfer_buffer: self.transfer,
                        offset: offset as u32,
                        pixels_per_row: width,
                        rows_per_layer: height,
                    },
                    &SDL_GPUTextureRegion {
                        texture: self.textures[plane],
                        w: width,
                        h: height,
                        d: 1,
                        ..Default::default()
                    },
                    true,
                );
            }
            SDL_EndGPUCopyPass(copy);
            if !SDL_SubmitGPUCommandBuffer(commands) {
                return Err(format!(
                    "the plane upload cannot be submitted: {}",
                    crate::sdl::error()
                ));
            }
            if let Some(stages) = stages.as_deref_mut() {
                stages.add(super::pyrowave_gpu::UPLOAD, step);
            }
            self.convert(renderer, target, parameters, stages)
        }
    }

    /// Draws the plane textures, converted, over `target`. A null `target` leaves the planes
    /// copied and undrawn, for `draw_direct` (or a later `draw_bound`) to draw.
    unsafe fn convert(
        &mut self,
        renderer: *mut SDL_Renderer,
        target: *mut SDL_Texture,
        parameters: &[u32; 8],
        stages: Option<&mut Stages<2>>,
    ) -> Result<(), String> {
        if target.is_null() {
            return Ok(());
        }
        let step = Instant::now();
        // SAFETY: Caller guarantees `renderer` and `target` are live on the calling thread.
        unsafe {
            self.set_uniforms(&Uniforms {
                parameters: *parameters,
                ..Default::default()
            })?;
            let previous = SDL_GetRenderTarget(renderer);
            if !SDL_SetRenderTarget(renderer, target) {
                return Err(format!(
                    "the picture texture cannot be the render target: {}",
                    crate::sdl::error()
                ));
            }
            let drawn = SDL_SetGPURenderState(renderer, self.active_state())
                && SDL_RenderFillRect(renderer, ptr::null())
                && SDL_FlushRenderer(renderer);
            let error = if drawn {
                String::new()
            } else {
                crate::sdl::error()
            };
            SDL_SetGPURenderState(renderer, ptr::null_mut());
            SDL_SetRenderTarget(renderer, previous);
            if let Some(stages) = stages {
                stages.add(super::pyrowave_gpu::PASSES, step);
            }
            if drawn {
                Ok(())
            } else {
                Err(format!("the planes cannot be drawn: {error}"))
            }
        }
    }
}

/// Whether the presenter samples `planes` in place (images on the renderer's device, not copied).
fn samples_in_place(planes: &Planes) -> bool {
    #[cfg(pyrowave_metal)]
    if planes.metal_textures().is_some() {
        return true;
    }
    planes
        .images()
        .is_some_and(|images| images.handoff() == PlaneHandoff::Sample)
}

impl Drop for PlanesPass {
    fn drop(&mut self) {
        // SAFETY: These objects belong to the renderer's device, which outlives the pass; the
        // renderer outlives it too, so the held set is given back behind its last draw.
        unsafe {
            #[cfg(target_os = "linux")]
            self.drop_moved();
            self.unwrap();
            if !self.sampled_states.is_empty() {
                // The held picture's draws may still read the images the states are of.
                SDL_WaitForGPUIdle(self.device);
                for (_, (state, _)) in self.sampled_states.drain() {
                    SDL_DestroyGPURenderState(state);
                }
            }
            if !self.state.is_null() {
                SDL_DestroyGPURenderState(self.state);
            }
            if !self.transfer.is_null() {
                SDL_ReleaseGPUTransferBuffer(self.device, self.transfer);
            }
            for texture in self.textures {
                if !texture.is_null() {
                    SDL_ReleaseGPUTexture(self.device, texture);
                }
            }
            if !self.mask.is_null() {
                SDL_ReleaseGPUTexture(self.device, self.mask);
            }
            if !self.sampler.is_null() {
                SDL_ReleaseGPUSampler(self.device, self.sampler);
            }
            if !self.shader.is_null() {
                SDL_ReleaseGPUShader(self.device, self.shader);
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod watchdog_tests {
    use super::DecodeWatchdog;
    use std::time::{Duration, Instant};

    #[test]
    fn decode_watchdog_allows_pipelining_and_trips_only_on_lagging_value() {
        let mut wd = DecodeWatchdog::default();
        let t0 = Instant::now();
        let deadline = Duration::from_secs(2);

        // Frames 1..=3 queued while GPU still at 0: no stall within deadline.
        assert_eq!(wd.check_and_track(0, 1, deadline, t0), None);
        assert_eq!(
            wd.check_and_track(0, 2, deadline, t0 + Duration::from_millis(16)),
            None
        );
        assert_eq!(
            wd.check_and_track(1, 3, deadline, t0 + Duration::from_millis(32)),
            None
        );

        // Value 1 retired when completed == 1; value 2 started at t0 + 16ms.
        // At t0 + 2015ms, value 2 elapsed 1999ms <= 2000ms -> still healthy.
        assert_eq!(
            wd.check_and_track(1, 4, deadline, t0 + Duration::from_millis(2015)),
            None
        );
        // At t0 + 2017ms, value 2 elapsed 2001ms > 2000ms -> trips on value 2!
        let tripped = wd.check_and_track(1, 5, deadline, t0 + Duration::from_millis(2017));
        assert!(matches!(tripped, Some((2, _))));

        // Once completed catches up past value 5, pending queue drains cleanly.
        assert_eq!(
            wd.check_and_track(5, 5, deadline, t0 + Duration::from_millis(2050)),
            None
        );
    }
}
