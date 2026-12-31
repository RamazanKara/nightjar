//! GPU post-processing shader passes and FSR/SGSR frame upscaling pipeline.

use std::ptr;

use sdl3_sys::everything::*;

use super::shader::Shader;
use crate::config::Upscaling;

pub(super) struct Pass {
    #[cfg(windows)]
    native: Option<super::d3d11::Filter>,
    device: *mut SDL_GPUDevice,
    shader: *mut SDL_GPUShader,
    state: *mut SDL_GPURenderState,
    last_uniforms: std::cell::Cell<Option<[u32; 8]>>,
}

impl Pass {
    pub(super) unsafe fn new(
        renderer: *mut SDL_Renderer,
        _input: *mut SDL_Texture,
        _output: *mut SDL_Texture,
        shader: Shader,
    ) -> Option<Self> {
        let mut pass = Self {
            #[cfg(windows)]
            native: None,
            device: ptr::null_mut(),
            shader: ptr::null_mut(),
            state: ptr::null_mut(),
            last_uniforms: std::cell::Cell::new(None),
        };
        // SAFETY: caller guarantees `renderer`, `_input`, and `_output` are live on this thread.
        unsafe {
            #[cfg(windows)]
            {
                let input = SDL_GetPointerProperty(
                    SDL_GetTextureProperties(_input),
                    SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                    ptr::null_mut(),
                );
                let output = SDL_GetPointerProperty(
                    SDL_GetTextureProperties(_output),
                    SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                    ptr::null_mut(),
                );
                if !input.is_null() && !output.is_null() {
                    pass.native = super::d3d11::Filter::new(input, output, shader.filter_hlsl())
                        .map_err(|e| eprintln!("nightjar: GPU filter: {e}"))
                        .ok();
                    return pass.native.is_some().then_some(pass);
                }
            }
            pass.device =
                crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER).cast();
            if pass.device.is_null() {
                return None;
            }
            pass.shader = SDL_CreateGPUShader(pass.device, &shader.info());
            if pass.shader.is_null() {
                return None;
            }
            pass.state = SDL_CreateGPURenderState(
                renderer,
                &SDL_GPURenderStateCreateInfo {
                    fragment_shader: pass.shader,
                    ..Default::default()
                },
            );
            (!pass.state.is_null()).then_some(pass)
        }
    }

    pub(super) fn is_native(&self) -> bool {
        #[cfg(windows)]
        {
            self.native.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// A render state for this pass with `parameters` written once and never changed: callers
    /// drawing the same uniforms every frame (`pyrowave_gpu`'s 11 reconstruction steps) bind it
    /// instead of reallocating and copying the uniform buffer on every draw.
    pub(super) unsafe fn new_state(
        &self,
        renderer: *mut SDL_Renderer,
        parameters: &[u32; 8],
    ) -> *mut SDL_GPURenderState {
        // SAFETY: caller guarantees `renderer` is live and `self.shader` belongs to its device.
        unsafe {
            if self.shader.is_null() {
                return ptr::null_mut();
            }
            let state = SDL_CreateGPURenderState(
                renderer,
                &SDL_GPURenderStateCreateInfo {
                    fragment_shader: self.shader,
                    ..Default::default()
                },
            );
            if state.is_null() {
                return ptr::null_mut();
            }
            if !SDL_SetGPURenderStateFragmentUniforms(state, 0, parameters.as_ptr().cast(), 32) {
                SDL_DestroyGPURenderState(state);
                return ptr::null_mut();
            }
            state
        }
    }

    /// Draws the pass with an immutable prebuilt render state, flushing afterwards.
    pub(super) unsafe fn draw_state_flushed(
        &self,
        renderer: *mut SDL_Renderer,
        input: *mut SDL_Texture,
        output: *mut SDL_Texture,
        state: *mut SDL_GPURenderState,
        area: Option<(u32, u32)>,
    ) -> bool {
        // SAFETY: caller guarantees `renderer`, `input`, `output`, and `state` are live on this
        // thread, and the pass is not a native D3D11 filter.
        unsafe {
            let previous = SDL_GetRenderTarget(renderer);
            if !SDL_SetRenderTarget(renderer, output) {
                return false;
            }
            let area = area.map(|(width, height)| SDL_FRect {
                x: 0.0,
                y: 0.0,
                w: width as f32,
                h: height as f32,
            });
            let area = area.as_ref().map_or(ptr::null(), |area| area as *const _);
            let mut ok = SDL_SetGPURenderState(renderer, state)
                && SDL_RenderTexture(renderer, input, ptr::null(), area);
            if ok {
                ok = SDL_FlushRenderer(renderer);
            }
            SDL_SetGPURenderState(renderer, ptr::null_mut());
            SDL_SetRenderTarget(renderer, previous);
            ok
        }
    }

    /// Draws the pass assuming the caller already flushed SDL's command queue, flushing afterwards
    /// so callers that reuse the same `Pass` with different uniforms (`pyrowave_gpu`) do not
    /// overwrite uniforms before the queued draw executes.
    pub(super) unsafe fn draw_flushed(
        &self,
        renderer: *mut SDL_Renderer,
        input: *mut SDL_Texture,
        output: *mut SDL_Texture,
        parameters: &[u32; 8],
        area: Option<(u32, u32)>,
    ) -> bool {
        // SAFETY: caller guarantees `renderer`, `input`, and `output` are live on this thread.
        unsafe { self.draw_with_flush(renderer, input, output, parameters, area, true) }
    }

    /// Draws the pass without an intermediate `SDL_FlushRenderer` on SDL's GPU renderer so
    /// distinct passes (`Upscaler` EASU -> RCAS -> back buffer) batch into one command buffer.
    pub(super) unsafe fn draw_batched(
        &self,
        renderer: *mut SDL_Renderer,
        input: *mut SDL_Texture,
        output: *mut SDL_Texture,
        parameters: &[u32; 8],
        area: Option<(u32, u32)>,
    ) -> bool {
        // SAFETY: caller guarantees `renderer`, `input`, and `output` are live on this thread.
        unsafe { self.draw_with_flush(renderer, input, output, parameters, area, false) }
    }

    unsafe fn draw_with_flush(
        &self,
        renderer: *mut SDL_Renderer,
        input: *mut SDL_Texture,
        output: *mut SDL_Texture,
        parameters: &[u32; 8],
        area: Option<(u32, u32)>,
        flush: bool,
    ) -> bool {
        // SAFETY: caller guarantees `renderer`, `input`, and `output` are live on this thread.
        unsafe {
            #[cfg(windows)]
            if let Some(native) = &self.native {
                return native.draw(parameters, area);
            }
            let previous = SDL_GetRenderTarget(renderer);
            if !SDL_SetRenderTarget(renderer, output) {
                return false;
            }
            let area = area.map(|(width, height)| SDL_FRect {
                x: 0.0,
                y: 0.0,
                w: width as f32,
                h: height as f32,
            });
            let area = area.as_ref().map_or(ptr::null(), |area| area as *const _);
            // SDL retains the uniform bytes on the render state. Only cache
            // successful uploads. Immutable reconstruction states are separate.
            let ready = self.last_uniforms.get() == Some(*parameters)
                || SDL_SetGPURenderStateFragmentUniforms(
                    self.state,
                    0,
                    parameters.as_ptr().cast(),
                    32,
                );
            if ready {
                self.last_uniforms.set(Some(*parameters));
            }
            let mut ok = ready
                && SDL_SetGPURenderState(renderer, self.state)
                && SDL_RenderTexture(renderer, input, ptr::null(), area);
            if ok && flush {
                ok = SDL_FlushRenderer(renderer);
            }
            SDL_SetGPURenderState(renderer, ptr::null_mut());
            SDL_SetRenderTarget(renderer, previous);
            ok
        }
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        unsafe {
            if !self.state.is_null() {
                SDL_DestroyGPURenderState(self.state);
            }
            if !self.shader.is_null() {
                SDL_ReleaseGPUShader(self.device, self.shader);
            }
        }
    }
}

/// Whether `format` carries more than 8 bits per channel (10-bit P010 / RGB10A2 or 16-bit/float)
/// and should upscale through a 10-bit/16-bit target instead of quantizing to 8-bit `RGBA32`.
pub(crate) fn is_high_bit_depth_format(format: SDL_PixelFormat) -> bool {
    matches!(
        format,
        SDL_PIXELFORMAT_P010
            | SDL_PIXELFORMAT_ABGR2101010
            | SDL_PIXELFORMAT_ARGB2101010
            | SDL_PIXELFORMAT_XRGB2101010
            | SDL_PIXELFORMAT_XBGR2101010
            | SDL_PIXELFORMAT_RGBA64_FLOAT
            | SDL_PIXELFORMAT_RGBA64
            | SDL_PIXELFORMAT_ARGB64
            | SDL_PIXELFORMAT_ABGR64
            | SDL_PIXELFORMAT_BGRA64
    )
}

/// Ordered candidate render-target formats for the upscaler's intermediate and output textures.
/// On linear (`SDL_COLORSPACE_SRGB_LINEAR` / scRGB) renderers, SDL's Direct3D 11 backend samples
/// `ABGR2101010` via plain `R10G10B10A2_UNORM` with `INPUTTYPE_UNSPECIFIED` (no sRGB-to-linear
/// decode), which washes out midtones; prefer linear FP16 (`RGBA64_FLOAT`, `INPUTTYPE_SCRGB`)
/// there instead. 8-bit pictures too: SDL backs `RGBA32` with an sRGB format there, which encodes the
/// already encoded colours SDL draws into it once more.
pub(crate) fn target_formats(
    high_bit_depth: bool,
    output_linear: bool,
) -> &'static [SDL_PixelFormat] {
    const HIGH_BIT_SRGB: &[SDL_PixelFormat] = &[
        SDL_PIXELFORMAT_ABGR2101010,
        SDL_PIXELFORMAT_RGBA64_FLOAT,
        SDL_PIXELFORMAT_RGBA32,
    ];
    const LINEAR: &[SDL_PixelFormat] = &[SDL_PIXELFORMAT_RGBA64_FLOAT, SDL_PIXELFORMAT_RGBA32];
    const EIGHT_BIT: &[SDL_PixelFormat] = &[SDL_PIXELFORMAT_RGBA32];
    match (high_bit_depth, output_linear) {
        (_, true) => LINEAR,
        (true, false) => HIGH_BIT_SRGB,
        (false, false) => EIGHT_BIT,
    }
}

/// Whether `renderer` composites in linear scRGB (`SDL_COLORSPACE_SRGB_LINEAR`).
pub(crate) unsafe fn renderer_is_linear(renderer: *mut SDL_Renderer) -> bool {
    // SAFETY: caller guarantees `renderer` is a live `SDL_Renderer` on this thread.
    unsafe {
        SDL_GetNumberProperty(
            SDL_GetRendererProperties(renderer),
            SDL_PROP_RENDERER_OUTPUT_COLORSPACE_NUMBER,
            i64::from(SDL_COLORSPACE_SRGB.0),
        ) == i64::from(SDL_COLORSPACE_SRGB_LINEAR.0)
    }
}

/// Explicit SDR colorspace for an upscaler render target. `SDL_CreateTexture` leaves
/// `ABGR2101010` tagged as `SDL_COLORSPACE_HDR10` by default in SDL3, so every SDR upscaler
/// target must declare its colorspace explicitly via `SDL_CreateTextureWithProperties`.
pub(crate) fn target_colorspace_for(format: SDL_PixelFormat) -> SDL_Colorspace {
    if format == SDL_PIXELFORMAT_RGBA64_FLOAT {
        SDL_COLORSPACE_SRGB_LINEAR
    } else {
        SDL_COLORSPACE_SRGB
    }
}

unsafe fn create_target_texture(
    renderer: *mut SDL_Renderer,
    format: SDL_PixelFormat,
    size: (i32, i32),
) -> *mut SDL_Texture {
    // SAFETY: caller guarantees `renderer` is a live `SDL_Renderer` on this thread.
    unsafe {
        let props = SDL_CreateProperties();
        if props == 0 {
            return ptr::null_mut();
        }
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
            i64::from(format.0),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
            i64::from(SDL_TEXTUREACCESS_TARGET.0),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER,
            i64::from(size.0),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER,
            i64::from(size.1),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
            i64::from(target_colorspace_for(format).0),
        );
        if format == SDL_PIXELFORMAT_RGBA64_FLOAT {
            SDL_SetFloatProperty(props, SDL_PROP_TEXTURE_CREATE_SDR_WHITE_POINT_FLOAT, 1.0);
        }
        SDL_SetFloatProperty(props, SDL_PROP_TEXTURE_CREATE_HDR_HEADROOM_FLOAT, 1.0);
        let texture = SDL_CreateTextureWithProperties(renderer, props);
        SDL_DestroyProperties(props);
        texture
    }
}

/// Whether `format` is an RGB texture the upscaler shader can sample directly without a YUV-to-RGB
/// copy into `textures[0]`.
pub(crate) fn is_compatible_rgb_format(format: SDL_PixelFormat) -> bool {
    matches!(
        format,
        SDL_PIXELFORMAT_RGBA32
            | SDL_PIXELFORMAT_BGRA32
            | SDL_PIXELFORMAT_ARGB32
            | SDL_PIXELFORMAT_ABGR32
            | SDL_PIXELFORMAT_XRGB8888
            | SDL_PIXELFORMAT_XBGR8888
            | SDL_PIXELFORMAT_RGBX8888
            | SDL_PIXELFORMAT_BGRX8888
            | SDL_PIXELFORMAT_ABGR2101010
            | SDL_PIXELFORMAT_ARGB2101010
            | SDL_PIXELFORMAT_XRGB2101010
            | SDL_PIXELFORMAT_XBGR2101010
            | SDL_PIXELFORMAT_RGBA64_FLOAT
    )
}

/// Whether `Upscaler::draw_warped` can sample `source` directly in pass 0 and skip the extra copy
/// into `textures[0]`. Requires identity Frame Warp, exact unpadded dimensions, a compatible RGB
/// format, and matching colorspace with the upscaler's output target.
pub(crate) fn can_skip_input_copy(
    warp_identity: bool,
    source_size: (i32, i32),
    input: (i32, i32),
    source_format: SDL_PixelFormat,
    source_colorspace: SDL_Colorspace,
    target_colorspace: SDL_Colorspace,
) -> bool {
    warp_identity
        && source_size == input
        && is_compatible_rgb_format(source_format)
        && source_colorspace == target_colorspace
}

unsafe fn texture_colorspace(texture: *mut SDL_Texture) -> SDL_Colorspace {
    // SAFETY: caller guarantees `texture` is a live `SDL_Texture` on this thread.
    unsafe {
        let format = (*texture).format;
        let default = if format == SDL_PIXELFORMAT_RGBA64_FLOAT {
            SDL_COLORSPACE_SRGB_LINEAR
        } else {
            SDL_COLORSPACE_SRGB
        };
        let raw = SDL_GetNumberProperty(
            SDL_GetTextureProperties(texture),
            SDL_PROP_TEXTURE_COLORSPACE_NUMBER,
            i64::from(default.0),
        );
        let space = SDL_Colorspace(raw as u32);
        if space == SDL_COLORSPACE_UNKNOWN {
            default
        } else {
            space
        }
    }
}

#[cfg(any(windows, test))]
const DIRECT_FILTER_CACHE_CAP: usize = 8;

/// Bounded lookup table mapping `(SDL_Texture ptr, ID3D11Texture2D ptr)` pairs to their
/// `d3d11::Filter::bind` slot index so rotating decoder surface rings reuse one compiled shader.
#[cfg(any(windows, test))]
struct DirectFilterRing {
    entries: Vec<(usize, usize)>,
}

#[cfg(any(windows, test))]
impl DirectFilterRing {
    fn new() -> Self {
        Self {
            entries: Vec::with_capacity(DIRECT_FILTER_CACHE_CAP),
        }
    }

    fn find(&self, key: (usize, usize)) -> Option<usize> {
        self.entries.iter().position(|&e| e == key)
    }

    fn is_full(&self) -> bool {
        self.entries.len() >= DIRECT_FILTER_CACHE_CAP
    }

    fn push(&mut self, key: (usize, usize)) -> usize {
        let idx = self.entries.len();
        self.entries.push(key);
        idx
    }
}

#[cfg(windows)]
struct DirectFilterCache {
    filter: super::d3d11::Filter,
    ring: DirectFilterRing,
}

#[cfg(windows)]
impl DirectFilterCache {
    /// Returns the cached binding index for `(source, src_d3d11)` targeting `target`, compiling
    /// one shared `d3d11::Filter` lazily and resetting only when the ring exceeds
    /// `DIRECT_FILTER_CACHE_CAP` distinct textures.
    ///
    /// # Safety
    /// `target` and `source` must be live D3D11-backed SDL textures on the presenting thread.
    unsafe fn resolve(
        slot: &mut Option<Self>,
        target: *mut SDL_Texture,
        source: *mut SDL_Texture,
        src_d3d11: *mut std::ffi::c_void,
    ) -> Option<usize> {
        let key = (source as usize, src_d3d11 as usize);
        if let Some(cache) = slot.as_ref()
            && let Some(idx) = cache.ring.find(key)
        {
            return Some(idx);
        }
        // SAFETY: caller guarantees `target` and `source` are live D3D11-backed SDL textures.
        unsafe {
            let target_d3d11 = SDL_GetPointerProperty(
                SDL_GetTextureProperties(target),
                SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                ptr::null_mut(),
            );
            if target_d3d11.is_null() {
                return None;
            }
            if slot.as_ref().is_some_and(|c| c.ring.is_full()) {
                // Full ring (e.g. decoder recreated with new surfaces): drop stale SRV refs and
                // start a fresh filter so bindings stay bounded.
                *slot = None;
            }
            if slot.is_none() {
                let filter =
                    super::d3d11::Filter::compiled(target_d3d11, Shader::Upscale.filter_hlsl())
                        .map_err(|e| eprintln!("nightjar: GPU filter: {e}"))
                        .ok()?;
                *slot = Some(Self {
                    filter,
                    ring: DirectFilterRing::new(),
                });
            }
            let cache = slot.as_mut()?;
            if cache.filter.bind(&[src_d3d11], target_d3d11).is_err() {
                return None;
            }
            Some(cache.ring.push(key))
        }
    }
}

pub struct Upscaler {
    passes: Vec<Pass>,
    #[cfg(windows)]
    direct_first: Option<DirectFilterCache>,
    textures: [*mut SDL_Texture; 3],
    input: (i32, i32),
    output: (i32, i32),
    mode: Upscaling,
    high_bit_depth: bool,
    output_linear: bool,
    target_colorspace: SDL_Colorspace,
}

impl Upscaler {
    /// The upscaler for `mode`, or why it cannot be made. When `high_bit_depth` is true (10-bit
    /// SDR / P010 / RGBA64F sources), prefers a 10-bit or 16-bit target format before falling back
    /// to `RGBA32`, using linear `RGBA64_FLOAT` on linear (scRGB) renderers.
    pub fn new(
        renderer: *mut SDL_Renderer,
        input: (i32, i32),
        output: (i32, i32),
        mode: Upscaling,
        high_bit_depth: bool,
    ) -> Result<Self, String> {
        let output_linear = unsafe { renderer_is_linear(renderer) };
        let mut result = Self {
            passes: Vec::new(),
            #[cfg(windows)]
            direct_first: None,
            textures: [ptr::null_mut(); 3],
            input,
            output,
            mode,
            high_bit_depth,
            output_linear,
            target_colorspace: SDL_COLORSPACE_SRGB,
        };
        unsafe {
            let count = if mode == Upscaling::Fsr1 { 3 } else { 2 };
            let mut last_error = String::new();
            let mut created = false;
            for &format in target_formats(high_bit_depth, output_linear) {
                let mut ok = true;
                for (i, size) in [input, output, output].into_iter().take(count).enumerate() {
                    let texture = create_target_texture(renderer, format, size);
                    if texture.is_null() {
                        last_error = crate::sdl::error();
                        ok = false;
                        break;
                    }
                    result.textures[i] = texture;
                    SDL_SetTextureBlendMode(texture, SDL_BLENDMODE_NONE);
                    SDL_SetTextureScaleMode(texture, SDL_SCALEMODE_LINEAR);
                }
                if ok {
                    created = true;
                    break;
                }
                for tex in &mut result.textures {
                    if !tex.is_null() {
                        SDL_DestroyTexture(*tex);
                        *tex = ptr::null_mut();
                    }
                }
            }
            if !created {
                return Err(format!(
                    "its target texture cannot be created: {last_error}"
                ));
            }
            result.target_colorspace = texture_colorspace(result.textures[1]);
            let pass = |input, output| {
                Pass::new(renderer, input, output, Shader::Upscale)
                    .ok_or_else(|| format!("its pass cannot be created: {}", crate::sdl::error()))
            };
            result
                .passes
                .push(pass(result.textures[0], result.textures[1])?);
            if mode == Upscaling::Fsr1 {
                result
                    .passes
                    .push(pass(result.textures[1], result.textures[2])?);
            }
        }
        Ok(result)
    }

    pub fn matches(
        &self,
        input: (i32, i32),
        output: (i32, i32),
        mode: Upscaling,
        high_bit_depth: bool,
        output_linear: bool,
    ) -> bool {
        self.input == input
            && self.output == output
            && self.mode == mode
            && self.high_bit_depth == high_bit_depth
            && self.output_linear == output_linear
    }

    /// Upscales the picture in the top left `input` of `source` (a video texture may be larger by
    /// its alignment padding, which stays out).
    #[cfg(any(
        all(test, not(target_os = "macos")),
        all(target_os = "macos", feature = "demo-library")
    ))]
    pub fn draw(
        &mut self,
        renderer: *mut SDL_Renderer,
        source: *mut SDL_Texture,
        sharpness: u32,
    ) -> Result<*mut SDL_Texture, String> {
        self.draw_warped(
            renderer,
            source,
            sharpness,
            &super::frame_warp::WarpDraw::default(),
            &mut super::frame_warp::Mesh::default(),
        )
    }

    /// `draw` with Frame Warp's `warp` applied as the picture is copied in, at its own size, so
    /// the upscaler works on the shifted picture (its triangles built in `mesh`).
    pub fn draw_warped(
        &mut self,
        renderer: *mut SDL_Renderer,
        source: *mut SDL_Texture,
        sharpness: u32,
        warp: &super::frame_warp::WarpDraw,
        mesh: &mut super::frame_warp::Mesh,
    ) -> Result<*mut SDL_Texture, String> {
        let failed = |what: &str| format!("{what}: {}", crate::sdl::error());
        unsafe {
            let native = self.passes[0].is_native();
            let source_size = if source.is_null() {
                (0, 0)
            } else {
                ((*source).w, (*source).h)
            };
            let source_format = if source.is_null() {
                SDL_PIXELFORMAT_UNKNOWN
            } else {
                (*source).format
            };
            let source_space = if source.is_null() {
                SDL_COLORSPACE_UNKNOWN
            } else {
                texture_colorspace(source)
            };
            let direct_eligible = !source.is_null()
                && can_skip_input_copy(
                    warp.is_identity(),
                    source_size,
                    self.input,
                    source_format,
                    source_space,
                    self.target_colorspace,
                );

            #[cfg(windows)]
            let direct_binding = if direct_eligible && native {
                let src_d3d11 = SDL_GetPointerProperty(
                    SDL_GetTextureProperties(source),
                    SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                    ptr::null_mut(),
                );
                if src_d3d11.is_null() {
                    None
                } else {
                    DirectFilterCache::resolve(
                        &mut self.direct_first,
                        self.textures[1],
                        source,
                        src_d3d11,
                    )
                }
            } else {
                None
            };
            #[cfg(not(windows))]
            let direct_binding: Option<usize> = None;

            let skip_copy = direct_eligible && (!native || direct_binding.is_some());
            if skip_copy {
                // On D3D11, flush any queued SDL draws into `source` before our immediate-context filter reads it.
                if native && !SDL_FlushRenderer(renderer) {
                    return Err(failed("the picture cannot be flushed"));
                }
            } else {
                let previous = SDL_GetRenderTarget(renderer);
                if !crate::sdl::set_render_target(renderer, self.textures[0]) {
                    return Err(failed("the picture cannot be copied in"));
                }
                let picture = source_rect(self.input);
                let copied = if warp.is_identity() {
                    SDL_RenderTexture(renderer, source, &picture, ptr::null())
                } else {
                    super::frame_warp::render_texture(
                        renderer,
                        source,
                        Some(&picture),
                        &source_rect(self.input),
                        warp,
                        mesh,
                    )
                };
                // Only D3D11 native passes need SDL's copy flushed before reading `textures[0]`
                // directly on the immediate context; SDL's GPU renderer batches passes itself.
                let ok = copied && (!native || SDL_FlushRenderer(renderer));
                crate::sdl::set_render_target(renderer, previous);
                if !ok {
                    return Err(failed("the picture cannot be copied in"));
                }
            }

            for (i, pass) in self.passes.iter().enumerate() {
                let input_size = if i == 0 { self.input } else { self.output };
                let parameters = [
                    (input_size.0 as f32).to_bits(),
                    (input_size.1 as f32).to_bits(),
                    (self.output.0 as f32).to_bits(),
                    (self.output.1 as f32).to_bits(),
                    (1.0 + sharpness.min(100) as f32 / 100.0).to_bits(),
                    2.0f32
                        .powf(-2.0 * (1.0 - sharpness.min(100) as f32 / 100.0))
                        .to_bits(),
                    if self.mode == Upscaling::Sgsr1 {
                        3
                    } else if i == 0 {
                        1
                    } else {
                        2
                    },
                    0,
                ];
                let pass_input = if i == 0 && skip_copy {
                    source
                } else {
                    self.textures[i]
                };
                #[cfg(windows)]
                let drew = if i == 0
                    && let Some(binding) = direct_binding
                {
                    self.direct_first
                        .as_ref()
                        .expect("checked above")
                        .filter
                        .draw_binding(binding, &parameters, None)
                } else {
                    pass.draw_batched(
                        renderer,
                        pass_input,
                        self.textures[i + 1],
                        &parameters,
                        None,
                    )
                };
                #[cfg(not(windows))]
                let drew = pass.draw_batched(
                    renderer,
                    pass_input,
                    self.textures[i + 1],
                    &parameters,
                    None,
                );
                if !drew {
                    return Err(failed("an upscaling pass failed"));
                }
            }
            Ok(self.textures[self.passes.len()])
        }
    }
}

/// The part of a source texture an upscaler reads: the picture's `input` size from the top left.
fn source_rect(input: (i32, i32)) -> SDL_FRect {
    SDL_FRect {
        x: 0.0,
        y: 0.0,
        w: input.0 as f32,
        h: input.1 as f32,
    }
}

impl Drop for Upscaler {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            self.direct_first = None;
        }
        self.passes.clear();
        for texture in self.textures {
            if !texture.is_null() {
                unsafe { SDL_DestroyTexture(texture) };
            }
        }
    }
}

// Cocoa windows must be created on the process main thread. The Mac integration
// test runs this same readback in a child process with its own main thread.
#[cfg(any(
    all(test, not(target_os = "macos")),
    all(target_os = "macos", feature = "demo-library")
))]
pub(super) fn check_scalers() {
    unsafe {
        assert!(SDL_Init(SDL_INIT_VIDEO), "{}", crate::sdl::error());
        #[cfg(windows)]
        {
            SDL_SetHint(SDL_HINT_RENDER_DRIVER, c"direct3d11".as_ptr());
            SDL_SetHint(SDL_HINT_RENDER_DIRECT3D_THREADSAFE, c"1".as_ptr());
        }
        let window = SDL_CreateWindow(c"Upscaling test".as_ptr(), 128, 128, SDL_WINDOW_HIDDEN);
        let renderer = crate::sdl::create_renderer_with(window, true, false);
        assert!(!renderer.is_null(), "{}", crate::sdl::error());
        let input = SDL_CreateTexture(
            renderer,
            SDL_PIXELFORMAT_RGBA32,
            SDL_TEXTUREACCESS_STATIC,
            32,
            32,
        );
        assert!(!input.is_null(), "{}", crate::sdl::error());
        // 10-bit SDR source matching what `VideoTexture::convert` produces on non-linear
        // (`ABGR2101010` sRGB) vs linear (`RGBA64_FLOAT` linear) renderers.
        let output_linear = renderer_is_linear(renderer);
        let input_10bit_props = SDL_CreateProperties();
        let (ten_bit_fmt, ten_bit_space) = if output_linear {
            (SDL_PIXELFORMAT_RGBA64_FLOAT, SDL_COLORSPACE_SRGB_LINEAR)
        } else {
            (SDL_PIXELFORMAT_ABGR2101010, SDL_COLORSPACE_SRGB)
        };
        SDL_SetNumberProperty(
            input_10bit_props,
            SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
            i64::from(ten_bit_fmt.0),
        );
        SDL_SetNumberProperty(
            input_10bit_props,
            SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
            i64::from(SDL_TEXTUREACCESS_STATIC.0),
        );
        SDL_SetNumberProperty(input_10bit_props, SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, 32);
        SDL_SetNumberProperty(input_10bit_props, SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, 32);
        SDL_SetNumberProperty(
            input_10bit_props,
            SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
            i64::from(ten_bit_space.0),
        );
        if output_linear {
            SDL_SetFloatProperty(
                input_10bit_props,
                SDL_PROP_TEXTURE_CREATE_SDR_WHITE_POINT_FLOAT,
                1.0,
            );
        }
        SDL_SetFloatProperty(
            input_10bit_props,
            SDL_PROP_TEXTURE_CREATE_HDR_HEADROOM_FLOAT,
            1.0,
        );
        let input_10bit = SDL_CreateTextureWithProperties(renderer, input_10bit_props);
        SDL_DestroyProperties(input_10bit_props);
        assert!(!input_10bit.is_null(), "{}", crate::sdl::error());
        let srgb_to_linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let f32_to_f16 = |v: f32| -> u16 {
            let bits = v.to_bits();
            let sign = ((bits >> 16) & 0x8000) as u16;
            let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
            let mant = bits & 0x7f_ffff;
            if exp <= 0 {
                sign
            } else if exp >= 31 {
                sign | 0x7c00
            } else {
                sign | ((exp as u16) << 10) | ((mant >> 13) as u16)
            }
        };
        for color in [Some(0u8), Some(64), Some(128), Some(255), None] {
            let quadrant = |x, y| match (x, y) {
                (false, false) => [255, 0, 0, 255],
                (true, false) => [0, 255, 0, 255],
                (false, true) => [0, 0, 255, 255],
                (true, true) => [255; 4],
            };
            let pixels: Vec<_> = (0..32 * 32)
                .flat_map(|i| {
                    color.map_or_else(|| quadrant(i % 32 >= 16, i / 32 >= 16), |c| [c, c, c, 255])
                })
                .collect();
            assert!(SDL_UpdateTexture(
                input,
                ptr::null(),
                pixels.as_ptr().cast(),
                32 * 4
            ));
            if output_linear {
                let linear_pixels: Vec<u16> = (0..32 * 32)
                    .flat_map(|i| {
                        let [r, g, b, _] = color.map_or_else(
                            || quadrant(i % 32 >= 16, i / 32 >= 16),
                            |c| [c, c, c, 255],
                        );
                        [
                            f32_to_f16(srgb_to_linear(f32::from(r) / 255.0)),
                            f32_to_f16(srgb_to_linear(f32::from(g) / 255.0)),
                            f32_to_f16(srgb_to_linear(f32::from(b) / 255.0)),
                            f32_to_f16(1.0),
                        ]
                    })
                    .collect();
                assert!(SDL_UpdateTexture(
                    input_10bit,
                    ptr::null(),
                    linear_pixels.as_ptr().cast(),
                    32 * 8
                ));
            } else {
                let packed_pixels: Vec<u32> = (0..32 * 32)
                    .map(|i| {
                        let [r, g, b, _] = color.map_or_else(
                            || quadrant(i % 32 >= 16, i / 32 >= 16),
                            |c| [c, c, c, 255],
                        );
                        let to10 = |c: u8| ((u32::from(c) * 1023 + 127) / 255) & 1023;
                        to10(r) | (to10(g) << 10) | (to10(b) << 20) | (3u32 << 30)
                    })
                    .collect();
                assert!(SDL_UpdateTexture(
                    input_10bit,
                    ptr::null(),
                    packed_pixels.as_ptr().cast(),
                    32 * 4
                ));
            }
            for (high_bit_depth, src) in [(false, input), (true, input_10bit)] {
                for mode in [Upscaling::Fsr1, Upscaling::Sgsr1] {
                    let mut upscaler =
                        Upscaler::new(renderer, (32, 32), (128, 128), mode, high_bit_depth)
                            .unwrap_or_else(|e| {
                                panic!("{mode:?} (high_bit_depth={high_bit_depth}) GPU scaler: {e}")
                            });
                    let output = upscaler.draw(renderer, src, 50).unwrap_or_else(|e| {
                        panic!("{mode:?} (high_bit_depth={high_bit_depth}) GPU draw: {e}")
                    });
                    assert!(SDL_GetRenderTarget(renderer).is_null());
                    // Present onto the renderer's final back buffer so SDL's colorspace conversion
                    // (including sRGB->scRGB on linear D3D11 renderers) is exercised end-to-end.
                    assert!(SDL_RenderClear(renderer));
                    assert!(SDL_RenderTexture(
                        renderer,
                        output,
                        ptr::null(),
                        ptr::null()
                    ));
                    let surface = SDL_RenderReadPixels(renderer, ptr::null());
                    assert!(!surface.is_null(), "{}", crate::sdl::error());
                    // Disable SDL's HDR-to-SDR tone mapping on HDR displays so SDR white-point
                    // normalization reads back without highlight compression.
                    SDL_SetStringProperty(
                        SDL_GetSurfaceProperties(surface),
                        SDL_PROP_SURFACE_TONEMAP_OPERATOR_STRING,
                        c"none".as_ptr(),
                    );
                    let rgba = SDL_ConvertSurface(surface, SDL_PIXELFORMAT_RGBA32);
                    SDL_DestroySurface(surface);
                    assert!(!rgba.is_null());
                    for y in 0..128 {
                        let row = std::slice::from_raw_parts(
                            ((*rgba).pixels as *const u8).add(y * (*rgba).pitch as usize),
                            128 * 4,
                        );
                        for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
                            if color.is_none() && (x.abs_diff(64) < 8 || y.abs_diff(64) < 8) {
                                continue;
                            }
                            let expected = color
                                .map_or_else(|| quadrant(x >= 64, y >= 64), |c| [c, c, c, 255]);
                            assert!(
                                pixel[..3]
                                    .iter()
                                    .zip(&expected)
                                    .all(|(c, e)| c.abs_diff(*e) <= 2),
                                "{mode:?} (high_bit_depth={high_bit_depth}) at ({x},{y}): {expected:?} -> {pixel:?}"
                            );
                        }
                    }
                    SDL_DestroySurface(rgba);
                }
            }
        }
        SDL_DestroyTexture(input_10bit);
        SDL_DestroyTexture(input);
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_Quit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn upscaled_grey(high_bit_depth: bool) -> (f32, f32) {
        crate::sdl::tests::on_a_darker_screen(|renderer| unsafe {
            // SAFETY: a live renderer; the textures and the upscaler go before it.
            let input = crate::sdl::tests::grey_yuv(renderer);
            let sizes = ((64, 64), (128, 128));
            let mut upscaler =
                Upscaler::new(renderer, sizes.0, sizes.1, Upscaling::Fsr1, high_bit_depth).unwrap();
            let output = upscaler.draw(renderer, input, 50).unwrap();
            SDL_SetTextureBlendMode(output, SDL_BLENDMODE_NONE);
            assert!(SDL_RenderTexture(
                renderer,
                output,
                ptr::null(),
                ptr::null()
            ));
            let shown = crate::sdl::tests::middle(renderer);
            SDL_DestroyTexture(input);
            shown
        })
    }

    /// An 8-bit picture on an HDR renderer was encoded twice on its way in, and came out too bright.
    #[cfg(windows)]
    #[test]
    fn an_upscaled_8_bit_picture_keeps_its_grey_on_an_hdr_renderer() {
        let (_, made) = upscaled_grey(false);
        assert!((made - 0.54).abs() < 0.05, "{made}");
    }

    /// The copy in was drawn at the colour scale, and the finished picture once more.
    #[cfg(windows)]
    #[test]
    fn an_upscaled_picture_has_the_white_of_the_screen_the_window_is_on_now() {
        let (moved, made) = upscaled_grey(true);
        assert!((made - 0.54).abs() < 0.05, "{made}");
        assert!((moved - made).abs() < 0.01, "{moved} for {made}");
    }

    #[test]
    fn the_upscalers_read_only_the_picture_of_a_padded_texture() {
        // A 2184x1968 stream's AV1 picture in its 2240x1968 texture.
        let rect = source_rect((2184, 1968));
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (0.0, 0.0, 2184.0, 1968.0));
    }

    #[test]
    fn upscaler_selects_high_bit_depth_targets_and_skips_redundant_rgb_copy() {
        assert!(is_high_bit_depth_format(SDL_PIXELFORMAT_P010));
        assert!(is_high_bit_depth_format(SDL_PIXELFORMAT_ABGR2101010));
        assert!(is_high_bit_depth_format(SDL_PIXELFORMAT_RGBA64_FLOAT));
        assert!(!is_high_bit_depth_format(SDL_PIXELFORMAT_NV12));
        assert!(!is_high_bit_depth_format(SDL_PIXELFORMAT_RGBA32));

        assert!(
            target_formats(true, false)
                == [
                    SDL_PIXELFORMAT_ABGR2101010,
                    SDL_PIXELFORMAT_RGBA64_FLOAT,
                    SDL_PIXELFORMAT_RGBA32
                ]
        );
        assert!(
            target_formats(true, true) == [SDL_PIXELFORMAT_RGBA64_FLOAT, SDL_PIXELFORMAT_RGBA32],
            "linear (scRGB) renderers must skip ABGR2101010 to avoid SDL D3D11 INPUTTYPE_UNSPECIFIED midtone washout"
        );
        assert!(target_formats(false, false) == [SDL_PIXELFORMAT_RGBA32]);
        assert!(target_formats(false, true) == target_formats(true, true));
        assert_eq!(
            target_colorspace_for(SDL_PIXELFORMAT_ABGR2101010).0,
            SDL_COLORSPACE_SRGB.0,
            "10-bit SDR ABGR2101010 upscaler targets must explicitly tag SDL_COLORSPACE_SRGB"
        );
        assert_eq!(
            target_colorspace_for(SDL_PIXELFORMAT_RGBA64_FLOAT).0,
            SDL_COLORSPACE_SRGB_LINEAR.0
        );
        assert_eq!(
            target_colorspace_for(SDL_PIXELFORMAT_RGBA32).0,
            SDL_COLORSPACE_SRGB.0
        );

        // Unpadded RGB texture with identity warp and matching colorspace skips textures[0] copy.
        assert!(can_skip_input_copy(
            true,
            (1920, 1080),
            (1920, 1080),
            SDL_PIXELFORMAT_ABGR2101010,
            SDL_COLORSPACE_SRGB,
            SDL_COLORSPACE_SRGB,
        ));
        assert!(can_skip_input_copy(
            true,
            (1920, 1080),
            (1920, 1080),
            SDL_PIXELFORMAT_RGBA32,
            SDL_COLORSPACE_SRGB,
            SDL_COLORSPACE_SRGB,
        ));
        // Non-identity Frame Warp, alignment padding, YUV source, or colorspace mismatch must copy.
        assert!(!can_skip_input_copy(
            false,
            (1920, 1080),
            (1920, 1080),
            SDL_PIXELFORMAT_RGBA32,
            SDL_COLORSPACE_SRGB,
            SDL_COLORSPACE_SRGB,
        ));
        assert!(!can_skip_input_copy(
            true,
            (1920, 1088),
            (1920, 1080),
            SDL_PIXELFORMAT_RGBA32,
            SDL_COLORSPACE_SRGB,
            SDL_COLORSPACE_SRGB,
        ));
        assert!(!can_skip_input_copy(
            true,
            (1920, 1080),
            (1920, 1080),
            SDL_PIXELFORMAT_NV12,
            SDL_COLORSPACE_SRGB,
            SDL_COLORSPACE_SRGB,
        ));
        assert!(!can_skip_input_copy(
            true,
            (1920, 1080),
            (1920, 1080),
            SDL_PIXELFORMAT_RGBA64_FLOAT,
            SDL_COLORSPACE_SRGB_LINEAR,
            SDL_COLORSPACE_SRGB,
        ));
    }

    #[test]
    fn direct_filter_ring_caches_rotating_surfaces_and_bounds_capacity() {
        let mut ring = DirectFilterRing::new();
        for i in 0..DIRECT_FILTER_CACHE_CAP {
            let key = (0x1000 + i, 0x2000 + i);
            assert_eq!(ring.find(key), None);
            assert!(!ring.is_full());
            assert_eq!(ring.push(key), i);
        }
        assert!(ring.is_full());
        // Rotating back across all cached surfaces hits existing binding slots.
        for i in 0..DIRECT_FILTER_CACHE_CAP {
            assert_eq!(ring.find((0x1000 + i, 0x2000 + i)), Some(i));
        }
        // A different backing pointer for the same SDL_Texture misses.
        assert_eq!(ring.find((0x1000, 0x9999)), None);
        // Resetting clears cleanly so a recreated decoder starts fresh from slot 0.
        ring = DirectFilterRing::new();
        assert!(!ring.is_full());
        assert_eq!(ring.find((0x1000, 0x2000)), None);
        assert_eq!(ring.push((0x3000, 0x4000)), 0);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    #[ignore = "requires a D3D11 or Vulkan display"]
    fn gpu_scalers_preserve_flat_colors_and_release_targets() {
        if !crate::sdl::skip_without_display() {
            super::check_scalers();
        }
    }
}
