//! Frame generation on SDL's GPU renderer (Vulkan): the shared passes (`src/frame_gen/passes.hlsl`)
//! after each picture, and a predicted picture written into planes of its own
//! (`src/frame_gen/moved.hlsl`), which the plane pass then draws like a decoded one.
//!
//! Everything is recorded into command buffers of its own and nothing here waits for the GPU on
//! the presenting thread: the queue keeps the order. Pipelines and the self-test are made on a
//! thread, so the stream's first pictures don't wait for them either.

use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_core::frame_gen::{
    BLOCK, MAX_SEARCH_EDGE, MIN_RIGHT, Method, Search, TEST_HEIGHT, TEST_WIDTH, Trial, Vector,
    choose, score_at, search_size_within, search_sizes, test_pictures, test_size, try_sizes,
};
use sdl3_sys::everything::*;

use super::engine::{self, Driver};
use crate::motion_search::Fed;
use crate::motion_search::vk_nv::Waker;

/// The edge of the HUD's and the detail's cells, in searched pixels.
const CELL: u32 = 8;
/// Pictures kept: the HUD is what stood still in all of them.
const LUMAS: usize = 4;
const LUMA_LEVELS: u32 = 5;
/// `passes.hlsl`'s flags.
const LAST: u32 = 1;
const LESS_CAMERA: u32 = 2;
/// One picture in this many has its GPU time measured.
const MEASURE_EVERY: u64 = 30;

const VECTORS: SDL_GPUTextureFormat = SDL_GPU_TEXTUREFORMAT_R16G16B16A16_FLOAT;
/// The planes a predicted picture can be written in: one and two channels, 8 and 16 bits.
const PLANES: [SDL_GPUTextureFormat; 4] = [
    SDL_GPU_TEXTUREFORMAT_R8_UNORM,
    SDL_GPU_TEXTUREFORMAT_R8G8_UNORM,
    SDL_GPU_TEXTUREFORMAT_R16_UNORM,
    SDL_GPU_TEXTUREFORMAT_R16G16_UNORM,
];

/// The planes of the stream's pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub luma: (u32, u32),
    pub chroma: (u32, u32),
    /// 16-bit texels.
    pub deep: bool,
    /// Both chromas in one plane.
    pub paired: bool,
}

impl Shape {
    fn planes(&self) -> usize {
        if self.paired { 2 } else { 3 }
    }

    fn format(&self, plane: usize) -> SDL_GPUTextureFormat {
        PLANES[usize::from(self.deep) * 2 + usize::from(self.paired && plane > 0)]
    }

    fn size(&self, plane: usize) -> (u32, u32) {
        if plane == 0 { self.luma } else { self.chroma }
    }
}

/// The compute passes, in `SHADERS`' order.
#[derive(Clone, Copy)]
enum Pass {
    Search,
    Cells,
    Hud,
    Middle,
    Fill,
    Errors,
    Gate,
    Compare,
    Finish,
}

/// Each pass's code, name, textures read and group size.
#[allow(clippy::type_complexity)]
const SHADERS: [(&[u8], &std::ffi::CStr, u32, (u32, u32)); 9] = [
    (
        include_bytes!("../../frame_gen/search.spv"),
        c"search",
        4,
        (8, 8),
    ),
    (
        include_bytes!("../../frame_gen/cells.spv"),
        c"cells",
        4,
        (8, 8),
    ),
    (include_bytes!("../../frame_gen/hud.spv"), c"hud", 2, (8, 8)),
    (
        include_bytes!("../../frame_gen/middle.spv"),
        c"middle",
        2,
        (64, 1),
    ),
    (
        include_bytes!("../../frame_gen/fill.spv"),
        c"fill",
        3,
        (8, 8),
    ),
    (
        include_bytes!("../../frame_gen/errors.spv"),
        c"errors",
        3,
        (8, 8),
    ),
    (
        include_bytes!("../../frame_gen/gate.spv"),
        c"gate",
        3,
        (8, 8),
    ),
    (
        include_bytes!("../../frame_gen/compare.spv"),
        c"compare",
        2,
        (64, 1),
    ),
    (
        include_bytes!("../../frame_gen/finish.spv"),
        c"finish",
        3,
        (8, 8),
    ),
];

pub(super) type Texture = *mut SDL_GPUTexture;

/// A pass, what it reads and writes, and how many texels (invocations) it works on.
struct Step<'a>(Pass, &'a [Texture], Texture, (u32, u32));

/// The device of the renderer that owns everything here; it outlives it all (`Backend`'s owner
/// lets go before the renderer does).
#[derive(Clone, Copy)]
pub struct Device(pub(super) *mut SDL_GPUDevice);
// SAFETY: SDL's Vulkan device takes command buffers from several threads, each used on the one it
// was acquired on, and its fences may be waited for anywhere.
unsafe impl Send for Device {}

pub(super) fn failed(what: &str) -> String {
    format!("{what}: {}", crate::sdl::error())
}

impl Device {
    pub(super) fn texture(
        self,
        format: SDL_GPUTextureFormat,
        usage: SDL_GPUTextureUsageFlags,
        (width, height): (u32, u32),
        levels: u32,
    ) -> Result<Texture, String> {
        // SAFETY: a live device.
        let made = unsafe {
            SDL_CreateGPUTexture(
                self.0,
                &SDL_GPUTextureCreateInfo {
                    r#type: SDL_GPU_TEXTURETYPE_2D,
                    format,
                    usage,
                    width,
                    height,
                    layer_count_or_depth: 1,
                    num_levels: levels,
                    sample_count: SDL_GPU_SAMPLECOUNT_1,
                    ..Default::default()
                },
            )
        };
        if made.is_null() {
            Err(failed("no texture"))
        } else {
            Ok(made)
        }
    }

    pub(super) fn commands(self) -> Result<*mut SDL_GPUCommandBuffer, String> {
        // SAFETY: a live device.
        let commands = unsafe { SDL_AcquireGPUCommandBuffer(self.0) };
        if commands.is_null() {
            Err(failed("no command buffer"))
        } else {
            Ok(commands)
        }
    }

    /// Submits and returns the fence behind it.
    pub(super) unsafe fn submit_fenced(
        self,
        commands: *mut SDL_GPUCommandBuffer,
    ) -> Result<Fence, String> {
        // SAFETY: the caller's command buffer of this device and thread.
        let fence = unsafe { SDL_SubmitGPUCommandBufferAndAcquireFence(commands) };
        if fence.is_null() {
            Err(failed("the work cannot be submitted"))
        } else {
            Ok(Fence(self, fence))
        }
    }
}

pub(super) struct Fence(Device, *mut SDL_GPUFence);
// SAFETY: as `Device`; nothing changes it.
unsafe impl Send for Fence {}
// SAFETY: as above.
unsafe impl Sync for Fence {}

impl Fence {
    pub(super) fn wait(&self) -> bool {
        // SAFETY: a live fence of a live device.
        unsafe { SDL_WaitForGPUFences(self.0.0, true, &self.1, 1) }
    }

    fn passed(&self) -> bool {
        // SAFETY: as `wait`.
        unsafe { SDL_QueryGPUFence(self.0.0, self.1) }
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        // SAFETY: as `wait`; nobody else has it.
        unsafe { SDL_ReleaseGPUFence(self.0.0, self.1) };
    }
}

/// What does not depend on the stream's size.
struct Pipelines {
    device: Device,
    compute: [*mut SDL_GPUComputePipeline; 9],
    /// By `PLANES`; null where the device cannot draw into that format.
    moved: [*mut SDL_GPUGraphicsPipeline; 4],
    /// A luma plane with low 10-bit codes into the search's.
    low: *mut SDL_GPUGraphicsPipeline,
    sampler: *mut SDL_GPUSampler,
}
// SAFETY: as `Device`.
unsafe impl Send for Pipelines {}

impl Pipelines {
    fn new(device: Device) -> Result<Self, String> {
        let mut made = Self {
            device,
            compute: [ptr::null_mut(); 9],
            moved: [ptr::null_mut(); 4],
            low: ptr::null_mut(),
            sampler: ptr::null_mut(),
        };
        // SAFETY: a live device; the shaders are the shipped SPIR-V with the counts it declares.
        unsafe {
            made.sampler = SDL_CreateGPUSampler(
                device.0,
                &SDL_GPUSamplerCreateInfo {
                    min_filter: SDL_GPU_FILTER_LINEAR,
                    mag_filter: SDL_GPU_FILTER_LINEAR,
                    mipmap_mode: SDL_GPU_SAMPLERMIPMAPMODE_NEAREST,
                    address_mode_u: SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE,
                    address_mode_v: SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE,
                    address_mode_w: SDL_GPU_SAMPLERADDRESSMODE_CLAMP_TO_EDGE,
                    max_lod: LUMA_LEVELS as f32,
                    ..Default::default()
                },
            );
            if made.sampler.is_null() {
                return Err(failed("no sampler"));
            }
            for (pipeline, (code, name, samplers, group)) in made.compute.iter_mut().zip(SHADERS) {
                *pipeline = SDL_CreateGPUComputePipeline(
                    device.0,
                    &SDL_GPUComputePipelineCreateInfo {
                        code_size: code.len(),
                        code: code.as_ptr(),
                        entrypoint: name.as_ptr(),
                        format: SDL_GPU_SHADERFORMAT_SPIRV,
                        num_samplers: samplers,
                        num_readwrite_storage_textures: 1,
                        num_uniform_buffers: 1,
                        threadcount_x: group.0,
                        threadcount_y: group.1,
                        threadcount_z: 1,
                        ..Default::default()
                    },
                );
                if pipeline.is_null() {
                    return Err(failed(&format!("the {} pass", name.to_string_lossy())));
                }
            }
            made.make_drawn()?;
        }
        Ok(made)
    }

    /// The pipelines that draw.
    unsafe fn make_drawn(&mut self) -> Result<(), String> {
        // One with textures is a fragment shader.
        let shader = |code: &'static [u8], name: &std::ffi::CStr, textures: u32| {
            // SAFETY: a live device and the shipped SPIR-V.
            unsafe {
                SDL_CreateGPUShader(
                    self.device.0,
                    &SDL_GPUShaderCreateInfo {
                        code_size: code.len(),
                        code: code.as_ptr(),
                        entrypoint: name.as_ptr(),
                        format: SDL_GPU_SHADERFORMAT_SPIRV,
                        stage: if textures > 0 {
                            SDL_GPU_SHADERSTAGE_FRAGMENT
                        } else {
                            SDL_GPU_SHADERSTAGE_VERTEX
                        },
                        num_samplers: textures,
                        num_uniform_buffers: u32::from(textures > 0),
                        ..Default::default()
                    },
                )
            }
        };
        let vertex = shader(include_bytes!("../../frame_gen/corner.spv"), c"corner", 0);
        let moved = shader(include_bytes!("../../frame_gen/moved.spv"), c"moved", 3);
        let low = shader(include_bytes!("../../frame_gen/low.spv"), c"low", 1);
        let mut result = Ok(());
        // SAFETY: a live device and its own shaders, released once the pipelines have them.
        unsafe {
            if vertex.is_null() || moved.is_null() || low.is_null() {
                result = Err(failed("the drawing shader"));
            } else {
                let all = (self.moved.iter_mut().zip(PLANES))
                    .map(|(pipeline, format)| (pipeline, format, moved))
                    .chain([(&mut self.low, PLANES[0], low)]);
                for (pipeline, format, fragment) in all {
                    if !SDL_GPUTextureSupportsFormat(
                        self.device.0,
                        format,
                        SDL_GPU_TEXTURETYPE_2D,
                        SDL_GPU_TEXTUREUSAGE_SAMPLER | SDL_GPU_TEXTUREUSAGE_COLOR_TARGET,
                    ) {
                        continue;
                    }
                    let target = SDL_GPUColorTargetDescription {
                        format,
                        ..Default::default()
                    };
                    *pipeline = SDL_CreateGPUGraphicsPipeline(
                        self.device.0,
                        &SDL_GPUGraphicsPipelineCreateInfo {
                            vertex_shader: vertex,
                            fragment_shader: fragment,
                            primitive_type: SDL_GPU_PRIMITIVETYPE_TRIANGLELIST,
                            target_info: SDL_GPUGraphicsPipelineTargetInfo {
                                color_target_descriptions: &target,
                                num_color_targets: 1,
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                    );
                    if pipeline.is_null() {
                        result = Err(failed("the drawing pipeline"));
                    }
                }
            }
            for shader in [vertex, moved, low] {
                if !shader.is_null() {
                    SDL_ReleaseGPUShader(self.device.0, shader);
                }
            }
        }
        result
    }
}

impl Drop for Pipelines {
    fn drop(&mut self) {
        // SAFETY: this device's own objects; SDL keeps them until the GPU is done.
        unsafe {
            for pipeline in self.compute.into_iter().filter(|p| !p.is_null()) {
                SDL_ReleaseGPUComputePipeline(self.device.0, pipeline);
            }
            let drawn = self.moved.into_iter().chain([self.low]);
            for pipeline in drawn.filter(|p| !p.is_null()) {
                SDL_ReleaseGPUGraphicsPipeline(self.device.0, pipeline);
            }
            if !self.sampler.is_null() {
                SDL_ReleaseGPUSampler(self.device.0, self.sampler);
            }
        }
    }
}

/// The textures for pictures searched at one size.
struct Textures {
    device: Device,
    size: (u32, u32),
    blocks: (u32, u32),
    cells: (u32, u32),
    luma: [Texture; LUMAS],
    coarse: [Texture; 2],
    found: Texture,
    detail: Texture,
    /// This picture's and the last one's, taking turns.
    hud: [Texture; 2],
    filled: [Texture; 2],
    middle: Texture,
    errors: Texture,
    gate: Texture,
    /// What `compare` said, one texel.
    compared: Texture,
    /// In turns, like the HUD: the held picture's is drawn from while the next one may be a repeat.
    motion: [Texture; 2],
    all: Vec<Texture>,
}
// SAFETY: as `Device`.
unsafe impl Send for Textures {}

impl Textures {
    fn new(device: Device, size: (u32, u32)) -> Result<Self, String> {
        let per = |edge: u32| (size.0.div_ceil(edge), size.1.div_ceil(edge));
        let (blocks, cells) = (per(BLOCK as u32), per(CELL));
        let none = ptr::null_mut();
        let mut made = Self {
            device,
            size,
            blocks,
            cells,
            luma: [none; LUMAS],
            coarse: [none; 2],
            found: none,
            detail: none,
            hud: [none; 2],
            filled: [none; 2],
            middle: none,
            errors: none,
            gate: none,
            compared: none,
            motion: [none; 2],
            all: Vec::new(),
        };
        for slot in 0..LUMAS {
            made.luma[slot] = made.keep(device.texture(
                SDL_GPU_TEXTUREFORMAT_R8_UNORM,
                SDL_GPU_TEXTUREUSAGE_SAMPLER | SDL_GPU_TEXTUREUSAGE_COLOR_TARGET,
                size,
                LUMA_LEVELS,
            )?);
        }
        let mut written = |size| {
            let texture = device.texture(
                VECTORS,
                SDL_GPU_TEXTUREUSAGE_SAMPLER | SDL_GPU_TEXTUREUSAGE_COMPUTE_STORAGE_WRITE,
                size,
                1,
            )?;
            Ok::<_, String>(made.keep(texture))
        };
        let one = (1, 1);
        let sizes = [
            blocks, blocks, blocks, cells, cells, cells, blocks, blocks, one, blocks, blocks,
            blocks, one, blocks,
        ];
        let mut textures = [none; 14];
        for (texture, size) in textures.iter_mut().zip(sizes) {
            *texture = written(size)?;
        }
        let [
            a,
            b,
            found,
            detail,
            hud,
            hud_was,
            filled,
            filled_was,
            middle,
            errors,
            gate,
            motion,
            compared,
            motion_was,
        ] = textures;
        made.coarse = [a, b];
        made.found = found;
        made.detail = detail;
        made.hud = [hud, hud_was];
        made.filled = [filled, filled_was];
        made.middle = middle;
        made.errors = errors;
        made.gate = gate;
        made.compared = compared;
        made.motion = [motion, motion_was];
        Ok(made)
    }

    fn keep(&mut self, texture: Texture) -> Texture {
        self.all.push(texture);
        texture
    }
}

impl Drop for Textures {
    fn drop(&mut self) {
        for &texture in &self.all {
            // SAFETY: this device's own texture; SDL keeps it until the GPU is done.
            unsafe { SDL_ReleaseGPUTexture(self.device.0, texture) };
        }
    }
}

/// `passes.hlsl`'s constants.
#[repr(C)]
struct Constants {
    size: [f32; 2],
    level: u32,
    flags: u32,
}

/// `moved.hlsl`'s constants.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Moved {
    frame_gen: [f32; 4],
    grid: [f32; 4],
    extent: [f32; 4],
}

impl Moved {
    fn new(phase: f32, searched: (u32, u32), plane: (u32, u32), visible: (f32, f32)) -> Self {
        let part = |size: u32, edge: u32| size as f32 / (size.div_ceil(edge) * edge) as f32;
        Self {
            frame_gen: [phase, 0.0, 0.0, 0.0],
            grid: [
                part(searched.0, BLOCK as u32),
                part(searched.1, BLOCK as u32),
                part(searched.0, CELL),
                part(searched.1, CELL),
            ],
            extent: [
                plane.0 as f32,
                plane.1 as f32,
                plane.0 as f32 * visible.0,
                plane.1 as f32 * visible.1,
            ],
        }
    }
}

/// The GPU's work for one stream.
pub struct SdlGpu {
    // Declared first, dropped first: the thread waits for this device's fences.
    clock: Clock,
    textures: Textures,
    pipelines: Pipelines,
    device: Device,
    /// The next pictures have their codes in the low bits (`ShownPlanes::low`).
    pub low: bool,
    /// The longest edge a picture is searched at, and the sizes there are for the stream's
    /// (`frame_gen::search_sizes`).
    edge: u32,
    pub sizes: Vec<(u32, u32)>,
    /// The driver's search was wanted, and is missing only because the renderer was made before
    /// (`sdl::optical_flow_missing`).
    pub needs_reconnect: bool,
    /// The planes the last predicted picture was written into, for pictures of this shape.
    written: Option<(Shape, Planes)>,
    /// Different pictures before the newest, since the start or a gap: its place in the rings.
    pictures: u64,
    /// The newest picture, while it may still turn out to be the one before again, which gives its place
    /// to the next.
    newest: Option<u32>,
    /// The pictures whose motion and HUD are kept, in turns.
    kept: [Option<u32>; 2],
    answers: Answers,
    /// The driver's own search, when that is the one in use.
    driver: Option<Driver>,
    /// What the end of a search and of its check calls.
    waker: Option<Waker>,
    /// It has not answered yet for the newest picture, whose check is still to be done: with the
    /// camera's motion left out or not.
    pending: Option<bool>,
}

/// A picture's work, handed to the GPU in parts: another program's, the desktop's drawing of that picture
/// above all, gets its turn between two of them. One long search held it up by all of its time.
struct Parts {
    device: Device,
    commands: *mut SDL_GPUCommandBuffer,
    /// They are measured: the fence before the first one, and those behind the ones so far.
    timed: bool,
    fences: Vec<Fence>,
}

impl Parts {
    fn new(device: Device, timed: bool) -> Result<Self, String> {
        Ok(Self {
            device,
            commands: device.commands()?,
            timed,
            fences: Vec::new(),
        })
    }

    /// When they are measured, an empty command buffer, whose fence says when the work before them was
    /// done. Right before the first one is handed over: what this thread does until then is no work of the
    /// chip's.
    fn mark(&mut self) -> Result<(), String> {
        if self.timed && self.fences.is_empty() {
            // SAFETY: this thread's command buffer.
            let before = unsafe { self.device.submit_fenced(self.device.commands()?) }?;
            self.fences.push(before);
        }
        Ok(())
    }

    /// Hands over what there is; the rest is another part.
    fn cut(&mut self) -> Result<(), String> {
        self.mark()?;
        let next = self.device.commands()?;
        let part = std::mem::replace(&mut self.commands, next);
        // SAFETY: this thread's command buffer, with nothing begun in it.
        unsafe {
            if self.timed {
                self.fences.push(self.device.submit_fenced(part)?);
            } else if !SDL_SubmitGPUCommandBuffer(part) {
                return Err(failed("the work cannot be submitted"));
            }
        }
        Ok(())
    }

    /// Hands over the last one: the fence behind it, and those of the measurement.
    fn end(mut self) -> Result<(Vec<Fence>, Fence), String> {
        self.mark()?;
        let last = std::mem::replace(&mut self.commands, ptr::null_mut());
        // SAFETY: as in `cut`.
        let after = unsafe { self.device.submit_fenced(last) }?;
        Ok((std::mem::take(&mut self.fences), after))
    }
}

impl Drop for Parts {
    fn drop(&mut self) {
        if !self.commands.is_null() {
            // SAFETY: this thread's command buffer, given up after an error.
            unsafe { SDL_CancelGPUCommandBuffer(self.commands) };
        }
    }
}

/// What `compare` said, on its way from the GPU.
struct Answers {
    device: Device,
    /// In turns: the last picture's may still be written when the next one is asked about.
    buffers: [*mut SDL_GPUTransferBuffer; 3],
    at: usize,
    asked: Option<(u32, Arc<Fence>)>,
}
// SAFETY: as `Device`.
unsafe impl Send for Answers {}

/// A texel of `VECTORS`.
const ANSWER: u32 = 8;

impl Answers {
    fn new(device: Device) -> Result<Self, String> {
        let mut made = Self {
            device,
            buffers: [ptr::null_mut(); 3],
            at: 0,
            asked: None,
        };
        for buffer in &mut made.buffers {
            // SAFETY: a live device.
            *buffer = unsafe {
                SDL_CreateGPUTransferBuffer(
                    device.0,
                    &SDL_GPUTransferBufferCreateInfo {
                        usage: SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD,
                        size: ANSWER,
                        ..Default::default()
                    },
                )
            };
            if buffer.is_null() {
                return Err(failed("no transfer buffer"));
            }
        }
        Ok(made)
    }

    /// Has the texel copied after the work in `commands`.
    unsafe fn ask(&mut self, commands: *mut SDL_GPUCommandBuffer, texture: Texture) {
        self.asked = None;
        self.at = (self.at + 1) % self.buffers.len();
        // SAFETY: the caller's command buffer, this device's own texture and buffer.
        unsafe {
            let copy = SDL_BeginGPUCopyPass(commands);
            SDL_DownloadFromGPUTexture(
                copy,
                &SDL_GPUTextureRegion {
                    texture,
                    w: 1,
                    h: 1,
                    d: 1,
                    ..Default::default()
                },
                &SDL_GPUTextureTransferInfo {
                    transfer_buffer: self.buffers[self.at],
                    ..Default::default()
                },
            );
            SDL_EndGPUCopyPass(copy);
        }
    }

    /// The picture asked about and the two numbers, once they are there.
    fn take(&mut self) -> Option<(u32, [f32; 2])> {
        let (number, _) = self.asked.take_if(|(_, fence)| fence.passed())?;
        // SAFETY: the GPU is done with the buffer, which holds one texel.
        unsafe {
            let mapped = SDL_MapGPUTransferBuffer(self.device.0, self.buffers[self.at], false);
            if mapped.is_null() {
                return None;
            }
            let halves = *mapped.cast::<[u16; 2]>();
            SDL_UnmapGPUTransferBuffer(self.device.0, self.buffers[self.at]);
            Some((number, halves.map(half)))
        }
    }
}

impl Drop for Answers {
    fn drop(&mut self) {
        for buffer in self.buffers.into_iter().filter(|b| !b.is_null()) {
            // SAFETY: this device's own; SDL keeps it until the GPU is done.
            unsafe { SDL_ReleaseGPUTransferBuffer(self.device.0, buffer) };
        }
    }
}

/// Owned planes.
struct Planes(Device, [Texture; 3]);
// SAFETY: as `Device`.
unsafe impl Send for Planes {}

impl Drop for Planes {
    fn drop(&mut self) {
        for texture in self.1.into_iter().filter(|t| !t.is_null()) {
            // SAFETY: as `Textures`.
            unsafe { SDL_ReleaseGPUTexture(self.0.0, texture) };
        }
    }
}

impl SdlGpu {
    fn new(device: Device, pipelines: Pipelines, size: (u32, u32)) -> Result<Self, String> {
        Ok(Self {
            clock: Clock::new(),
            textures: Textures::new(device, size)?,
            pipelines,
            device,
            low: false,
            edge: MAX_SEARCH_EDGE,
            sizes: Vec::new(),
            needs_reconnect: false,
            written: None,
            pictures: 0,
            newest: None,
            kept: [None; 2],
            answers: Answers::new(device)?,
            driver: None,
            waker: None,
            pending: None,
        })
    }

    /// With a search in place of the driver's.
    #[cfg(test)]
    pub(super) fn with_driver(
        device: Device,
        size: (u32, u32),
        driver: Driver,
    ) -> Result<Self, String> {
        let made = Self::new(device, Pipelines::new(device)?, size)?;
        Ok(Self {
            driver: Some(driver),
            ..made
        })
    }

    /// The next picture does not follow the last one.
    pub fn forget(&mut self) {
        self.pictures = 0;
        self.newest = None;
        self.kept = [None; 2];
        self.answers.asked = None;
        self.pending = None;
        if let Some(Ok(engine)) = self.driver.as_mut().map(Driver::engine) {
            engine.forget();
        }
    }

    /// From here on `search` is the one in use, for pictures no longer than `edge`: the driver's only if
    /// it was chosen when they were tried, ours always. `waker` is called when a search ends and when its
    /// check does, whose answer [`Self::compared`] has then.
    pub fn use_search(&mut self, search: Search, edge: u32, waker: Waker) -> Result<(), String> {
        self.forget();
        self.edge = edge;
        self.waker = Some(waker.clone());
        if search != engine::SEARCH {
            self.driver = None;
            return Ok(());
        }
        let driver = self.driver.as_mut().ok_or("it is not ready")?;
        driver.engine()?.wake(waker)
    }

    /// The stream goes on at another size; `make` makes the driver's search for it.
    fn resize(
        &mut self,
        size: (u32, u32),
        make: impl FnOnce(Device, (u32, u32)) -> Result<Driver, String>,
    ) -> Result<(), String> {
        let driver = self.driver.take();
        self.search_at(size)?;
        if driver.is_some() {
            let mut driver = make(self.device, size)?;
            if let Some(waker) = &self.waker {
                driver.engine()?.wake(waker.clone())?;
            }
            self.driver = Some(driver);
        }
        Ok(())
    }

    /// The driver still searches the newest picture's motion: [`Self::poll`] says when it is there.
    pub fn searching(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the driver still searches, be it for a picture that was given up.
    pub fn busy(&mut self) -> Result<bool, String> {
        match &mut self.driver {
            Some(driver) => driver.engine()?.busy(),
            None => Ok(false),
        }
    }

    /// True once when the driver's search is over and the newest picture can be moved on. Never waits.
    ///
    /// # Safety
    /// As [`Self::picture`].
    pub unsafe fn poll(&mut self) -> Result<bool, String> {
        let (Some(less_camera), Some(driver)) = (self.pending, self.driver.as_mut()) else {
            return Ok(false);
        };
        if !driver.engine()?.vectors()? {
            return Ok(false);
        }
        self.pending = None;
        let mut parts = Parts::new(self.device, self.is_timed())?;
        // SAFETY: this thread's command buffer and this device's own textures.
        unsafe {
            if let Some(driver) = &self.driver {
                driver.reduce(parts.commands, self.textures.found);
            }
            self.check(&mut parts, less_camera)?;
            self.submit_search(parts, true)?;
        }
        Ok(true)
    }

    /// The driver's turn with the picture that was just taken in.
    ///
    /// # Safety
    /// As [`Self::picture`], whose work is submitted.
    unsafe fn ask_driver(&mut self, less_camera: bool) -> Result<(), String> {
        let driver = self.driver.as_mut().ok_or("no search of the driver")?;
        // SAFETY: the caller's contract.
        match unsafe { driver.engine()?.feed() }? {
            Fed::First => {}
            Fed::Searching => self.pending = Some(less_camera),
            // The next one starts anew.
            Fed::Busy => self.forget(),
        }
        Ok(())
    }

    /// Picture `number`, the newest, was the one before again: the next is compared with that one.
    pub fn again(&mut self, number: u32) -> Result<(), String> {
        if self.newest.take_if(|newest| *newest == number).is_some()
            && let Some(driver) = &mut self.driver
        {
            driver.engine()?.again();
        }
        Ok(())
    }

    /// What the comparison of a picture with the last different one said, once it is known: its number,
    /// and `compare`'s two shares.
    pub fn compared(&mut self) -> Option<(u32, [f32; 2])> {
        self.answers.take()
    }

    /// The stream's newest picture, `number`, is in `luma`, `visible` of its texels from the top left:
    /// searches its motion from the last different one. True when there is one to draw from; a search of
    /// the driver answers later ([`Self::poll`]).
    ///
    /// # Safety
    /// `luma` is a live texture of this device that can be sampled, and this the renderer's thread.
    pub unsafe fn picture(
        &mut self,
        number: u32,
        luma: Texture,
        visible: (u32, u32),
        less_camera: bool,
    ) -> Result<bool, String> {
        let size = search_size_within(visible.0, visible.1, self.edge);
        if size != self.textures.size {
            // SAFETY: the caller's device.
            self.resize(size, |device, size| unsafe { Driver::new(device, size) })?;
        }
        // SAFETY: the caller's promise.
        unsafe { self.ask(number, luma, visible, less_camera) }.map(|(found, _)| found)
    }

    /// [`Self::picture`] at the size of the moment, with the fence behind the work.
    unsafe fn ask(
        &mut self,
        number: u32,
        luma: Texture,
        visible: (u32, u32),
        less_camera: bool,
    ) -> Result<(bool, Arc<Fence>), String> {
        if self.pending.is_some() {
            // The last picture's motion came too late for it: this pair would skip its check.
            self.forget();
        }
        if self.newest.take().is_some() {
            self.pictures += 1;
        }
        if let Some(driver) = &self.driver {
            let to = driver.luma;
            let parts = Parts::new(self.device, false)?;
            // SAFETY: the caller's texture and this device's own, on this thread.
            unsafe {
                self.take_luma(parts.commands, luma, visible, self.luma(0), true);
                self.take_luma(parts.commands, luma, visible, to, false);
                self.newest = Some(number);
                let after = self.submit_search(parts, false)?;
                self.ask_driver(less_camera)?;
                return Ok((false, after));
            }
        }
        let found = self.pictures > 0;
        let mut parts = Parts::new(self.device, found && self.is_timed())?;
        // SAFETY: the caller's texture and this device's own, on this thread.
        unsafe {
            self.take_luma(parts.commands, luma, visible, self.luma(0), true);
            self.newest = Some(number);
            if found {
                parts.cut()?;
                self.search(&mut parts)?;
                self.check(&mut parts, less_camera)?;
            }
            Ok((found, self.submit_search(parts, found)?))
        }
    }

    /// Whether the clock measures the search to come. The first one of a stream is not of the kind to come.
    fn is_timed(&self) -> bool {
        self.pictures > 1 && self.clock.due(Work::Search)
    }

    /// Hands the last of the newest picture's work to the GPU: with a `check` in it, its motion can be drawn from,
    /// and its comparison is asked for.
    unsafe fn submit_search(&mut self, parts: Parts, check: bool) -> Result<Arc<Fence>, String> {
        let number = self.newest.filter(|_| check);
        if number.is_some() {
            // SAFETY: the caller's command buffer of this thread.
            unsafe { self.answers.ask(parts.commands, self.textures.compared) };
        }
        let (before, after) = parts.end()?;
        let after = Arc::new(after);
        if let Some(number) = number {
            self.kept[self.turn().0] = Some(number);
            self.answers.asked = Some((number, after.clone()));
        }
        if check {
            let waker = self.waker.clone();
            (self.clock).follow(Work::Search, before, after.clone(), waker);
        }
        Ok(after)
    }

    /// The luma `back` pictures ago, or the oldest there is.
    fn luma(&self, back: u64) -> Texture {
        let at = self.pictures - back.min(self.pictures);
        self.textures.luma[(at % LUMAS as u64) as usize]
    }

    /// Brings the visible part of a picture's luma to the search's size.
    unsafe fn take_luma(
        &self,
        commands: *mut SDL_GPUCommandBuffer,
        luma: Texture,
        visible: (u32, u32),
        to: Texture,
        levels: bool,
    ) {
        let (w, h) = self.textures.size;
        // SAFETY: the caller's, both live textures of this device.
        unsafe {
            if self.low {
                self.take_low_luma(commands, luma, visible, to);
                if levels {
                    SDL_GenerateMipmapsForGPUTexture(commands, to);
                }
                return;
            }
            // Linear: the mean of 2 x 2 texels at half the size.
            SDL_BlitGPUTexture(
                commands,
                &SDL_GPUBlitInfo {
                    source: SDL_GPUBlitRegion {
                        texture: luma,
                        w: visible.0,
                        h: visible.1,
                        ..Default::default()
                    },
                    destination: SDL_GPUBlitRegion {
                        texture: to,
                        w,
                        h,
                        ..Default::default()
                    },
                    load_op: SDL_GPU_LOADOP_DONT_CARE,
                    filter: SDL_GPU_FILTER_LINEAR,
                    ..Default::default()
                },
            );
            if levels {
                SDL_GenerateMipmapsForGPUTexture(commands, to);
            }
        }
    }

    /// [`Self::take_luma`] for 10-bit codes in the low bits.
    unsafe fn take_low_luma(
        &self,
        commands: *mut SDL_GPUCommandBuffer,
        luma: Texture,
        visible: (u32, u32),
        to: Texture,
    ) {
        let (w, h) = self.textures.size;
        let constants = Moved {
            frame_gen: [0.0; 4],
            grid: [0.0; 4],
            extent: [
                visible.0 as f32 / w as f32,
                visible.1 as f32 / h as f32,
                0.0,
                0.0,
            ],
        };
        // SAFETY: the caller's, both live textures of this device.
        unsafe {
            SDL_PushGPUFragmentUniformData(
                commands,
                0,
                (&raw const constants).cast(),
                size_of::<Moved>() as u32,
            );
            let target = SDL_GPUColorTargetInfo {
                texture: to,
                load_op: SDL_GPU_LOADOP_DONT_CARE,
                store_op: SDL_GPU_STOREOP_STORE,
                ..Default::default()
            };
            let pass = SDL_BeginGPURenderPass(commands, &target, 1, ptr::null());
            SDL_BindGPUGraphicsPipeline(pass, self.pipelines.low);
            let read = SDL_GPUTextureSamplerBinding {
                texture: luma,
                sampler: self.pipelines.sampler,
            };
            SDL_BindGPUFragmentSamplers(pass, 0, &read, 1);
            SDL_DrawGPUPrimitives(pass, 3, 1, 0, 0);
            SDL_EndGPURenderPass(pass);
        }
    }

    unsafe fn run(&self, commands: *mut SDL_GPUCommandBuffer, step: &Step, level: u32, flags: u32) {
        let &Step(pass, reads, writes, (across, down)) = step;
        let (w, h) = self.textures.size;
        let constants = Constants {
            size: [w as f32, h as f32],
            level,
            flags,
        };
        let samplers: Vec<_> = reads
            .iter()
            .map(|&texture| SDL_GPUTextureSamplerBinding {
                texture,
                sampler: self.pipelines.sampler,
            })
            .collect();
        debug_assert_eq!(samplers.len(), SHADERS[pass as usize].2 as usize);
        let group = SHADERS[pass as usize].3;
        // SAFETY: the caller's command buffer; textures and pipeline are this device's.
        unsafe {
            SDL_PushGPUComputeUniformData(
                commands,
                0,
                (&raw const constants).cast(),
                size_of::<Constants>() as u32,
            );
            let target = SDL_GPUStorageTextureReadWriteBinding {
                texture: writes,
                ..Default::default()
            };
            let run = SDL_BeginGPUComputePass(commands, &target, 1, ptr::null(), 0);
            SDL_BindGPUComputePipeline(run, self.pipelines.compute[pass as usize]);
            SDL_BindGPUComputeSamplers(run, 0, samplers.as_ptr(), samplers.len() as u32);
            SDL_DispatchGPUCompute(run, across.div_ceil(group.0), down.div_ceil(group.1), 1);
            SDL_EndGPUComputePass(run);
        }
    }

    /// Whether the last picture's results are of the picture before this one.
    fn last(&self) -> u32 {
        if self.pictures >= 2 { LAST } else { 0 }
    }

    fn turn(&self) -> (usize, usize) {
        let now = (self.pictures % 2) as usize;
        (now, 1 - now)
    }

    /// Our own search, coarse to fine, into `found`.
    unsafe fn search(&self, parts: &mut Parts) -> Result<(), String> {
        let t = &self.textures;
        let was = t.filled[self.turn().1];
        for level in (0..LUMA_LEVELS).rev() {
            let odd = level as usize % 2;
            let to = if level == 0 { t.found } else { t.coarse[odd] };
            // The finest works on level 0's blocks, the others on their own, twice as large each.
            let block = if level == 0 {
                BLOCK as u32
            } else {
                (BLOCK as u32 / 2) << level
            };
            let texels = (t.size.0.div_ceil(block), t.size.1.div_ceil(block));
            // SAFETY: the caller's command buffer.
            unsafe {
                self.run(
                    parts.commands,
                    &Step(
                        Pass::Search,
                        &[self.luma(0), self.luma(1), t.coarse[1 - odd], was],
                        to,
                        texels,
                    ),
                    level,
                    self.last(),
                );
            }
            parts.cut()?;
        }
        Ok(())
    }

    /// From `found` to `motion` and the HUD.
    unsafe fn check(&self, parts: &mut Parts, less_camera: bool) -> Result<(), String> {
        let t = &self.textures;
        let (now, was) = self.turn();
        let flags = self.last() | if less_camera { LESS_CAMERA } else { 0 };
        let (hud, filled) = (t.hud[now], t.filled[now]);
        let (blocks, cells) = (t.blocks, t.cells);
        let lumas = [0, 1, 2, 3].map(|back| self.luma(back));
        // One group whatever the size.
        let one = (1, 1);
        for step in [
            // A group for each 2 x 2 cells.
            Step(Pass::Cells, &lumas, t.detail, (cells.0 * 4, cells.1 * 4)),
            Step(Pass::Hud, &[t.detail, t.hud[was]], hud, cells),
            Step(Pass::Middle, &[t.found, hud], t.middle, one),
            Step(Pass::Fill, &[t.found, hud, t.middle], filled, blocks),
            Step(
                Pass::Errors,
                &[lumas[0], lumas[1], filled],
                t.errors,
                blocks,
            ),
            Step(
                Pass::Gate,
                &[t.errors, filled, t.filled[was]],
                t.gate,
                blocks,
            ),
            Step(Pass::Compare, &[t.errors, t.gate], t.compared, one),
            Step(
                Pass::Finish,
                &[filled, t.gate, t.middle],
                t.motion[now],
                blocks,
            ),
        ] {
            // SAFETY: the caller's command buffer.
            unsafe { self.run(parts.commands, &step, 0, flags) };
            if step.0 as usize != Pass::Finish as usize {
                parts.cut()?;
            }
        }
        Ok(())
    }

    /// Writes the picture in `planes` moved on by `phase` into planes of the same shape and
    /// returns them, for the draws until the next call. The motion is picture `number`'s: the one in
    /// `planes`, or the one that is there again. None when it is not kept.
    ///
    /// # Safety
    /// As [`Self::picture`].
    pub unsafe fn moved(
        &mut self,
        number: u32,
        planes: [Texture; 3],
        shape: Shape,
        visible: (u32, u32),
        phase: f32,
    ) -> Result<Option<[Texture; 3]>, String> {
        let Some(kept) = self.kept.iter().position(|kept| *kept == Some(number)) else {
            return Ok(None);
        };
        if self.written.as_ref().is_none_or(|(made, _)| *made != shape) {
            let mut textures = Planes(self.device, [ptr::null_mut(); 3]);
            for plane in 0..shape.planes() {
                textures.1[plane] = self.device.texture(
                    shape.format(plane),
                    SDL_GPU_TEXTUREUSAGE_SAMPLER | SDL_GPU_TEXTUREUSAGE_COLOR_TARGET,
                    shape.size(plane),
                    1,
                )?;
            }
            self.written = Some((shape, textures));
        }
        let Some((_, Planes(_, written))) = &self.written else {
            return Err("no planes".into());
        };
        let written = *written;
        let parts = Parts::new(self.device, self.clock.due(Work::Draw))?;
        let commands = parts.commands;
        let share = (
            visible.0 as f32 / shape.luma.0.max(1) as f32,
            visible.1 as f32 / shape.luma.1.max(1) as f32,
        );
        let (motion, still) = (self.textures.motion[kept], self.textures.hud[kept]);
        // SAFETY: the caller's planes and this device's own objects, on this thread.
        unsafe {
            for plane in 0..shape.planes() {
                let format = PLANES
                    .iter()
                    .position(|&format| format == shape.format(plane))
                    .unwrap_or(0);
                let pipeline = self.pipelines.moved[format];
                if pipeline.is_null() {
                    return Err("the graphics chip cannot draw into planes of this depth".into());
                }
                let constants = Moved::new(phase, self.textures.size, shape.size(plane), share);
                SDL_PushGPUFragmentUniformData(
                    commands,
                    0,
                    (&raw const constants).cast(),
                    size_of::<Moved>() as u32,
                );
                let pass = SDL_BeginGPURenderPass(
                    commands,
                    &SDL_GPUColorTargetInfo {
                        texture: written[plane],
                        load_op: SDL_GPU_LOADOP_DONT_CARE,
                        store_op: SDL_GPU_STOREOP_STORE,
                        // The renderer may still draw the last one.
                        cycle: true,
                        ..Default::default()
                    },
                    1,
                    ptr::null(),
                );
                SDL_BindGPUGraphicsPipeline(pass, pipeline);
                let reads =
                    [planes[plane], motion, still].map(|texture| SDL_GPUTextureSamplerBinding {
                        texture,
                        sampler: self.pipelines.sampler,
                    });
                SDL_BindGPUFragmentSamplers(pass, 0, reads.as_ptr(), 3);
                SDL_DrawGPUPrimitives(pass, 3, 1, 0, 0);
                SDL_EndGPURenderPass(pass);
            }
            let (before, after) = parts.end()?;
            if !before.is_empty() {
                (self.clock).follow(Work::Draw, before, Arc::new(after), None);
            }
        }
        Ok(Some(if shape.paired {
            [written[0], written[1], written[1]]
        } else {
            written
        }))
    }

    /// The GPU time of a search with its check and of a draw, once each was measured.
    pub fn took_us(&self) -> Option<u64> {
        self.clock.sum_us()
    }

    /// The vectors the search found last, for the self-test. Waits for the GPU.
    unsafe fn found(&self) -> Result<Vec<Vector>, String> {
        let (across, down) = self.textures.blocks;
        let bytes = across * down * 8;
        // SAFETY: this thread's command buffer and this device's own objects.
        unsafe {
            let buffer = SDL_CreateGPUTransferBuffer(
                self.device.0,
                &SDL_GPUTransferBufferCreateInfo {
                    usage: SDL_GPU_TRANSFERBUFFERUSAGE_DOWNLOAD,
                    size: bytes,
                    ..Default::default()
                },
            );
            if buffer.is_null() {
                return Err(failed("no transfer buffer"));
            }
            let read = || {
                let commands = self.device.commands()?;
                let copy = SDL_BeginGPUCopyPass(commands);
                SDL_DownloadFromGPUTexture(
                    copy,
                    &SDL_GPUTextureRegion {
                        texture: self.textures.found,
                        w: across,
                        h: down,
                        d: 1,
                        ..Default::default()
                    },
                    &SDL_GPUTextureTransferInfo {
                        transfer_buffer: buffer,
                        ..Default::default()
                    },
                );
                SDL_EndGPUCopyPass(copy);
                if !self.device.submit_fenced(commands)?.wait() {
                    return Err(failed("the vectors never came"));
                }
                let mapped = SDL_MapGPUTransferBuffer(self.device.0, buffer, false);
                if mapped.is_null() {
                    return Err(failed("the vectors cannot be read"));
                }
                let halves = std::slice::from_raw_parts(mapped.cast::<u16>(), bytes as usize / 2);
                let vectors = halves
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|v| [half(v[0]), half(v[1])])
                    .collect();
                SDL_UnmapGPUTransferBuffer(self.device.0, buffer);
                Ok(vectors)
            };
            let result = read();
            SDL_ReleaseGPUTransferBuffer(self.device.0, buffer);
            result
        }
    }
}

fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let (exponent, fraction) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023));
    sign * match exponent {
        0 => fraction * 2f32.powi(-24),
        31 => f32::NAN,
        _ => (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15),
    }
}

#[derive(Clone, Copy)]
enum Work {
    Search,
    Draw,
}

/// Measurements of a kind of work the least is taken of.
const MEASURED: usize = 4;

/// Measures GPU time without timestamps, which SDL has none of: a thread waits for the end of the
/// work before and for that of each part. A turn of the desktop's in between is in it too, so the sum of
/// each part's least of the last few ([`MEASURED`]) is the work itself. The same thread says when a search
/// is done.
struct Clock {
    /// By `Work`, how many there were since the last one measured.
    since: [std::cell::Cell<u64>; 2],
    jobs: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    state: Arc<ClockState>,
}

/// Work on its way: with fences `before` it and behind its parts but the last it is measured, and `waker`
/// is called at its end.
struct Job {
    work: Work,
    before: Vec<Fence>,
    after: Arc<Fence>,
    waker: Option<Waker>,
}

#[derive(Default)]
struct ClockState {
    /// Measurements on their way.
    waiting: AtomicU64,
    /// By `Work`; 0 before the first.
    took_us: [AtomicU64; 2],
}

impl Clock {
    fn new() -> Self {
        let (jobs, taken) = channel::<Job>();
        let state = Arc::new(ClockState::default());
        let thread = std::thread::Builder::new()
            .name("frame-gen-clock".into())
            .spawn({
                let state = state.clone();
                move || {
                    let mut lately = [const { Vec::<[u64; MEASURED]>::new() }; 2];
                    for job in taken {
                        let measured = u64::from(!job.before.is_empty());
                        let ends: Option<Vec<Instant>> = (job.before.iter())
                            .chain([&*job.after])
                            .map(|fence| fence.wait().then(Instant::now))
                            .collect();
                        if let Some(ends) = ends.filter(|_| measured != 0) {
                            let lately = &mut lately[job.work as usize];
                            lately.resize(ends.len() - 1, [u64::MAX; MEASURED]);
                            let mut sum = 0;
                            for (part, both) in lately.iter_mut().zip(ends.windows(2)) {
                                part.rotate_left(1);
                                part[MEASURED - 1] = (both[1] - both[0]).as_micros() as u64;
                                sum += part.iter().copied().min().unwrap_or(0);
                            }
                            state.took_us[job.work as usize].store(sum.max(1), Ordering::Relaxed);
                        }
                        let waker = job.waker.clone();
                        drop(job);
                        state.waiting.fetch_sub(measured, Ordering::Release);
                        if let Some(waker) = waker {
                            waker();
                        }
                    }
                }
            })
            .ok();
        Self {
            since: Default::default(),
            jobs: Some(jobs),
            thread,
            state,
        }
    }

    /// Counts one more and says whether it is one to measure.
    fn due(&self, work: Work) -> bool {
        let since = &self.since[work as usize];
        since.set(since.get() + 1);
        let due = since.get() >= MEASURE_EVERY
            && self.thread.is_some()
            && self.state.waiting.load(Ordering::Acquire) == 0;
        if due {
            since.set(0);
        }
        due
    }

    /// Waits for the end of `work` on the thread.
    fn follow(&self, work: Work, before: Vec<Fence>, after: Arc<Fence>, waker: Option<Waker>) {
        let Some(jobs) = &self.jobs else {
            return;
        };
        let job = Job {
            work,
            before,
            after,
            waker,
        };
        let measured = u64::from(!job.before.is_empty());
        (self.state.waiting).fetch_add(measured, Ordering::AcqRel);
        if jobs.send(job).is_err() {
            (self.state.waiting).fetch_sub(measured, Ordering::AcqRel);
        }
    }

    fn sum_us(&self) -> Option<u64> {
        let [search, draw] = [0, 1].map(|work| self.state.took_us[work].load(Ordering::Relaxed));
        (search != 0 && draw != 0).then_some(search + draw)
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The searches of this device, tried on the test pictures at the sizes for pictures of `visible` texels
/// until one that `method` wants is fast enough for a screen with this `refresh`, with everything for a
/// stream searched the chosen way. Takes a tenth of a second or two each: for a thread.
fn prepare(
    device: Device,
    visible: (u32, u32),
    refresh: Duration,
    method: Method,
) -> Result<(SdlGpu, Vec<Trial>), String> {
    let (previous, newest) = test_pictures();
    let pictures = [previous, newest].map(|bytes| upload(device, &bytes, TEST_SIZE));
    let [previous, newest] = pictures;
    let (previous, newest) = (previous?, newest?);
    let pictures = [previous.1[0], newest.1[0]];
    let sizes = search_sizes(visible.0, visible.1);
    let mut gpu = SdlGpu::new(device, Pipelines::new(device)?, sizes[0])?;
    // One that cannot be made or answers wrong once is not tried again at the next size.
    let mut with_driver = method.tries(engine::SEARCH);
    let trials = try_sizes(&sizes, refresh, method, |size| {
        let test = test_size(size, sizes[0]);
        gpu.driver = None;
        // SAFETY: this thread's own textures of the live device.
        let (right, took) = unsafe {
            gpu.search_at(test)?;
            for (number, &picture) in (0..).zip(&pictures) {
                gpu.searched(number, picture)?;
            }
            let vectors = gpu.found()?;
            gpu.search_at(size)?;
            (score_at(&vectors, test), gpu.time_search(&pictures)?)
        };
        let mut trials = vec![Trial {
            search: Search::Shader,
            size,
            right,
            took,
        }];
        if with_driver {
            // SAFETY: as above.
            let made = unsafe {
                gpu.try_driver(&pictures, test, size, |device, size| {
                    Driver::new(device, size)
                })
            };
            match made {
                Ok(trial) => {
                    with_driver = trial.right >= MIN_RIGHT;
                    trials.push(trial);
                }
                Err(why) => {
                    eprintln!(
                        "nightjar: frame generation: {}: {why}",
                        engine::SEARCH.name()
                    );
                    with_driver = false;
                }
            }
        }
        if !with_driver {
            gpu.driver = None;
        }
        Ok::<_, String>(trials)
    })?;
    // What is chosen of these is made here, not on the presenting thread.
    let chosen = choose(&trials, refresh, method);
    let size = chosen.map_or(sizes[0], |trial| trial.size);
    let of_driver = chosen.is_some_and(|trial| trial.search == engine::SEARCH);
    if size != gpu.textures.size || of_driver != gpu.driver.is_some() {
        gpu.driver = None;
        gpu.search_at(size)?;
        if of_driver {
            // SAFETY: the live device.
            gpu.driver = Some(unsafe { Driver::new(device, size) }?);
        }
    }
    gpu.edge = size.0.max(size.1);
    gpu.sizes = sizes;
    gpu.needs_reconnect = method.tries(engine::SEARCH) && crate::sdl::optical_flow_missing();
    gpu.forget();
    Ok((gpu, trials))
}

/// How long a search of the driver may take in the test before it counts as stuck.
const STUCK: Duration = Duration::from_millis(500);

/// The test pictures' own size.
const TEST_SIZE: (u32, u32) = (TEST_WIDTH as u32, TEST_HEIGHT as u32);

impl SdlGpu {
    /// Searches pictures at `size` from here on.
    fn search_at(&mut self, size: (u32, u32)) -> Result<(), String> {
        if size != self.textures.size {
            self.textures = Textures::new(self.device, size)?;
        }
        self.forget();
        Ok(())
    }

    /// One of the test pictures through a stream's way, until the GPU is done with it. True when there was
    /// one before to search from.
    unsafe fn searched(&mut self, number: u32, picture: Texture) -> Result<bool, String> {
        // SAFETY: the caller's texture of the live device, on this thread.
        let (found, done) = unsafe { self.ask(number, picture, TEST_SIZE, false) }?;
        if !done.wait() {
            return Err(failed("the test never ended"));
        }
        Ok(found)
    }

    /// The driver's search on the test pictures at `test`, and its time at `size`, for which it is
    /// kept. `make` makes one for a size.
    ///
    /// # Safety
    /// This thread's textures, of the test's size.
    unsafe fn try_driver(
        &mut self,
        pictures: &[Texture; 2],
        test: (u32, u32),
        size: (u32, u32),
        make: impl Fn(Device, (u32, u32)) -> Result<Driver, String>,
    ) -> Result<Trial, String> {
        // SAFETY: the caller's contract.
        unsafe {
            self.search_at(test)?;
            self.driver = Some(make(self.device, test)?);
            for (number, &picture) in (0..).zip(pictures) {
                self.until_driver_takes()?;
                self.ask(number, picture, TEST_SIZE, false)?;
            }
            self.wait_driver()?;
            let right = score_at(&self.found()?, test);
            self.driver = None;
            self.search_at(size)?;
            self.driver = Some(make(self.device, size)?);
            Ok(Trial {
                search: engine::SEARCH,
                size,
                right,
                took: self.time_driver(pictures)?,
            })
        }
    }

    /// Waits until the driver takes a picture. A stream's comes a frame later; the test's come at once, when
    /// the card may still copy for the one before, and it would leave one out.
    fn until_driver_takes(&mut self) -> Result<(), String> {
        let driver = self.driver.as_mut().ok_or("no search of the driver")?;
        let engine = driver.engine()?;
        let begun = Instant::now();
        while !engine.takes()? {
            if begun.elapsed() > STUCK {
                return Err(format!("still busy after {} ms", STUCK.as_millis()));
            }
            std::thread::yield_now();
        }
        Ok(())
    }

    /// Waits for the driver's answer to the newest picture and its check.
    ///
    /// # Safety
    /// As [`Self::poll`].
    unsafe fn wait_driver(&mut self) -> Result<(), String> {
        let begun = Instant::now();
        // SAFETY: the caller's contract.
        while !unsafe { self.poll() }? {
            if !self.searching() {
                return Err("it left a picture out".into());
            }
            if begun.elapsed() > STUCK {
                return Err(format!("no vectors after {} ms", STUCK.as_millis()));
            }
            std::thread::yield_now();
        }
        match &self.answers.asked {
            Some((_, checked)) if !checked.wait() => Err(failed("the test never ended")),
            _ => Ok(()),
        }
    }

    /// What a picture's luma, the driver's search and the check take at this size: the least of a few.
    ///
    /// # Safety
    /// As [`Self::try_driver`].
    unsafe fn time_driver(&mut self, pictures: &[Texture; 2]) -> Result<Duration, String> {
        const TIMED: u32 = 10;
        let mut least = STUCK;
        for (number, &picture) in (0..=TIMED).zip(pictures.iter().cycle()) {
            self.until_driver_takes()?;
            let begun = Instant::now();
            // SAFETY: the caller's contract.
            unsafe {
                self.ask(number, picture, TEST_SIZE, false)?;
                if number > 0 {
                    self.wait_driver()?;
                    least = least.min(begun.elapsed());
                }
            }
        }
        self.forget();
        Ok(least)
    }

    /// The GPU time of a picture's luma, search and check at this size, the least of a few: other work
    /// only ever adds to it.
    unsafe fn time_search(&mut self, pictures: &[Texture; 2]) -> Result<Duration, String> {
        // An idle GPU needs a while to reach its clocks; then the least does not fall any more.
        const LONGEST: Duration = Duration::from_millis(250);
        const SETTLED: Duration = Duration::from_millis(60);
        let mut least = Duration::from_secs(1);
        let start = Instant::now();
        let mut fell = start;
        for (number, &picture) in (0..).zip(pictures.iter().cycle()) {
            // One at a time: a picture of the stream never waits for more than that.
            let began = Instant::now();
            // SAFETY: the caller's textures, on this thread.
            if !unsafe { self.searched(number, picture) }? {
                continue;
            }
            let took = began.elapsed();
            if took < least.mul_f32(0.97) {
                fell = Instant::now();
            }
            least = least.min(took);
            if start.elapsed() >= LONGEST || fell.elapsed() >= SETTLED {
                break;
            }
        }
        Ok(least)
    }
}

/// A luma picture as a texture.
fn upload(device: Device, bytes: &[u8], size: (u32, u32)) -> Result<Planes, String> {
    upload_as(device, PLANES[0], bytes, size)
}

/// [`upload`] with texels of `format`.
fn upload_as(
    device: Device,
    format: SDL_GPUTextureFormat,
    bytes: &[u8],
    (width, height): (u32, u32),
) -> Result<Planes, String> {
    let texture = device.texture(format, SDL_GPU_TEXTUREUSAGE_SAMPLER, (width, height), 1)?;
    let owned = Planes(device, [texture, ptr::null_mut(), ptr::null_mut()]);
    // SAFETY: this thread's command buffer; the buffer holds `bytes`.
    unsafe {
        let buffer = SDL_CreateGPUTransferBuffer(
            device.0,
            &SDL_GPUTransferBufferCreateInfo {
                usage: SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD,
                size: bytes.len() as u32,
                ..Default::default()
            },
        );
        if buffer.is_null() {
            return Err(failed("no transfer buffer"));
        }
        let mapped = SDL_MapGPUTransferBuffer(device.0, buffer, false);
        let result = if mapped.is_null() {
            Err(failed("the test picture cannot be written"))
        } else {
            ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast(), bytes.len());
            SDL_UnmapGPUTransferBuffer(device.0, buffer);
            device.commands().and_then(|commands| {
                let copy = SDL_BeginGPUCopyPass(commands);
                SDL_UploadToGPUTexture(
                    copy,
                    &SDL_GPUTextureTransferInfo {
                        transfer_buffer: buffer,
                        pixels_per_row: width,
                        rows_per_layer: height,
                        ..Default::default()
                    },
                    &SDL_GPUTextureRegion {
                        texture,
                        w: width,
                        h: height,
                        d: 1,
                        ..Default::default()
                    },
                    false,
                );
                SDL_EndGPUCopyPass(copy);
                if SDL_SubmitGPUCommandBuffer(commands) {
                    Ok(())
                } else {
                    Err(failed("the test picture cannot be submitted"))
                }
            })
        };
        SDL_ReleaseGPUTransferBuffer(device.0, buffer);
        result?;
    }
    Ok(owned)
}

/// What `prepare` hands over.
type Prepared = Result<(SdlGpu, Vec<Trial>), String>;

/// The self-test under way on its thread, until [`Self::take`] hands over what came of it.
pub struct Preparing(Option<JoinHandle<Prepared>>);

impl Preparing {
    /// Starts it for pictures of `visible` texels on a screen with this `refresh`.
    ///
    /// # Safety
    /// `device` is a renderer's live device that outlives this and what comes of it.
    pub unsafe fn new(
        device: *mut SDL_GPUDevice,
        visible: (u32, u32),
        refresh: Duration,
        method: Method,
    ) -> Result<Self, String> {
        let device = Device(device);
        std::thread::Builder::new()
            .name("frame-gen-test".into())
            .spawn(move || {
                let device = device;
                prepare(device, visible, refresh, method)
            })
            .map(|thread| Self(Some(thread)))
            .map_err(|error| error.to_string())
    }

    /// Whether letting go of it waits for nothing.
    pub fn is_done(&self) -> bool {
        self.0.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// What came of it, once.
    pub fn take(&mut self) -> Option<Prepared> {
        self.0.take_if(|thread| thread.is_finished()).map(|thread| {
            thread
                .join()
                .unwrap_or_else(|_| Err("the self-test panicked".into()))
        })
    }
}

impl Drop for Preparing {
    fn drop(&mut self) {
        if let Some(thread) = self.0.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[path = "sdl_gpu_tests.rs"]
pub(super) mod tests;
