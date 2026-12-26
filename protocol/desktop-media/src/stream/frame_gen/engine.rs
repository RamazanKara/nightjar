//! A driver's own motion search beside [`super::sdl_gpu`]'s passes: the engine's picture and its
//! vectors as textures of the renderer's device, and the pass that gives the vectors the shape of
//! our own search's (`src/reduce_motion.hlsl`). The engine is `VK_NV_optical_flow`
//! ([`crate::motion_search::vk_nv`]), on a queue the renderer's device has when it was made with the
//! setting on (`zero_copy::RendererRequest`).

use std::ptr;

use ash::vk::{self, Handle};
use nightjar_core::frame_gen::Search;
use sdl3_sys::everything::*;

use super::sdl_gpu::{Device, Texture, failed};
use crate::motion_search::vk_nv::{Flow, Queues, Waker, ask};
use crate::motion_search::{Fed, Reduce, blocks};
use crate::stream::pyrowave_sdk::zero_copy::{
    SdlVulkan, TEXTURE_IMAGE_PROPERTY, get_instance_proc_addr,
};

/// What searches; it owns the images behind the two textures.
pub trait Engine: Send {
    /// The next picture is in the luma texture, its work submitted.
    ///
    /// # Safety
    /// On the thread that submitted it.
    unsafe fn feed(&mut self) -> Result<Fed, String>;
    /// Whether [`Self::feed`] would take a picture now, and not leave it out ([`Fed::Busy`]).
    fn takes(&self) -> Result<bool, String>;
    /// True once a search: its vectors are in the found texture for whatever is submitted now.
    fn vectors(&mut self) -> Result<bool, String>;
    /// Whether a search still runs, wanted or not.
    fn busy(&self) -> Result<bool, String>;
    /// The last picture showed the same as the one before: the next is compared with that one.
    fn again(&mut self);
    fn forget(&mut self);
    /// Has `waker` called whenever a search is over.
    fn wake(&mut self, waker: Waker) -> Result<(), String>;
}

impl Engine for Flow {
    unsafe fn feed(&mut self) -> Result<Fed, String> {
        // SAFETY: the caller's contract; SDL leaves the texture in the layout of its default use.
        unsafe { Flow::feed(self) }
    }

    fn takes(&self) -> Result<bool, String> {
        Flow::takes(self)
    }

    fn vectors(&mut self) -> Result<bool, String> {
        Flow::vectors(self)
    }

    fn busy(&self) -> Result<bool, String> {
        Flow::busy(self)
    }

    fn again(&mut self) {
        Flow::again(self);
    }

    fn forget(&mut self) {
        Flow::forget(self);
    }

    fn wake(&mut self, waker: Waker) -> Result<(), String> {
        Flow::wake(self, waker)
    }
}

/// An engine for pictures of one size, with its textures.
pub struct Driver {
    device: Device,
    pub engine: Option<Box<dyn Engine>>,
    /// Where a picture's luma goes, `R8_UNORM` at the search's size.
    pub luma: Texture,
    found: Texture,
    reduce: Reduce,
    blocks: (u32, u32),
    pipeline: *mut SDL_GPUComputePipeline,
    /// Bound because SDL wants one; whole numbers are fetched, not sampled.
    sampler: *mut SDL_GPUSampler,
}
// SAFETY: as `Device`.
unsafe impl Send for Driver {}

pub const SEARCH: Search = Search::NvidiaOpticalFlow;

/// An image of the device as a texture that is sampled.
unsafe fn wrap(
    device: Device,
    image: vk::Image,
    format: SDL_GPUTextureFormat,
    usage: SDL_GPUTextureUsageFlags,
    (width, height): (u32, u32),
) -> Result<Texture, String> {
    // SAFETY: a live device, and the caller's image of it.
    let texture = unsafe {
        let props = SDL_CreateProperties();
        SDL_SetNumberProperty(
            props,
            TEXTURE_IMAGE_PROPERTY.as_ptr(),
            image.as_raw() as i64,
        );
        let texture = SDL_CreateGPUTexture(
            device.0,
            &SDL_GPUTextureCreateInfo {
                r#type: SDL_GPU_TEXTURETYPE_2D,
                format,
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
        texture
    };
    if texture.is_null() {
        Err(failed("optical flow's pictures cannot be wrapped"))
    } else {
        Ok(texture)
    }
}

impl Driver {
    /// The driver's search of this device for pictures of `size`, or why it has none.
    ///
    /// # Safety
    /// `device` is live and outlives this.
    pub unsafe fn new(device: Device, size: (u32, u32)) -> Result<Self, String> {
        // SAFETY: the caller's device; the handles are SDL's own, live as long as it.
        unsafe {
            let sdl = SdlVulkan::of_device(device.0)?;
            let queue = sdl
                .flow
                .ok_or("the renderer's device was made without optical flow")?;
            let functions = ash::StaticFn {
                get_instance_proc_addr: get_instance_proc_addr()?,
            };
            let entry = ash::Entry::from_static_fn(functions.clone());
            let instance = ash::Instance::load(&functions, sdl.instance);
            let logical = ash::Device::load(instance.fp_v1_0(), sdl.device);
            let mut offer = ask(&entry, &instance, sdl.physical_device, size)?;
            offer.family = queue.family;
            let lock = Lock(sdl.lock);
            let queues = Queues {
                main: sdl.queue,
                main_family: sdl.family,
                flow: queue.queue,
                under: Box::new(move |work| lock.under(work)),
            };
            let flow = Flow::new(
                &instance,
                sdl.physical_device,
                &logical,
                offer,
                queues,
                size,
            )?;
            let (image, found, reduce) = (flow.luma(), flow.found(), flow.reduce());
            // From here on dropping it gives everything back.
            let mut made = Self::with(device, Box::new(flow), reduce, size)?;
            made.luma = wrap(
                device,
                image,
                SDL_GPU_TEXTUREFORMAT_R8_UNORM,
                SDL_GPU_TEXTUREUSAGE_SAMPLER | SDL_GPU_TEXTUREUSAGE_COLOR_TARGET,
                size,
            )?;
            made.found = wrap(
                device,
                found,
                SDL_GPU_TEXTUREFORMAT_R16G16_INT,
                SDL_GPU_TEXTUREUSAGE_SAMPLER,
                (reduce.found[0], reduce.found[1]),
            )?;
            Ok(made)
        }
    }

    /// `engine` with the pass, still without its textures.
    unsafe fn with(
        device: Device,
        engine: Box<dyn Engine>,
        reduce: Reduce,
        size: (u32, u32),
    ) -> Result<Self, String> {
        let mut made = Self {
            device,
            engine: Some(engine),
            luma: ptr::null_mut(),
            found: ptr::null_mut(),
            reduce,
            blocks: blocks(size),
            pipeline: ptr::null_mut(),
            sampler: ptr::null_mut(),
        };
        let code = include_bytes!("../../frame_gen/reduce.spv");
        // SAFETY: a live device; the shipped SPIR-V with the counts it declares.
        unsafe {
            made.sampler = SDL_CreateGPUSampler(device.0, &SDL_GPUSamplerCreateInfo::default());
            made.pipeline = SDL_CreateGPUComputePipeline(
                device.0,
                &SDL_GPUComputePipelineCreateInfo {
                    code_size: code.len(),
                    code: code.as_ptr(),
                    entrypoint: c"reduce".as_ptr(),
                    format: SDL_GPU_SHADERFORMAT_SPIRV,
                    num_samplers: 1,
                    num_readwrite_storage_textures: 1,
                    num_uniform_buffers: 1,
                    threadcount_x: 8,
                    threadcount_y: 8,
                    threadcount_z: 1,
                    ..Default::default()
                },
            );
        }
        if made.sampler.is_null() || made.pipeline.is_null() {
            return Err(failed("the pass for the driver's vectors"));
        }
        Ok(made)
    }

    /// The engine's vectors as the contract's into `to`, one texel a block.
    ///
    /// # Safety
    /// `commands` is this thread's, `to` a live texture passes can write.
    pub unsafe fn reduce(&self, commands: *mut SDL_GPUCommandBuffer, to: Texture) {
        // SAFETY: the caller's contract; the rest is this device's own.
        unsafe {
            SDL_PushGPUComputeUniformData(
                commands,
                0,
                (&raw const self.reduce).cast(),
                size_of::<Reduce>() as u32,
            );
            let target = SDL_GPUStorageTextureReadWriteBinding {
                texture: to,
                ..Default::default()
            };
            let run = SDL_BeginGPUComputePass(commands, &target, 1, ptr::null(), 0);
            SDL_BindGPUComputePipeline(run, self.pipeline);
            let found = SDL_GPUTextureSamplerBinding {
                texture: self.found,
                sampler: self.sampler,
            };
            SDL_BindGPUComputeSamplers(run, 0, &found, 1);
            let (across, down) = self.blocks;
            SDL_DispatchGPUCompute(run, across.div_ceil(8), down.div_ceil(8), 1);
            SDL_EndGPUComputePass(run);
        }
    }

    pub fn engine(&mut self) -> Result<&mut (dyn Engine + 'static), String> {
        self.engine.as_deref_mut().ok_or("no engine".into())
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: this device's own objects, not used from here on; SDL keeps what the GPU uses.
        unsafe {
            for texture in [self.luma, self.found] {
                if !texture.is_null() {
                    SDL_ReleaseGPUTexture(self.device.0, texture);
                }
            }
            if !self.pipeline.is_null() {
                SDL_ReleaseGPUComputePipeline(self.device.0, self.pipeline);
            }
            if !self.sampler.is_null() {
                SDL_ReleaseGPUSampler(self.device.0, self.sampler);
            }
            // The images go with the engine: SDL's last work with them has to be over.
            let last = self
                .device
                .commands()
                .and_then(|commands| self.device.submit_fenced(commands));
            if last.is_ok_and(|last| last.wait()) {
                self.engine = None;
            } else if let Some(engine) = self.engine.take() {
                eprintln!(
                    "frame generation: the renderer does not end; optical flow's memory stays"
                );
                std::mem::forget(engine);
            }
        }
    }
}

/// SDL's mutex around the device's queues.
struct Lock(*mut SDL_Mutex);
// SAFETY: a mutex is for every thread.
unsafe impl Send for Lock {}

impl Lock {
    fn under(&self, work: &mut dyn FnMut()) {
        // SAFETY: SDL's own live mutex.
        unsafe { SDL_LockMutex(self.0) };
        work();
        // SAFETY: locked above, on this thread.
        unsafe { SDL_UnlockMutex(self.0) };
    }
}

#[cfg(test)]
pub(super) mod tests;
