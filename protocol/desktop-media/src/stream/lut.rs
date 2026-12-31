//! Client-side 3D LUT color calibration pipeline (`Nightjar #356`).
//!
//! Runs a single 3D LUT evaluation on display-referred video RGB after YUV/plane reconstruction,
//! Frame Warp (with vertex-color edge fade), upscaling, and tone mapping, and before final output
//! encoding/dither. Never modifies Nightjar's own UI (cursor, HUD, Control Center, overlays) and
//! adds zero passes or targets when no enabled LUT applies to the active display/dynamic range.

use std::path::{Path, PathBuf};
use std::ptr;

use nightjar_desktop_config::config::load_color_lut_asset_from_dir;
use nightjar_desktop_config::strings::tr;
use nightjar_policy::color_lut::{
    ActiveLutDecision, ColorLutStore, LutKind, LutSlot, ParsedLut, StreamTransfer, validate_domain,
};
use sdl3_sys::everything::*;

use super::frame_warp::{self, Mesh, WarpDraw};
use super::present::hdr_white_level;
use super::shader::Shader;

/// Color-space / transfer mode indices shared with `lut3d.hlsl` (`MODE_*`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    /// Encoded sRGB `[0, 1]` (e.g. 8-bit `RGBA32` on sRGB renderer or 10-bit `ABGR2101010` SRGB).
    EncSdr = 0,
    /// Linear sRGB / BT.709 where `1.0` equals SDR white (`input_unit_nits` / `output_unit_nits`).
    LinSrgb = 1,
    /// Encoded BT.2020 SMPTE ST 2084 PQ `[0, 1]` (e.g. D3D11 enhanced `ABGR2101010` HDR10).
    Pq2020 = 2,
    /// Extended linear BT.709 (scRGB or EDR) preserving negative wide-gamut BT.2020 values.
    Lin709 = 3,
}

/// 64-byte, 16-byte-register-packed fragment uniform block (4-byte Rust alignment) matching
/// `LutParams` in `lut3d.hlsl` and `metal/lut3d.metal`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LutUniforms {
    pub domain_min: [f32; 3],
    pub lut_size: f32,
    pub domain_inv_span: [f32; 3],
    pub input_unit_nits: f32,
    pub output_unit_nits: f32,
    pub src_mode: u32,
    pub dst_mode: u32,
    pub flags: u32,
    /// `xy = uvOffset`, `zw = uvScale`. SDL_GPU draws pass `[0, 0, 1, 1]` because
    /// `tri_texture.vert` already supplies exact source-cropped UVs; D3D11 fullscreen triangle
    /// passes normalized crop coordinates.
    pub uv_rect: [f32; 4],
}

/// Which Desktop presenter backend executes the 3D LUT pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// SDL `"gpu"` renderer (`SDL_GPURenderState` on Vulkan or Metal).
    SdlGpu,
    /// Windows Direct3D 11 renderer (`stream/d3d11/lut.rs` native `ID3D11Texture3D` pass).
    D3d11,
}

/// Pooled RGB intermediate / output texture category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntermediateKind {
    /// 8-bit SDR RGB (`SDL_PIXELFORMAT_RGBA32`, `SDL_COLORSPACE_SRGB`). Never used on linear
    /// renderers where SDL backs `RGBA32` with `*_UNORM_SRGB`.
    Rgba32Srgb,
    /// 10-bit SDR RGB (`SDL_PIXELFORMAT_ABGR2101010`, explicitly tagged `SDL_COLORSPACE_SRGB` via
    /// `SDL_CreateTextureWithProperties` — never relying on SDL's HDR10 default!).
    Abgr2101010Srgb,
    /// 10-bit HDR10 PQ RGB (`SDL_PIXELFORMAT_ABGR2101010`, `SDL_COLORSPACE_HDR10`).
    Abgr2101010Hdr10,
    /// 16-bit half-float linear RGB (`SDL_PIXELFORMAT_RGBA64_FLOAT`, `SDL_COLORSPACE_SRGB_LINEAR`).
    Rgba64FloatLinear,
}

/// Pure texture-creation specification for pooled RGB intermediates.
#[derive(Clone, Copy, PartialEq)]
pub struct TextureSpec {
    pub format: SDL_PixelFormat,
    pub colorspace: SDL_Colorspace,
    pub sdr_white_point: Option<f32>,
    pub hdr_headroom: Option<f32>,
}

/// Builds the exact SDL texture properties for `kind`, ensuring `ABGR2101010` 10-bit SDR
/// intermediates ALWAYS tag `SDL_COLORSPACE_SRGB` explicitly rather than inheriting SDL's HDR10
/// default for 10-bit RGB formats.
#[must_use]
pub fn texture_spec(
    kind: IntermediateKind,
    sdr_white_point: Option<f32>,
    hdr_headroom: Option<f32>,
) -> TextureSpec {
    match kind {
        IntermediateKind::Rgba32Srgb => TextureSpec {
            format: SDL_PIXELFORMAT_RGBA32,
            colorspace: SDL_COLORSPACE_SRGB,
            sdr_white_point: None,
            hdr_headroom: Some(1.0),
        },
        IntermediateKind::Abgr2101010Srgb => TextureSpec {
            format: SDL_PIXELFORMAT_ABGR2101010,
            colorspace: SDL_COLORSPACE_SRGB,
            sdr_white_point: None,
            hdr_headroom: Some(1.0),
        },
        IntermediateKind::Abgr2101010Hdr10 => TextureSpec {
            format: SDL_PIXELFORMAT_ABGR2101010,
            colorspace: SDL_COLORSPACE_HDR10,
            sdr_white_point,
            hdr_headroom,
        },
        IntermediateKind::Rgba64FloatLinear => TextureSpec {
            format: SDL_PIXELFORMAT_RGBA64_FLOAT,
            colorspace: SDL_COLORSPACE_SRGB_LINEAR,
            // Linear targets use SDR_white_point = 1.0 so 1.0 == white_nits uniformly across
            // scRGB and macOS EDR.
            sdr_white_point: Some(1.0),
            hdr_headroom,
        },
    }
}

/// Pure inputs describing the source video texture and destination renderer state for planning a
/// 3D LUT pass.
#[derive(Clone, Copy, PartialEq)]
pub struct LutPlanInput {
    pub backend: Backend,
    pub kind: LutKind,
    pub src_format: SDL_PixelFormat,
    pub src_colorspace: SDL_Colorspace,
    pub src_hdr_headroom: f32,
    pub output_linear: bool,
    pub output_sdr_white: f32,
    pub output_hdr_headroom: f32,
    pub render_color_scale: f32,
    /// Reference SDR white in nits (`80.0 * hdr_white_level(renderer)`): `203.0` on macOS EDR or
    /// 203-nit Windows/Linux scRGB, `80.0` on 80-nit scRGB.
    pub white_nits: f32,
    pub ten_bit_source: bool,
    /// True when Frame Warp has a non-identity shift/lens (D3D11 materializes Warp before LUT).
    pub has_warp: bool,
    /// True on Windows D3D11 when `VideoTexture::materialize_direct_for_lut` will render a
    /// decoded or AMF-enhanced NV12/P010 picture through `Direct::draw_warped` into `pool_src`,
    /// preserving 10-bit SDR decoding, HDR10+ dynamic peaks, measured histogram peaks, and Warp.
    pub direct_materialize: bool,
}

/// Planned materialization and shader color-space configuration for one video frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LutPlan {
    /// If `Some`, materialize the source texture via SDL into this RGB intermediate first (YUV ->
    /// RGB conversion, SDL Chrome tone mapping, and on D3D11 Frame Warp edge fade).
    pub materialize: Option<IntermediateKind>,
    /// Headroom property to tag on `materialize` (when `Rgba64FloatLinear`).
    pub materialize_headroom: Option<f32>,
    /// Output RGB texture kind for D3D11 (`None` for `Backend::SdlGpu`, which draws straight to
    /// the back buffer via `SDL_GPURenderState`).
    pub d3d11_output: Option<IntermediateKind>,
    pub src_mode: ColorMode,
    pub dst_mode: ColorMode,
    pub input_unit_nits: f32,
    pub output_unit_nits: f32,
}

fn is_srgb_hardware_decoded_8bit(format: SDL_PixelFormat) -> bool {
    matches!(
        format,
        SDL_PIXELFORMAT_RGBA32
            | SDL_PIXELFORMAT_BGRA32
            | SDL_PIXELFORMAT_XRGB8888
            | SDL_PIXELFORMAT_XBGR8888
    )
}

fn is_direct_rgb_format(format: SDL_PixelFormat) -> bool {
    is_srgb_hardware_decoded_8bit(format)
        || matches!(
            format,
            SDL_PIXELFORMAT_ABGR2101010 | SDL_PIXELFORMAT_RGBA64_FLOAT
        )
}

/// Plans RGB materialization, shader input/output modes, and explicit luminance unit scaling for
/// both SDL_GPU and Windows D3D11 backends.
#[must_use]
pub fn plan_lut_pass(input: &LutPlanInput) -> LutPlan {
    let white_nits = if input.white_nits.is_finite() && input.white_nits > 0.0 {
        input.white_nits
    } else {
        80.0
    };
    let out_sdr_white = if input.output_sdr_white.is_finite() && input.output_sdr_white > 0.0 {
        input.output_sdr_white
    } else {
        1.0
    };
    let color_scale = if input.render_color_scale.is_finite() && input.render_color_scale > 0.0 {
        input.render_color_scale
    } else {
        1.0
    };
    let out_headroom = if input.output_hdr_headroom.is_finite() && input.output_hdr_headroom > 0.0 {
        input.output_hdr_headroom
    } else {
        1.0
    };
    let src_headroom = if input.src_hdr_headroom.is_finite() && input.src_hdr_headroom > 0.0 {
        input.src_hdr_headroom
    } else {
        1.0
    };

    // Match SDL3's exact tone-mapping predicate (`SDL_render_gpu.c:923`).
    let needs_tonemap = match input.kind {
        LutKind::Hdr => src_headroom > out_headroom,
        LutKind::Sdr => src_headroom > 1.0,
    };

    let src_is_rgb = is_direct_rgb_format(input.src_format);
    let src_is_pq_rgb = input.src_format == SDL_PIXELFORMAT_ABGR2101010
        && input.src_colorspace == SDL_COLORSPACE_HDR10;
    let src_is_srgb_10 = input.src_format == SDL_PIXELFORMAT_ABGR2101010
        && input.src_colorspace == SDL_COLORSPACE_SRGB;
    let src_is_float_lin = input.src_format == SDL_PIXELFORMAT_RGBA64_FLOAT
        && input.src_colorspace == SDL_COLORSPACE_SRGB_LINEAR;
    let src_is_8bit_srgb = is_srgb_hardware_decoded_8bit(input.src_format)
        && matches!(
            input.src_colorspace,
            SDL_COLORSPACE_SRGB | SDL_COLORSPACE_UNKNOWN
        );

    // Back-buffer linear unit for SDL_GPU:
    // - scRGB (output_sdr_white = white_nits / 80.0): white_nits / (white_nits / 80.0) = 80.0 nits
    // - macOS/iOS EDR (output_sdr_white = 1.0, white_nits = 203.0): 203.0 nits
    let backbuffer_unit_nits = white_nits / (out_sdr_white * color_scale);

    // Choose the materialization target if SDL must first run YUV->RGB, tone mapping, or (on D3D11)
    // Frame Warp before the LUT pass.
    let sdr_materialize_kind = if input.output_linear {
        // Linear renderers back RGBA32 with *_UNORM_SRGB, so always materialize into RGBA64_FLOAT.
        IntermediateKind::Rgba64FloatLinear
    } else if input.ten_bit_source {
        IntermediateKind::Abgr2101010Srgb
    } else {
        IntermediateKind::Rgba32Srgb
    };

    match input.backend {
        Backend::SdlGpu => {
            let (dst_mode, output_unit_nits) = match input.kind {
                LutKind::Hdr => (ColorMode::Lin709, backbuffer_unit_nits),
                LutKind::Sdr if input.output_linear => (ColorMode::LinSrgb, backbuffer_unit_nits),
                LutKind::Sdr => (ColorMode::EncSdr, white_nits),
            };

            let direct_src_mode = if !src_is_rgb || needs_tonemap {
                None
            } else {
                match input.kind {
                    LutKind::Hdr => {
                        if src_is_float_lin {
                            Some(ColorMode::Lin709)
                        } else if src_is_pq_rgb {
                            Some(ColorMode::Pq2020)
                        } else {
                            None
                        }
                    }
                    LutKind::Sdr => {
                        if src_is_float_lin {
                            Some(ColorMode::LinSrgb)
                        } else if src_is_srgb_10 {
                            Some(ColorMode::EncSdr)
                        } else if src_is_8bit_srgb {
                            // On a linear SDL_GPU renderer, SDL creates RGBA32/BGRA32 as
                            // *_UNORM_SRGB, so sampling returns hardware-decoded linear sRGB.
                            Some(if input.output_linear {
                                ColorMode::LinSrgb
                            } else {
                                ColorMode::EncSdr
                            })
                        } else {
                            None
                        }
                    }
                }
            };

            if let Some(src_mode) = direct_src_mode {
                return LutPlan {
                    materialize: None,
                    materialize_headroom: None,
                    d3d11_output: None,
                    src_mode,
                    dst_mode,
                    input_unit_nits: white_nits,
                    output_unit_nits,
                };
            }

            let (mat_kind, mat_headroom, src_mode) = match input.kind {
                LutKind::Hdr => (
                    IntermediateKind::Rgba64FloatLinear,
                    Some(out_headroom),
                    ColorMode::Lin709,
                ),
                LutKind::Sdr => match sdr_materialize_kind {
                    IntermediateKind::Rgba64FloatLinear => (
                        IntermediateKind::Rgba64FloatLinear,
                        Some(1.0),
                        ColorMode::LinSrgb,
                    ),
                    other => (other, Some(1.0), ColorMode::EncSdr),
                },
            };

            LutPlan {
                materialize: Some(mat_kind),
                materialize_headroom: mat_headroom,
                d3d11_output: None,
                src_mode,
                dst_mode,
                input_unit_nits: white_nits,
                output_unit_nits,
            }
        }
        Backend::D3d11 => {
            // Direct PQ -> PQ path for enhanced ABGR2101010 HDR10 without tone-map or Frame Warp.
            if !input.direct_materialize
                && input.kind == LutKind::Hdr
                && src_is_pq_rgb
                && !needs_tonemap
                && !input.has_warp
            {
                return LutPlan {
                    materialize: None,
                    materialize_headroom: None,
                    d3d11_output: Some(IntermediateKind::Abgr2101010Hdr10),
                    src_mode: ColorMode::Pq2020,
                    dst_mode: ColorMode::Pq2020,
                    input_unit_nits: white_nits,
                    output_unit_nits: white_nits,
                };
            }

            if input.kind == LutKind::Hdr {
                let needs_mat = input.direct_materialize
                    || !src_is_float_lin
                    || needs_tonemap
                    || input.has_warp;
                return LutPlan {
                    materialize: needs_mat.then_some(IntermediateKind::Rgba64FloatLinear),
                    materialize_headroom: needs_mat.then_some(out_headroom),
                    d3d11_output: Some(IntermediateKind::Rgba64FloatLinear),
                    src_mode: ColorMode::Lin709,
                    dst_mode: ColorMode::Lin709,
                    input_unit_nits: white_nits,
                    output_unit_nits: white_nits,
                };
            }

            // SDR LUT on Windows D3D11:
            let output_kind = sdr_materialize_kind;
            let dst_mode = match output_kind {
                IntermediateKind::Rgba64FloatLinear => ColorMode::LinSrgb,
                IntermediateKind::Abgr2101010Srgb | IntermediateKind::Rgba32Srgb => {
                    ColorMode::EncSdr
                }
                IntermediateKind::Abgr2101010Hdr10 => unreachable!(),
            };

            let direct_src_mode =
                if input.direct_materialize || !src_is_rgb || needs_tonemap || input.has_warp {
                    None
                } else if src_is_float_lin {
                    Some(ColorMode::LinSrgb)
                } else if src_is_srgb_10 {
                    Some(ColorMode::EncSdr)
                } else if src_is_8bit_srgb {
                    // D3D11 SDL also promotes RGBA32/BGRA32/XRGB8888 to *_UNORM_SRGB when the
                    // renderer output colorspace is SRGB_LINEAR.
                    Some(if input.output_linear {
                        ColorMode::LinSrgb
                    } else {
                        ColorMode::EncSdr
                    })
                } else {
                    None
                };

            if let Some(src_mode) = direct_src_mode {
                return LutPlan {
                    materialize: None,
                    materialize_headroom: None,
                    d3d11_output: Some(output_kind),
                    src_mode,
                    dst_mode,
                    input_unit_nits: white_nits,
                    output_unit_nits: white_nits,
                };
            }

            let mat_src_mode = match output_kind {
                IntermediateKind::Rgba64FloatLinear => ColorMode::LinSrgb,
                _ => ColorMode::EncSdr,
            };
            LutPlan {
                materialize: Some(output_kind),
                materialize_headroom: Some(1.0),
                d3d11_output: Some(output_kind),
                src_mode: mat_src_mode,
                dst_mode,
                input_unit_nits: white_nits,
                output_unit_nits: white_nits,
            }
        }
    }
}

/// Computes normalized `uvRect` (`[offset_x, offset_y, scale_x, scale_y]`) for cropping a source
/// texture of dimensions `(tex_w, tex_h)` to `source_rect`.
#[must_use]
pub fn uv_rect_for_crop(tex_w: f32, tex_h: f32, source_rect: Option<&SDL_FRect>) -> [f32; 4] {
    let Some(r) = source_rect else {
        return [0.0, 0.0, 1.0, 1.0];
    };
    if tex_w <= 0.0 || tex_h <= 0.0 {
        return [0.0, 0.0, 1.0, 1.0];
    }
    [
        (r.x / tex_w).clamp(0.0, 1.0),
        (r.y / tex_h).clamp(0.0, 1.0),
        (r.w / tex_w).clamp(0.0, 1.0),
        (r.h / tex_h).clamp(0.0, 1.0),
    ]
}

/// True when the named SDL renderer supports Nightjar's 3D LUT pass on this platform.
#[must_use]
pub fn can_apply_lut_on_renderer(renderer_name: &str) -> bool {
    can_apply_lut_on_renderer_for(renderer_name, cfg!(windows))
}

/// Platform-parameterized variant of [`can_apply_lut_on_renderer`] for cross-platform unit tests.
#[must_use]
pub fn can_apply_lut_on_renderer_for(renderer_name: &str, windows: bool) -> bool {
    renderer_name.eq_ignore_ascii_case("gpu")
        || (windows && renderer_name.eq_ignore_ascii_case("direct3d11"))
}

/// True when `store` has at least one enabled LUT slot (SDR or HDR10) assigned to `display_id`
/// (respecting foldable fallback).
#[must_use]
pub fn display_has_enabled_lut(store: &ColorLutStore, display_id: &str) -> bool {
    let Some((entry, _, _)) = store.resolve_display(display_id) else {
        return false;
    };
    entry.sdr.as_ref().is_some_and(|s| s.enabled) || entry.hdr.as_ref().is_some_and(|s| s.enabled)
}

/// True when launching a stream with `(stream_hdr, display_hdr)` on `display_id` actually has an
/// eligible enabled LUT AND its immutable `.njlut` asset exists on disk, so Automatic renderer
/// selection should promote to SDL_GPU without promoting SDR streams for HDR-only LUTs or missing
/// files.
#[must_use]
pub fn display_needs_gpu_for_lut(
    store: &ColorLutStore,
    assets_dir: &Path,
    display_id: &str,
    stream_hdr: bool,
    display_hdr: bool,
) -> bool {
    let Some((entry, _, _)) = store.resolve_display(display_id) else {
        return false;
    };
    let slot = if stream_hdr && display_hdr {
        entry.hdr.as_ref().filter(|s| s.enabled)
    } else {
        entry.sdr.as_ref().filter(|s| s.enabled)
    };
    let Some(slot) = slot else {
        return false;
    };
    nightjar_policy::color_lut::is_valid_file_id(&slot.file_id)
        && assets_dir.join(format!("{}.njlut", slot.file_id)).is_file()
}

/// Pure gating helper: when a 3D LUT is active, direct bypass paths (`kms_scanout`,
/// `video_only`/`pq_target`, `draw_direct`, and Windows `direct_packed`) must step aside so SDL
/// keeps its regular linear back buffer + existing presentation shaders and video passes through
/// the single LUT stage.
#[must_use]
pub const fn gates_direct_paths(lut_active: bool) -> bool {
    lut_active
}

/// Resolves the effective `(output_is_hdr, stream_transfer)` passed to
/// [`ColorLutStore::resolve_active`], respecting `HdrOutput` debounce, RTX Video HDR SDR-to-HDR
/// promotion, and HDR-to-SDR tone-mapped fallback so the wrong-domain LUT is never applied.
#[must_use]
pub fn effective_lut_domain(
    debounced_hdr_output: Option<bool>,
    texture_is_hdr: bool,
    texture_transfer: StreamTransfer,
    enhancer_sdr_to_hdr: bool,
    renderer_hdr_available: bool,
) -> (bool, StreamTransfer) {
    if enhancer_sdr_to_hdr {
        return (true, StreamTransfer::Pq);
    }
    if !texture_is_hdr {
        return (false, StreamTransfer::Sdr);
    }
    let output_is_hdr = debounced_hdr_output.unwrap_or(renderer_hdr_available);
    (output_is_hdr, texture_transfer)
}

/// Outcome returned by [`StreamLut::prepare`] at the start of a frame before early path gating.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrepareOutcome {
    /// True when the active LUT pass will run on this frame (must gate KMS scanout, `video_only`,
    /// `pq_target`, and `draw_direct`).
    pub active: bool,
    /// Optional one-time user-facing toast (e.g. unsupported renderer or missing/corrupt file).
    pub toast: Option<String>,
}

struct PooledTexture {
    texture: *mut SDL_Texture,
    width: i32,
    height: i32,
    kind: IntermediateKind,
    white_point_bits: u32,
    headroom_bits: u32,
}

impl PooledTexture {
    fn matches(
        &self,
        width: i32,
        height: i32,
        kind: IntermediateKind,
        white_point: Option<f32>,
        headroom: Option<f32>,
    ) -> bool {
        self.width == width
            && self.height == height
            && self.kind == kind
            && self.white_point_bits == white_point.unwrap_or(-1.0).to_bits()
            && self.headroom_bits == headroom.unwrap_or(-1.0).to_bits()
    }

    unsafe fn create(
        renderer: *mut SDL_Renderer,
        width: i32,
        height: i32,
        kind: IntermediateKind,
        white_point: Option<f32>,
        headroom: Option<f32>,
    ) -> Option<Self> {
        let spec = texture_spec(kind, white_point, headroom);
        // SAFETY: Caller guarantees `renderer` is live on the presenting thread.
        let texture = unsafe { create_target_texture(renderer, width, height, spec) };
        if texture.is_null() {
            return None;
        }
        Some(Self {
            texture,
            width,
            height,
            kind,
            white_point_bits: white_point.unwrap_or(-1.0).to_bits(),
            headroom_bits: headroom.unwrap_or(-1.0).to_bits(),
        })
    }
}

impl Drop for PooledTexture {
    fn drop(&mut self) {
        if !self.texture.is_null() {
            // SAFETY: Texture created on the presenting thread's renderer, destroyed before
            // renderer teardown (`StreamLut::destroy` in `Streaming::finish`).
            unsafe { SDL_DestroyTexture(self.texture) };
            self.texture = ptr::null_mut();
        }
    }
}

unsafe fn create_target_texture(
    renderer: *mut SDL_Renderer,
    width: i32,
    height: i32,
    spec: TextureSpec,
) -> *mut SDL_Texture {
    if width <= 0 || height <= 0 {
        return ptr::null_mut();
    }
    // SAFETY: Caller guarantees `renderer` is live on the presenting thread.
    unsafe {
        let props = SDL_CreateProperties();
        if props == 0 {
            return ptr::null_mut();
        }
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
            i64::from(spec.format.0),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
            i64::from(SDL_TEXTUREACCESS_TARGET.0),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
            i64::from(spec.colorspace.0),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER,
            i64::from(width),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER,
            i64::from(height),
        );
        if let Some(wp) = spec.sdr_white_point
            && wp.is_finite()
            && wp > 0.0
        {
            SDL_SetFloatProperty(props, SDL_PROP_TEXTURE_CREATE_SDR_WHITE_POINT_FLOAT, wp);
        }
        if let Some(hr) = spec.hdr_headroom
            && hr.is_finite()
            && hr > 0.0
        {
            SDL_SetFloatProperty(props, SDL_PROP_TEXTURE_CREATE_HDR_HEADROOM_FLOAT, hr);
        }
        let texture = SDL_CreateTextureWithProperties(renderer, props);
        SDL_DestroyProperties(props);
        if !texture.is_null() {
            SDL_SetTextureScaleMode(texture, SDL_SCALEMODE_LINEAR);
            SDL_SetTextureBlendMode(texture, SDL_BLENDMODE_NONE);
        }
        texture
    }
}

struct SdlGpuLut {
    renderer: *mut SDL_Renderer,
    device: *mut SDL_GPUDevice,
    shader: *mut SDL_GPUShader,
    sampler: *mut SDL_GPUSampler,
    lut_texture: *mut SDL_GPUTexture,
    state: *mut SDL_GPURenderState,
    last_uniforms: Option<LutUniforms>,
}

impl SdlGpuLut {
    unsafe fn new(renderer: *mut SDL_Renderer, lut: &ParsedLut) -> Result<Self, String> {
        let n = lut.size;
        let expected_bytes = (n as usize)
            .checked_mul(n as usize)
            .and_then(|v| v.checked_mul(n as usize))
            .and_then(|v| v.checked_mul(8))
            .ok_or_else(|| "3D LUT dimensions overflow".to_owned())?;
        if lut.rgba16f.len() != expected_bytes {
            return Err("3D LUT RGBA16F payload size mismatch".to_owned());
        }
        // SAFETY: Caller guarantees `renderer` is a live SDL `"gpu"` renderer on this thread.
        unsafe {
            let device: *mut SDL_GPUDevice =
                crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER).cast();
            if device.is_null() {
                return Err("renderer has no SDL GPU device".to_owned());
            }
            if !SDL_GPUTextureSupportsFormat(
                device,
                SDL_GPU_TEXTUREFORMAT_R16G16B16A16_FLOAT,
                SDL_GPU_TEXTURETYPE_3D,
                SDL_GPU_TEXTUREUSAGE_SAMPLER,
            ) {
                return Err("GPU does not support RGBA16F 3D textures".to_owned());
            }
            let shader = SDL_CreateGPUShader(device, &Shader::Lut3d.info());
            if shader.is_null() {
                return Err(format!(
                    "cannot create 3D LUT shader: {}",
                    crate::sdl::error()
                ));
            }
            let sampler = SDL_CreateGPUSampler(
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
            if sampler.is_null() {
                let err = format!("cannot create 3D LUT sampler: {}", crate::sdl::error());
                SDL_ReleaseGPUShader(device, shader);
                return Err(err);
            }
            let lut_texture = SDL_CreateGPUTexture(
                device,
                &SDL_GPUTextureCreateInfo {
                    r#type: SDL_GPU_TEXTURETYPE_3D,
                    format: SDL_GPU_TEXTUREFORMAT_R16G16B16A16_FLOAT,
                    usage: SDL_GPU_TEXTUREUSAGE_SAMPLER,
                    width: n,
                    height: n,
                    layer_count_or_depth: n,
                    num_levels: 1,
                    sample_count: SDL_GPU_SAMPLECOUNT_1,
                    ..Default::default()
                },
            );
            if lut_texture.is_null() {
                let err = format!("cannot create 3D LUT texture: {}", crate::sdl::error());
                SDL_ReleaseGPUSampler(device, sampler);
                SDL_ReleaseGPUShader(device, shader);
                return Err(err);
            }

            let upload_res = upload_sdl_gpu_3d_texture(device, lut_texture, n, &lut.rgba16f);
            if let Err(err) = upload_res {
                SDL_ReleaseGPUTexture(device, lut_texture);
                SDL_ReleaseGPUSampler(device, sampler);
                SDL_ReleaseGPUShader(device, shader);
                return Err(err);
            }

            let binding = SDL_GPUTextureSamplerBinding {
                texture: lut_texture,
                sampler,
            };
            let state = SDL_CreateGPURenderState(
                renderer,
                &SDL_GPURenderStateCreateInfo {
                    fragment_shader: shader,
                    num_sampler_bindings: 1,
                    sampler_bindings: &binding,
                    ..Default::default()
                },
            );
            if state.is_null() {
                let err = format!(
                    "cannot create 3D LUT GPU render state: {}",
                    crate::sdl::error()
                );
                SDL_ReleaseGPUTexture(device, lut_texture);
                SDL_ReleaseGPUSampler(device, sampler);
                SDL_ReleaseGPUShader(device, shader);
                return Err(err);
            }

            Ok(Self {
                renderer,
                device,
                shader,
                sampler,
                lut_texture,
                state,
                last_uniforms: None,
            })
        }
    }

    fn matches(&self, renderer: *mut SDL_Renderer) -> bool {
        if renderer != self.renderer || renderer.is_null() {
            return false;
        }
        let device: *mut SDL_GPUDevice =
            crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER).cast();
        !device.is_null() && device == self.device
    }

    unsafe fn set_uniforms(&mut self, uniforms: LutUniforms) -> bool {
        if self.last_uniforms == Some(uniforms) {
            return true;
        }
        // SAFETY: `self.state` is live on `self.renderer`'s thread.
        let ok = unsafe {
            SDL_SetGPURenderStateFragmentUniforms(
                self.state,
                0,
                (&uniforms as *const LutUniforms).cast(),
                std::mem::size_of::<LutUniforms>() as u32,
            )
        };
        self.last_uniforms = ok.then_some(uniforms);
        ok
    }
}

impl Drop for SdlGpuLut {
    fn drop(&mut self) {
        // SAFETY: Objects belong to `self.device` / `self.renderer` and are dropped before
        // renderer teardown (`StreamLut::destroy` in `Streaming::finish`).
        unsafe {
            if !self.state.is_null() {
                SDL_DestroyGPURenderState(self.state);
            }
            if !self.lut_texture.is_null() {
                SDL_ReleaseGPUTexture(self.device, self.lut_texture);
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

unsafe fn upload_sdl_gpu_3d_texture(
    device: *mut SDL_GPUDevice,
    texture: *mut SDL_GPUTexture,
    n: u32,
    bytes: &[u8],
) -> Result<(), String> {
    // SAFETY: Caller guarantees `device` and `texture` are live on this thread and `bytes.len() == 8 * n^3`.
    unsafe {
        let transfer = SDL_CreateGPUTransferBuffer(
            device,
            &SDL_GPUTransferBufferCreateInfo {
                usage: SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD,
                size: bytes.len() as u32,
                ..Default::default()
            },
        );
        if transfer.is_null() {
            return Err(format!(
                "cannot create 3D LUT transfer buffer: {}",
                crate::sdl::error()
            ));
        }
        let mapped = SDL_MapGPUTransferBuffer(device, transfer, false).cast::<u8>();
        if mapped.is_null() {
            let err = format!("cannot map 3D LUT transfer buffer: {}", crate::sdl::error());
            SDL_ReleaseGPUTransferBuffer(device, transfer);
            return Err(err);
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), mapped, bytes.len());
        SDL_UnmapGPUTransferBuffer(device, transfer);

        let commands = SDL_AcquireGPUCommandBuffer(device);
        if commands.is_null() {
            let err = format!(
                "cannot acquire GPU command buffer for 3D LUT upload: {}",
                crate::sdl::error()
            );
            SDL_ReleaseGPUTransferBuffer(device, transfer);
            return Err(err);
        }
        let copy = SDL_BeginGPUCopyPass(commands);
        SDL_UploadToGPUTexture(
            copy,
            &SDL_GPUTextureTransferInfo {
                transfer_buffer: transfer,
                offset: 0,
                pixels_per_row: n,
                rows_per_layer: n,
            },
            &SDL_GPUTextureRegion {
                texture,
                w: n,
                h: n,
                d: n,
                ..Default::default()
            },
            false,
        );
        SDL_EndGPUCopyPass(copy);
        let submitted = SDL_SubmitGPUCommandBuffer(commands);
        SDL_ReleaseGPUTransferBuffer(device, transfer);
        if !submitted {
            return Err(format!(
                "cannot submit 3D LUT upload: {}",
                crate::sdl::error()
            ));
        }
        Ok(())
    }
}

enum GpuPass {
    SdlGpu(SdlGpuLut),
    #[cfg(windows)]
    D3d11(super::d3d11::LutPass),
}

struct LoadedLut {
    file_id: String,
    label: String,
    kind: LutKind,
    domain_min: [f32; 3],
    domain_inv_span: [f32; 3],
    lut_size: f32,
    pass: GpuPass,
}

fn detect_backend(renderer: *mut SDL_Renderer) -> Option<Backend> {
    if renderer.is_null() {
        return None;
    }
    let gpu = crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER);
    if !gpu.is_null() {
        return Some(Backend::SdlGpu);
    }
    #[cfg(windows)]
    {
        let d3d11 = crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_D3D11_DEVICE_POINTER);
        if !d3d11.is_null() {
            return Some(Backend::D3d11);
        }
    }
    None
}

/// Per-stream 3D LUT state, asset loader, pooled RGB intermediates, and A/B session bypass toggle.
pub(crate) struct StreamLut {
    store: ColorLutStore,
    assets_dir: PathBuf,
    display_id: String,
    display_name: String,
    /// Cached enabled SDR/HDR slots for `display_id` (updated only on `new`/`set_display`),
    /// avoiding per-frame HashMap lookups, display-key normalization, and String clones.
    cached_sdr_slot: Option<LutSlot>,
    cached_hdr_slot: Option<LutSlot>,
    /// Session-only A/B toggle (defaults to `true`). Toggling off retains the loaded GPU texture
    /// for zero-hitch re-enable.
    session_enabled: bool,
    loaded: Option<LoadedLut>,
    last_failed_file_id: Option<String>,
    renderer_unsupported_notified: bool,
    missing_asset_notified: Option<String>,
    bypass_notified: Option<ActiveLutDecision>,
    draw_failure_notified: bool,
    pending_draw_failure_toast: Option<String>,
    /// Cached per-renderer fallback when `SDL_PIXELFORMAT_ABGR2101010` render targets are
    /// unsupported so `pool_src`/`pool_dst` do not destroy and recreate every frame.
    abgr2101010_srgb_unsupported: bool,
    last_renderer_ptr: usize,
    pool_src: Option<PooledTexture>,
    pool_dst: Option<PooledTexture>,
}

impl StreamLut {
    fn resolve_cached_slots(
        store: &ColorLutStore,
        display_id: &str,
    ) -> (Option<LutSlot>, Option<LutSlot>) {
        if display_id.trim().is_empty() {
            return (None, None);
        }
        let Some((entry, _, _)) = store.resolve_display(display_id) else {
            return (None, None);
        };
        (
            entry.sdr.as_ref().filter(|s| s.enabled).cloned(),
            entry.hdr.as_ref().filter(|s| s.enabled).cloned(),
        )
    }

    pub fn new(
        store: ColorLutStore,
        assets_dir: PathBuf,
        display_id: String,
        display_name: String,
    ) -> Self {
        let (cached_sdr_slot, cached_hdr_slot) = Self::resolve_cached_slots(&store, &display_id);
        Self {
            store,
            assets_dir,
            display_id,
            display_name,
            cached_sdr_slot,
            cached_hdr_slot,
            session_enabled: true,
            loaded: None,
            last_failed_file_id: None,
            renderer_unsupported_notified: false,
            missing_asset_notified: None,
            bypass_notified: None,
            draw_failure_notified: false,
            pending_draw_failure_toast: None,
            abgr2101010_srgb_unsupported: false,
            last_renderer_ptr: 0,
            pool_src: None,
            pool_dst: None,
        }
    }

    /// True when the current display has at least one enabled SDR or HDR10 LUT configured.
    /// Allows `prepare_color_lut` to exit in O(1) with zero SDL queries when disabled/unassigned.
    pub fn has_any_enabled_for_display(&self) -> bool {
        self.cached_sdr_slot.is_some() || self.cached_hdr_slot.is_some()
    }

    /// Updates the active display identity (e.g. when the stream window moves to another monitor).
    /// Passing empty `display_id` clears LUT eligibility immediately so an unknown monitor never
    /// inherits another display's calibration.
    pub fn set_display(&mut self, display_id: String, display_name: String) {
        if self.display_id != display_id || self.display_name != display_name {
            self.display_id = display_id;
            self.display_name = display_name;
            let (sdr, hdr) = Self::resolve_cached_slots(&self.store, &self.display_id);
            self.cached_sdr_slot = sdr;
            self.cached_hdr_slot = hdr;
            // Allow retrying asset loads if a different display's slot is resolved next.
            self.last_failed_file_id = None;
            self.bypass_notified = None;
            if !self.has_any_enabled_for_display() {
                self.clear_loaded();
            }
        }
    }

    /// Drains any one-time draw-failure toast queued during `draw_video`.
    pub fn take_draw_failure_toast(&mut self) -> Option<String> {
        self.pending_draw_failure_toast.take()
    }

    pub(super) fn note_draw_failure(&mut self, detail: &str) {
        if !self.draw_failure_notified {
            self.draw_failure_notified = true;
            eprintln!(
                "nightjar: 3D LUT draw failed ({detail}); falling back to uncalibrated video"
            );
            self.pending_draw_failure_toast = Some(
                tr("3D LUT color calibration could not be initialized on this GPU.").to_owned(),
            );
        }
    }

    /// Returns `Some((label, enabled))` ONLY when a LUT-capable presenter has an eligible LUT
    /// loaded for the active display (drives the Control Center Picture tab A/B toggle).
    pub fn toggle_available(&self) -> Option<(&str, bool)> {
        self.loaded
            .as_ref()
            .map(|loaded| (loaded.label.as_str(), self.session_enabled))
    }

    /// Sets the session-only A/B toggle without unloading the resident GPU texture.
    pub fn set_session_enabled(&mut self, enabled: bool) -> bool {
        if self.session_enabled == enabled {
            return false;
        }
        self.session_enabled = enabled;
        true
    }

    /// True when a calibrated LUT pass is active for the current frame.
    pub fn is_active(&self) -> bool {
        self.loaded.is_some() && self.session_enabled
    }

    /// Resolves the active LUT slot for `(display_id, effective_hdr_output, transfer)` and ensures
    /// its GPU texture is uploaded before KMS scanout, `video_only`, or `draw_direct` run.
    ///
    /// # Safety
    /// `renderer` must be the live `SDL_Renderer` of the presenting thread.
    pub unsafe fn prepare(
        &mut self,
        renderer: *mut SDL_Renderer,
        effective_hdr_output: bool,
        transfer: StreamTransfer,
    ) -> PrepareOutcome {
        if !self.has_any_enabled_for_display() {
            if self.loaded.is_some() {
                self.clear_loaded();
            }
            return PrepareOutcome {
                active: false,
                toast: None,
            };
        }
        let renderer_ptr = renderer as usize;
        if renderer_ptr != self.last_renderer_ptr {
            self.last_renderer_ptr = renderer_ptr;
            self.abgr2101010_srgb_unsupported = false;
            self.draw_failure_notified = false;
        }
        let (decision, slot_kind_and_ref) =
            if !effective_hdr_output || matches!(transfer, StreamTransfer::Sdr) {
                match self.cached_sdr_slot.as_ref() {
                    Some(_) => (ActiveLutDecision::Apply(LutKind::Sdr), Some(LutKind::Sdr)),
                    None => (ActiveLutDecision::None, None),
                }
            } else {
                match transfer {
                    StreamTransfer::Pq => match self.cached_hdr_slot.as_ref() {
                        Some(_) => (ActiveLutDecision::Apply(LutKind::Hdr), Some(LutKind::Hdr)),
                        None => (ActiveLutDecision::None, None),
                    },
                    StreamTransfer::Hlg => (
                        if self.cached_hdr_slot.is_some() {
                            ActiveLutDecision::BypassHlg
                        } else {
                            ActiveLutDecision::None
                        },
                        None,
                    ),
                    StreamTransfer::DolbyVision => (
                        if self.cached_hdr_slot.is_some() {
                            ActiveLutDecision::BypassDolbyVision
                        } else {
                            ActiveLutDecision::None
                        },
                        None,
                    ),
                    StreamTransfer::Sdr => unreachable!(),
                }
            };

        let Some(kind) = slot_kind_and_ref else {
            if self.loaded.is_some() {
                self.clear_loaded();
            }
            let toast = match decision {
                ActiveLutDecision::BypassDolbyVision if self.bypass_notified != Some(decision) => {
                    self.bypass_notified = Some(decision);
                    Some(tr("3D LUT bypassed for Dolby Vision.").to_owned())
                }
                ActiveLutDecision::BypassHlg if self.bypass_notified != Some(decision) => {
                    self.bypass_notified = Some(decision);
                    Some(tr("3D LUT bypassed for HLG HDR.").to_owned())
                }
                _ => None,
            };
            return PrepareOutcome {
                active: false,
                toast,
            };
        };

        let Some(backend) = detect_backend(renderer) else {
            self.clear_loaded();
            let toast = if !self.renderer_unsupported_notified {
                self.renderer_unsupported_notified = true;
                Some(
                    tr("3D LUT color calibration requires the GPU or Direct3D 11 renderer.")
                        .to_owned(),
                )
            } else {
                None
            };
            return PrepareOutcome {
                active: false,
                toast,
            };
        };

        let slot_ref = match kind {
            LutKind::Sdr => self.cached_sdr_slot.as_ref().expect("checked above"),
            LutKind::Hdr => self.cached_hdr_slot.as_ref().expect("checked above"),
        };

        // Fast path: already loaded the exact file_id on the live device (zero allocations/clones).
        if let Some(loaded) = self.loaded.as_mut()
            && loaded.file_id == slot_ref.file_id
            && pass_matches_renderer(&loaded.pass, renderer)
        {
            loaded.kind = kind;
            return PrepareOutcome {
                active: self.session_enabled,
                toast: None,
            };
        }

        if self.last_failed_file_id.as_deref() == Some(slot_ref.file_id.as_str()) {
            self.clear_loaded();
            return PrepareOutcome {
                active: false,
                toast: None,
            };
        }

        let slot = slot_ref.clone();

        let parsed = match load_color_lut_asset_from_dir(&self.assets_dir, &slot.file_id) {
            Ok(parsed) => parsed,
            Err(err) => {
                eprintln!(
                    "nightjar: failed to load 3D LUT '{}' ({}): {err}",
                    slot.label, slot.file_id
                );
                self.clear_loaded();
                self.last_failed_file_id = Some(slot.file_id.clone());
                let toast = if self.missing_asset_notified.as_deref() != Some(slot.file_id.as_str())
                {
                    self.missing_asset_notified = Some(slot.file_id.clone());
                    Some(
                        tr("3D LUT file could not be loaded; showing uncalibrated video.")
                            .to_owned(),
                    )
                } else {
                    None
                };
                return PrepareOutcome {
                    active: false,
                    toast,
                };
            }
        };

        let Some(domain_inv_span) = validate_domain(parsed.domain_min, parsed.domain_max) else {
            self.clear_loaded();
            self.last_failed_file_id = Some(slot.file_id.clone());
            return PrepareOutcome {
                active: false,
                toast: None,
            };
        };

        // SAFETY: Caller guarantees `renderer` is live on this thread.
        let built = unsafe { self.build_or_update_pass(renderer, backend, &parsed) };
        match built {
            Ok(pass) => {
                self.last_failed_file_id = None;
                self.loaded = Some(LoadedLut {
                    file_id: slot.file_id.clone(),
                    label: slot.label.clone(),
                    kind,
                    domain_min: parsed.domain_min,
                    domain_inv_span,
                    lut_size: parsed.size as f32,
                    pass,
                });
                PrepareOutcome {
                    active: self.session_enabled,
                    toast: None,
                }
            }
            Err(err) => {
                eprintln!(
                    "nightjar: failed to initialize 3D LUT GPU pass for '{}': {err}",
                    slot.label
                );
                self.clear_loaded();
                self.last_failed_file_id = Some(slot.file_id.clone());
                let toast = if self.missing_asset_notified.as_deref() != Some(slot.file_id.as_str())
                {
                    self.missing_asset_notified = Some(slot.file_id.clone());
                    Some(
                        tr("3D LUT color calibration could not be initialized on this GPU.")
                            .to_owned(),
                    )
                } else {
                    None
                };
                PrepareOutcome {
                    active: false,
                    toast,
                }
            }
        }
    }

    unsafe fn build_or_update_pass(
        &mut self,
        renderer: *mut SDL_Renderer,
        backend: Backend,
        parsed: &ParsedLut,
    ) -> Result<GpuPass, String> {
        match backend {
            Backend::SdlGpu => {
                self.clear_loaded();
                // SAFETY: Caller guarantees `renderer` is a live SDL GPU renderer on this thread.
                unsafe { SdlGpuLut::new(renderer, parsed).map(GpuPass::SdlGpu) }
            }
            Backend::D3d11 => {
                #[cfg(windows)]
                {
                    let raw_device = crate::sdl::renderer_pointer(
                        renderer,
                        SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
                    );
                    if let Some(loaded) = self.loaded.take()
                        && let GpuPass::D3d11(mut d3d) = loaded.pass
                        && d3d.matches_device(raw_device)
                    {
                        d3d.upload(parsed)?;
                        return Ok(GpuPass::D3d11(d3d));
                    }
                    self.clear_pool();
                    // SAFETY: Caller guarantees `renderer` is a live D3D11 renderer on this thread.
                    unsafe { super::d3d11::LutPass::new(raw_device, parsed).map(GpuPass::D3d11) }
                }
                #[cfg(not(windows))]
                {
                    let _ = (renderer, parsed);
                    Err("Direct3D 11 is only available on Windows".to_owned())
                }
            }
        }
    }

    /// Draws `src_texture` onto the current render target (the back buffer) through the active 3D
    /// LUT pass, materializing planar/YUV or tone-map-needed sources into a pooled RGB target
    /// first. Unconditionally restores `SDL_SetGPURenderState(renderer, NULL)` and the previous
    /// render target on every return/error path.
    ///
    /// Returns `false` if the LUT pass could not draw (caller should fall back to normal unshaded
    /// drawing so playback is never broken).
    ///
    /// # Safety
    /// `renderer` and `src_texture` must be live on the presenting thread.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_video(
        &mut self,
        renderer: *mut SDL_Renderer,
        src_texture: *mut SDL_Texture,
        source_rect: Option<&SDL_FRect>,
        dst: &SDL_FRect,
        flip_180: bool,
        warp: &WarpDraw,
        warp_mesh: &mut Mesh,
        ten_bit_source: bool,
        #[cfg(windows)] direct_materialize: Option<
            &mut dyn FnMut(*mut SDL_Texture, bool, f32) -> bool,
        >,
    ) -> bool {
        if !self.session_enabled || renderer.is_null() || src_texture.is_null() {
            return false;
        }
        let Some(loaded) = self.loaded.as_ref() else {
            return false;
        };
        let backend = match loaded.pass {
            GpuPass::SdlGpu(_) => Backend::SdlGpu,
            #[cfg(windows)]
            GpuPass::D3d11(_) => Backend::D3d11,
        };
        let kind = loaded.kind;
        let domain_min = loaded.domain_min;
        let domain_inv_span = loaded.domain_inv_span;
        let lut_size = loaded.lut_size;

        // Inspect source texture and renderer properties.
        // SAFETY: Caller guarantees `renderer` and `src_texture` are live on this thread.
        #[cfg_attr(not(windows), allow(unused_variables))]
        let (
            src_format,
            src_colorspace,
            src_sdr_white_point,
            src_hdr_headroom,
            tex_w,
            tex_h,
            output_linear,
            output_sdr_white,
            output_hdr_headroom,
            render_color_scale,
            white_nits,
        ) = unsafe {
            let tex_props = SDL_GetTextureProperties(src_texture);
            let src_format = (*src_texture).format;
            let src_colorspace = SDL_Colorspace(SDL_GetNumberProperty(
                tex_props,
                SDL_PROP_TEXTURE_COLORSPACE_NUMBER,
                i64::from(SDL_COLORSPACE_UNKNOWN.0),
            ) as u32);
            let src_sdr_white_point =
                SDL_GetFloatProperty(tex_props, SDL_PROP_TEXTURE_SDR_WHITE_POINT_FLOAT, 0.0);
            let src_hdr_headroom =
                SDL_GetFloatProperty(tex_props, SDL_PROP_TEXTURE_HDR_HEADROOM_FLOAT, 1.0);
            let mut tex_w = 0.0f32;
            let mut tex_h = 0.0f32;
            SDL_GetTextureSize(src_texture, &mut tex_w, &mut tex_h);

            let ren_props = SDL_GetRendererProperties(renderer);
            let out_cs = SDL_Colorspace(SDL_GetNumberProperty(
                ren_props,
                SDL_PROP_RENDERER_OUTPUT_COLORSPACE_NUMBER,
                i64::from(SDL_COLORSPACE_SRGB.0),
            ) as u32);
            let output_linear = out_cs == SDL_COLORSPACE_SRGB_LINEAR;
            let output_sdr_white =
                SDL_GetFloatProperty(ren_props, SDL_PROP_RENDERER_SDR_WHITE_POINT_FLOAT, 1.0);
            let output_hdr_headroom =
                SDL_GetFloatProperty(ren_props, SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT, 1.0);
            let mut color_scale = 1.0f32;
            SDL_GetRenderColorScale(renderer, &mut color_scale);
            let white_nits = 80.0 * hdr_white_level(renderer);
            (
                src_format,
                src_colorspace,
                src_sdr_white_point,
                src_hdr_headroom,
                tex_w,
                tex_h,
                output_linear,
                output_sdr_white,
                output_hdr_headroom,
                color_scale,
                white_nits,
            )
        };

        #[cfg(windows)]
        let has_direct_materialize = direct_materialize.is_some();
        #[cfg(not(windows))]
        let has_direct_materialize = false;

        let has_warp = !warp.is_identity();
        let plan = plan_lut_pass(&LutPlanInput {
            backend,
            kind,
            src_format,
            src_colorspace,
            src_hdr_headroom,
            output_linear,
            output_sdr_white,
            output_hdr_headroom,
            render_color_scale,
            white_nits,
            ten_bit_source,
            has_warp,
            direct_materialize: has_direct_materialize,
        });

        let (crop_w, crop_h) = match source_rect {
            Some(r) => (r.w.round() as i32, r.h.round() as i32),
            None => (tex_w.round() as i32, tex_h.round() as i32),
        };
        if crop_w <= 0 || crop_h <= 0 {
            return false;
        }

        // A materialization or D3D11 LUT pass reads at native resolution. Only a
        // direct SDL draw samples the padded texture at the final destination size.
        let native_crop = source_rect.map(|r| SDL_FRect {
            w: crop_w as f32,
            h: crop_h as f32,
            ..*r
        });
        match backend {
            Backend::SdlGpu => {
                let (draw_tex, draw_crop): (*mut SDL_Texture, Option<&SDL_FRect>) =
                    if let Some(mat_kind) = plan.materialize {
                        // SAFETY: `renderer` and `src_texture` are live on this thread.
                        let Some(inter) = (unsafe {
                            self.materialize_into_pool(
                                renderer,
                                src_texture,
                                native_crop.as_ref(),
                                crop_w,
                                crop_h,
                                mat_kind,
                                None,
                                plan.materialize_headroom,
                                (&WarpDraw::default(), warp_mesh),
                            )
                        }) else {
                            self.note_draw_failure("SDL_GPU LUT materialization failed");
                            return false;
                        };
                        (inter, None)
                    } else {
                        (src_texture, source_rect)
                    };

                let uniforms = LutUniforms {
                    domain_min,
                    lut_size,
                    domain_inv_span,
                    input_unit_nits: plan.input_unit_nits,
                    output_unit_nits: plan.output_unit_nits,
                    src_mode: plan.src_mode as u32,
                    dst_mode: plan.dst_mode as u32,
                    flags: 0,
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                };

                let Some(LoadedLut {
                    pass: GpuPass::SdlGpu(gpu),
                    ..
                }) = self.loaded.as_mut()
                else {
                    return false;
                };

                // SAFETY: `renderer`, `draw_tex`, and `gpu.state` are live on this thread.
                // Unconditionally clear `SDL_SetGPURenderState(renderer, NULL)` on every path!
                let drawn = unsafe {
                    if !gpu.set_uniforms(uniforms) || !SDL_SetGPURenderState(renderer, gpu.state) {
                        SDL_SetGPURenderState(renderer, ptr::null_mut());
                        false
                    } else {
                        let ok = if flip_180 {
                            frame_warp::render_flipped(
                                renderer, draw_tex, draw_crop, dst, warp_mesh,
                            )
                        } else {
                            frame_warp::render_texture(
                                renderer, draw_tex, draw_crop, dst, warp, warp_mesh,
                            )
                        };
                        SDL_SetGPURenderState(renderer, ptr::null_mut());
                        ok
                    }
                };
                if !drawn {
                    self.note_draw_failure("SDL_GPU LUT render failed");
                }
                drawn
            }
            Backend::D3d11 => {
                #[cfg(windows)]
                {
                    let Some(out_kind) = plan.d3d11_output else {
                        return false;
                    };
                    let (lut_src, lut_crop, src_w, src_h): (
                        *mut SDL_Texture,
                        Option<&SDL_FRect>,
                        f32,
                        f32,
                    ) = if let Some(mat_kind) = plan.materialize {
                        if let Some(materialize_cb) = direct_materialize {
                            // SAFETY: `renderer` is live on this thread; `materialize_cb` renders
                            // decoded or AMF-enhanced NV12/P010 via `Direct::draw_warped` with
                            // accurate 10-bit SDR decoding, HDR10+/measured-peak tone-mapping, and Warp.
                            let Some(inter) = (unsafe {
                                self.ensure_pool_src(
                                    renderer,
                                    crop_w,
                                    crop_h,
                                    mat_kind,
                                    None,
                                    plan.materialize_headroom,
                                )
                            }) else {
                                self.note_draw_failure("D3D11 LUT intermediate allocation failed");
                                return false;
                            };
                            let target_linear = mat_kind == IntermediateKind::Rgba64FloatLinear;
                            let target_headroom = if kind == LutKind::Hdr {
                                output_hdr_headroom
                            } else {
                                1.0
                            };
                            if !materialize_cb(inter, target_linear, target_headroom) {
                                self.note_draw_failure("D3D11 direct materialization failed");
                                return false;
                            }
                            (inter, None, crop_w as f32, crop_h as f32)
                        } else {
                            // SAFETY: `renderer` and `src_texture` are live on this thread.
                            let Some(inter) = (unsafe {
                                self.materialize_into_pool(
                                    renderer,
                                    src_texture,
                                    native_crop.as_ref(),
                                    crop_w,
                                    crop_h,
                                    mat_kind,
                                    None,
                                    plan.materialize_headroom,
                                    (warp, warp_mesh),
                                )
                            }) else {
                                self.note_draw_failure("D3D11 SDL materialization failed");
                                return false;
                            };
                            (inter, None, crop_w as f32, crop_h as f32)
                        }
                    } else {
                        (src_texture, native_crop.as_ref(), tex_w, tex_h)
                    };

                    let out_wp = match out_kind {
                        IntermediateKind::Abgr2101010Hdr10 => {
                            (src_sdr_white_point > 0.0).then_some(src_sdr_white_point)
                        }
                        _ => None,
                    };
                    let out_hr = match out_kind {
                        IntermediateKind::Abgr2101010Hdr10 => Some(src_hdr_headroom),
                        IntermediateKind::Rgba64FloatLinear => Some(if kind == LutKind::Hdr {
                            output_hdr_headroom
                        } else {
                            1.0
                        }),
                        _ => Some(1.0),
                    };

                    // SAFETY: `renderer` is live on this thread.
                    let Some(out_tex) = (unsafe {
                        self.ensure_pool_dst(renderer, crop_w, crop_h, out_kind, out_wp, out_hr)
                    }) else {
                        self.note_draw_failure("D3D11 LUT output allocation failed");
                        return false;
                    };

                    let uniforms = LutUniforms {
                        domain_min,
                        lut_size,
                        domain_inv_span,
                        input_unit_nits: plan.input_unit_nits,
                        output_unit_nits: plan.output_unit_nits,
                        src_mode: plan.src_mode as u32,
                        dst_mode: plan.dst_mode as u32,
                        flags: 0,
                        uv_rect: uv_rect_for_crop(src_w, src_h, lut_crop),
                    };

                    // SAFETY: Flush SDL's command queue so `lut_src` is ready before running our
                    // deferred D3D11 command list, then present `out_tex` through SDL.
                    unsafe {
                        if !SDL_FlushRenderer(renderer) {
                            self.note_draw_failure(&format!(
                                "D3D11 LUT SDL_FlushRenderer failed: {}",
                                crate::sdl::error()
                            ));
                            return false;
                        }
                        let raw_src = SDL_GetPointerProperty(
                            SDL_GetTextureProperties(lut_src),
                            SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                            ptr::null_mut(),
                        );
                        let raw_dst = SDL_GetPointerProperty(
                            SDL_GetTextureProperties(out_tex),
                            SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                            ptr::null_mut(),
                        );
                        let Some(LoadedLut {
                            pass: GpuPass::D3d11(d3d),
                            ..
                        }) = self.loaded.as_mut()
                        else {
                            return false;
                        };
                        if let Err(err) = d3d.draw(raw_src, raw_dst, &uniforms) {
                            self.note_draw_failure(&err);
                            return false;
                        }
                        let presented = if flip_180 {
                            SDL_RenderTextureRotated(
                                renderer,
                                out_tex,
                                ptr::null(),
                                dst,
                                180.0,
                                ptr::null(),
                                SDL_FLIP_NONE,
                            )
                        } else {
                            SDL_RenderTexture(renderer, out_tex, ptr::null(), dst)
                        };
                        if !presented {
                            self.note_draw_failure("D3D11 LUT present failed");
                        }
                        presented
                    }
                }
                #[cfg(not(windows))]
                {
                    let _ = (crop_w, crop_h, plan, domain_min, domain_inv_span, lut_size);
                    false
                }
            }
        }
    }

    /// The picture the last `draw_video` finished, drawn once more at `dst`. False where the pass
    /// keeps no finished picture (SDL's GPU renderer applies the table while it draws).
    ///
    /// # Safety
    /// `renderer` is the live renderer `draw_video` just drew with, on the same thread.
    #[cfg(windows)]
    pub unsafe fn draw_finished(
        &self,
        renderer: *mut SDL_Renderer,
        dst: &SDL_FRect,
        flip_180: bool,
    ) -> bool {
        let (
            Some(LoadedLut {
                pass: GpuPass::D3d11(_),
                ..
            }),
            Some(finished),
        ) = (self.loaded.as_ref(), self.pool_dst.as_ref())
        else {
            return false;
        };
        // SAFETY: the pool's texture is live on this renderer.
        unsafe {
            if flip_180 {
                SDL_RenderTextureRotated(
                    renderer,
                    finished.texture,
                    ptr::null(),
                    dst,
                    180.0,
                    ptr::null(),
                    SDL_FLIP_NONE,
                )
            } else {
                SDL_RenderTexture(renderer, finished.texture, ptr::null(), dst)
            }
        }
    }

    fn effective_pool_kind(&self, kind: IntermediateKind) -> IntermediateKind {
        if kind == IntermediateKind::Abgr2101010Srgb && self.abgr2101010_srgb_unsupported {
            IntermediateKind::Rgba32Srgb
        } else {
            kind
        }
    }

    unsafe fn ensure_pool_src(
        &mut self,
        renderer: *mut SDL_Renderer,
        width: i32,
        height: i32,
        kind: IntermediateKind,
        white_point: Option<f32>,
        headroom: Option<f32>,
    ) -> Option<*mut SDL_Texture> {
        let mut actual_kind = self.effective_pool_kind(kind);
        let reuse = self
            .pool_src
            .as_ref()
            .is_some_and(|p| p.matches(width, height, actual_kind, white_point, headroom));
        if !reuse {
            self.clear_d3d11_views();
            self.pool_src = None;
            // SAFETY: Caller guarantees `renderer` is live on this thread.
            let mut created = unsafe {
                PooledTexture::create(renderer, width, height, actual_kind, white_point, headroom)
            };
            // Graceful fallback to RGBA32 if 10-bit ABGR2101010 render targets are unsupported;
            // cache the fallback per renderer so we never retry and thrash views every frame.
            if created.is_none() && actual_kind == IntermediateKind::Abgr2101010Srgb {
                if !self.abgr2101010_srgb_unsupported {
                    self.abgr2101010_srgb_unsupported = true;
                    eprintln!(
                        "nightjar: 10-bit SDR 3D LUT render target unsupported on this GPU; using 8-bit RGBA32 intermediate"
                    );
                }
                actual_kind = IntermediateKind::Rgba32Srgb;
                created = unsafe {
                    PooledTexture::create(renderer, width, height, actual_kind, None, Some(1.0))
                };
            }
            self.pool_src = created;
        }
        self.pool_src.as_ref().map(|p| p.texture)
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn materialize_into_pool(
        &mut self,
        renderer: *mut SDL_Renderer,
        src_texture: *mut SDL_Texture,
        source_rect: Option<&SDL_FRect>,
        width: i32,
        height: i32,
        kind: IntermediateKind,
        white_point: Option<f32>,
        headroom: Option<f32>,
        warp: (&WarpDraw, &mut Mesh),
    ) -> Option<*mut SDL_Texture> {
        // SAFETY: Caller guarantees `renderer` is live on this thread.
        let target =
            unsafe { self.ensure_pool_src(renderer, width, height, kind, white_point, headroom) }?;

        // SAFETY: Save and unconditionally restore render target (even if initial bind fails) and
        // GPU render state so SDL never leaves video, cursor, or overlays targeting the intermediate.
        let (drawn, restored) = unsafe {
            let previous = SDL_GetRenderTarget(renderer);
            SDL_SetGPURenderState(renderer, ptr::null_mut());
            let drawn = if crate::sdl::set_render_target(renderer, target) {
                let (warp_draw, mesh) = warp;
                if !warp_draw.is_identity() {
                    SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255);
                    SDL_RenderClear(renderer);
                }
                let full = SDL_FRect {
                    x: 0.0,
                    y: 0.0,
                    w: width as f32,
                    h: height as f32,
                };
                frame_warp::render_texture(
                    renderer,
                    src_texture,
                    source_rect,
                    &full,
                    warp_draw,
                    mesh,
                )
            } else {
                false
            };
            let restored = crate::sdl::set_render_target(renderer, previous);
            (drawn, restored)
        };
        if !restored {
            self.note_draw_failure("failed to restore SDL render target after LUT materialization");
            return None;
        }
        drawn.then_some(target)
    }

    #[cfg(windows)]
    unsafe fn ensure_pool_dst(
        &mut self,
        renderer: *mut SDL_Renderer,
        width: i32,
        height: i32,
        kind: IntermediateKind,
        white_point: Option<f32>,
        headroom: Option<f32>,
    ) -> Option<*mut SDL_Texture> {
        let mut actual_kind = self.effective_pool_kind(kind);
        let reuse = self
            .pool_dst
            .as_ref()
            .is_some_and(|p| p.matches(width, height, actual_kind, white_point, headroom));
        if !reuse {
            self.clear_d3d11_views();
            self.pool_dst = None;
            // SAFETY: Caller guarantees `renderer` is live on this thread.
            let mut created = unsafe {
                PooledTexture::create(renderer, width, height, actual_kind, white_point, headroom)
            };
            if created.is_none() && actual_kind == IntermediateKind::Abgr2101010Srgb {
                if !self.abgr2101010_srgb_unsupported {
                    self.abgr2101010_srgb_unsupported = true;
                    eprintln!(
                        "nightjar: 10-bit SDR 3D LUT render target unsupported on this GPU; using 8-bit RGBA32 intermediate"
                    );
                }
                actual_kind = IntermediateKind::Rgba32Srgb;
                created = unsafe {
                    PooledTexture::create(renderer, width, height, actual_kind, None, Some(1.0))
                };
            }
            self.pool_dst = created;
        }
        self.pool_dst.as_ref().map(|p| p.texture)
    }

    fn clear_d3d11_views(&mut self) {
        #[cfg(windows)]
        if let Some(LoadedLut {
            pass: GpuPass::D3d11(d3d),
            ..
        }) = self.loaded.as_mut()
        {
            d3d.clear_views();
        }
    }

    fn clear_pool(&mut self) {
        self.clear_d3d11_views();
        self.pool_src = None;
        self.pool_dst = None;
    }

    fn clear_loaded(&mut self) {
        self.clear_pool();
        self.loaded = None;
    }

    /// Releases all GPU/D3D11 textures, render states, and pooled intermediates before renderer
    /// teardown.
    pub fn destroy(&mut self) {
        self.clear_loaded();
    }
}

impl Drop for StreamLut {
    fn drop(&mut self) {
        self.destroy();
    }
}

fn pass_matches_renderer(pass: &GpuPass, renderer: *mut SDL_Renderer) -> bool {
    match pass {
        GpuPass::SdlGpu(gpu) => gpu.matches(renderer),
        #[cfg(windows)]
        GpuPass::D3d11(d3d) => {
            let raw_device =
                crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_D3D11_DEVICE_POINTER);
            d3d.matches_device(raw_device)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::color_lut::LutSlot;

    /// The picture was drawn into the pass's texture at the colour scale, and from there once more.
    #[cfg(windows)]
    #[test]
    fn a_calibrated_picture_has_the_white_of_the_screen_the_window_is_on_now() {
        let mut cube = String::from("LUT_3D_SIZE 2\n");
        for i in 0..8 {
            cube += &format!("{} {} {}\n", i & 1, (i >> 1) & 1, i >> 2);
        }
        let same = nightjar_policy::color_lut::parse_cube_bytes(cube.as_bytes()).unwrap();
        let (moved, made) = crate::sdl::tests::on_a_darker_screen(|renderer| unsafe {
            // SAFETY: a live renderer; the texture and the pass go before it.
            let mut lut = StreamLut::new(
                ColorLutStore::default(),
                PathBuf::new(),
                String::new(),
                String::new(),
            );
            let pass = lut
                .build_or_update_pass(renderer, Backend::D3d11, &same)
                .unwrap();
            lut.loaded = Some(LoadedLut {
                file_id: String::new(),
                label: String::new(),
                kind: LutKind::Sdr,
                domain_min: same.domain_min,
                domain_inv_span: same.domain_inv_span(),
                lut_size: same.size as f32,
                pass,
            });
            let picture = crate::sdl::tests::grey_yuv(renderer);
            let whole = SDL_FRect {
                x: 0.0,
                y: 0.0,
                w: 64.0,
                h: 64.0,
            };
            assert!(lut.draw_video(
                renderer,
                picture,
                None,
                &whole,
                false,
                &WarpDraw::default(),
                &mut Mesh::default(),
                false,
                None
            ));
            assert!(lut.pool_src.is_some(), "through a texture");
            let shown = crate::sdl::tests::middle(renderer);
            lut.destroy();
            SDL_DestroyTexture(picture);
            shown
        });
        assert!((made - 0.54).abs() < 0.05, "{made}");
        assert!((moved - made).abs() < 0.01, "{moved} for {made}");
    }

    #[test]
    fn lut_uniforms_match_64_byte_shader_cbuffer_layout() {
        assert_eq!(std::mem::size_of::<LutUniforms>(), 64);
        assert_eq!(std::mem::align_of::<LutUniforms>(), 4);
        assert_eq!(std::mem::offset_of!(LutUniforms, domain_min), 0);
        assert_eq!(std::mem::offset_of!(LutUniforms, lut_size), 12);
        assert_eq!(std::mem::offset_of!(LutUniforms, domain_inv_span), 16);
        assert_eq!(std::mem::offset_of!(LutUniforms, input_unit_nits), 28);
        assert_eq!(std::mem::offset_of!(LutUniforms, output_unit_nits), 32);
        assert_eq!(std::mem::offset_of!(LutUniforms, src_mode), 36);
        assert_eq!(std::mem::offset_of!(LutUniforms, dst_mode), 40);
        assert_eq!(std::mem::offset_of!(LutUniforms, flags), 44);
        assert_eq!(std::mem::offset_of!(LutUniforms, uv_rect), 48);
    }

    #[test]
    fn abgr2101010_sdr_intermediate_explicitly_sets_srgb_colorspace() {
        let spec = texture_spec(IntermediateKind::Abgr2101010Srgb, None, Some(1.0));
        assert_eq!(spec.format.0, SDL_PIXELFORMAT_ABGR2101010.0);
        assert_eq!(
            spec.colorspace.0, SDL_COLORSPACE_SRGB.0,
            "10-bit SDR ABGR2101010 must explicitly tag SDL_COLORSPACE_SRGB (never HDR10 default)"
        );

        let hdr_spec = texture_spec(IntermediateKind::Abgr2101010Hdr10, Some(203.0), Some(4.0));
        assert_eq!(hdr_spec.format.0, SDL_PIXELFORMAT_ABGR2101010.0);
        assert_eq!(hdr_spec.colorspace.0, SDL_COLORSPACE_HDR10.0);
        assert_eq!(hdr_spec.sdr_white_point, Some(203.0));
        assert_eq!(hdr_spec.hdr_headroom, Some(4.0));

        let lin_spec = texture_spec(IntermediateKind::Rgba64FloatLinear, None, Some(5.0));
        assert_eq!(lin_spec.format.0, SDL_PIXELFORMAT_RGBA64_FLOAT.0);
        assert_eq!(lin_spec.colorspace.0, SDL_COLORSPACE_SRGB_LINEAR.0);
        assert_eq!(lin_spec.sdr_white_point, Some(1.0));
        assert_eq!(lin_spec.hdr_headroom, Some(5.0));
    }

    #[test]
    fn plan_sdl_gpu_scrgb_and_macos_edr_unit_nits() {
        // Linux / Windows scRGB HDR10 (203-nit SDR white -> output_sdr_white = 203/80 = 2.5375).
        let scrgb_p010 = plan_lut_pass(&LutPlanInput {
            backend: Backend::SdlGpu,
            kind: LutKind::Hdr,
            src_format: SDL_PIXELFORMAT_P010,
            src_colorspace: SDL_COLORSPACE_BT2020_LIMITED,
            src_hdr_headroom: 4.926,
            output_linear: true,
            output_sdr_white: 203.0 / 80.0,
            output_hdr_headroom: 5.0,
            render_color_scale: 1.0,
            white_nits: 203.0,
            ten_bit_source: true,
            has_warp: false,
            direct_materialize: false,
        });
        assert_eq!(
            scrgb_p010.materialize,
            Some(IntermediateKind::Rgba64FloatLinear)
        );
        assert_eq!(scrgb_p010.src_mode, ColorMode::Lin709);
        assert_eq!(scrgb_p010.dst_mode, ColorMode::Lin709);
        assert!((scrgb_p010.input_unit_nits - 203.0).abs() < 1e-3);
        assert!((scrgb_p010.output_unit_nits - 80.0).abs() < 1e-3);

        // macOS EDR HDR10 (output_sdr_white = 1.0, white_nits = 203.0 -> output_unit_nits = 203.0).
        let edr_p010 = plan_lut_pass(&LutPlanInput {
            backend: Backend::SdlGpu,
            kind: LutKind::Hdr,
            src_format: SDL_PIXELFORMAT_P010,
            src_colorspace: SDL_COLORSPACE_BT2020_LIMITED,
            src_hdr_headroom: 4.926,
            output_linear: true,
            output_sdr_white: 1.0,
            output_hdr_headroom: 5.0,
            render_color_scale: 1.0,
            white_nits: 203.0,
            ten_bit_source: true,
            has_warp: false,
            direct_materialize: false,
        });
        assert_eq!(
            edr_p010.materialize,
            Some(IntermediateKind::Rgba64FloatLinear)
        );
        assert!((edr_p010.input_unit_nits - 203.0).abs() < 1e-3);
        assert!((edr_p010.output_unit_nits - 203.0).abs() < 1e-3);

        // Already-materialized RGBA64_FLOAT without tone-mapping skips extra copy.
        let direct_float = plan_lut_pass(&LutPlanInput {
            backend: Backend::SdlGpu,
            kind: LutKind::Hdr,
            src_format: SDL_PIXELFORMAT_RGBA64_FLOAT,
            src_colorspace: SDL_COLORSPACE_SRGB_LINEAR,
            src_hdr_headroom: 3.0,
            output_linear: true,
            output_sdr_white: 1.0,
            output_hdr_headroom: 5.0,
            render_color_scale: 1.0,
            white_nits: 80.0,
            ten_bit_source: true,
            has_warp: false,
            direct_materialize: false,
        });
        assert_eq!(direct_float.materialize, None);
        assert_eq!(direct_float.src_mode, ColorMode::Lin709);
        assert_eq!(direct_float.dst_mode, ColorMode::Lin709);
        assert!((direct_float.input_unit_nits - 80.0).abs() < 1e-3);
        assert!((direct_float.output_unit_nits - 80.0).abs() < 1e-3);

        // RGBA64_FLOAT needing tone-map (stream 1000 nits > display 400 nits) materializes first
        // so SDL runs Chrome tone-mapping BEFORE the LUT!
        let tonemapped_float = plan_lut_pass(&LutPlanInput {
            src_hdr_headroom: 10.0,
            output_hdr_headroom: 4.0,
            ..LutPlanInput {
                backend: Backend::SdlGpu,
                kind: LutKind::Hdr,
                src_format: SDL_PIXELFORMAT_RGBA64_FLOAT,
                src_colorspace: SDL_COLORSPACE_SRGB_LINEAR,
                src_hdr_headroom: 10.0,
                output_linear: true,
                output_sdr_white: 1.0,
                output_hdr_headroom: 4.0,
                render_color_scale: 1.0,
                white_nits: 80.0,
                ten_bit_source: true,
                has_warp: false,
                direct_materialize: false,
            }
        });
        assert_eq!(
            tonemapped_float.materialize,
            Some(IntermediateKind::Rgba64FloatLinear)
        );
        assert_eq!(tonemapped_float.materialize_headroom, Some(4.0));
    }

    #[test]
    fn plan_sdr_materialization_avoids_rgba32_on_linear_renderer_and_uses_abgr2101010_for_10bit_sdr()
     {
        // 8-bit SDR NV12 on sRGB renderer -> RGBA32 SRGB intermediate.
        let sdr8 = plan_lut_pass(&LutPlanInput {
            backend: Backend::SdlGpu,
            kind: LutKind::Sdr,
            src_format: SDL_PIXELFORMAT_NV12,
            src_colorspace: SDL_COLORSPACE_BT709_LIMITED,
            src_hdr_headroom: 1.0,
            output_linear: false,
            output_sdr_white: 1.0,
            output_hdr_headroom: 1.0,
            render_color_scale: 1.0,
            white_nits: 80.0,
            ten_bit_source: false,
            has_warp: false,
            direct_materialize: false,
        });
        assert_eq!(sdr8.materialize, Some(IntermediateKind::Rgba32Srgb));
        assert_eq!(sdr8.src_mode, ColorMode::EncSdr);
        assert_eq!(sdr8.dst_mode, ColorMode::EncSdr);

        // 10-bit SDR P010 on sRGB renderer -> ABGR2101010 explicitly tagged SRGB!
        let sdr10 = plan_lut_pass(&LutPlanInput {
            backend: Backend::SdlGpu,
            kind: LutKind::Sdr,
            src_format: SDL_PIXELFORMAT_P010,
            src_colorspace: SDL_COLORSPACE_BT709_LIMITED,
            src_hdr_headroom: 1.0,
            output_linear: false,
            output_sdr_white: 1.0,
            output_hdr_headroom: 1.0,
            render_color_scale: 1.0,
            white_nits: 80.0,
            ten_bit_source: true,
            has_warp: false,
            direct_materialize: false,
        });
        assert_eq!(sdr10.materialize, Some(IntermediateKind::Abgr2101010Srgb));
        assert_eq!(sdr10.src_mode, ColorMode::EncSdr);
        assert_eq!(sdr10.dst_mode, ColorMode::EncSdr);

        // SDR NV12 on linear HDR desktop -> RGBA64_FLOAT linear (never RGBA32 UNORM_SRGB!)
        let sdr_on_hdr = plan_lut_pass(&LutPlanInput {
            backend: Backend::SdlGpu,
            kind: LutKind::Sdr,
            src_format: SDL_PIXELFORMAT_NV12,
            src_colorspace: SDL_COLORSPACE_BT709_LIMITED,
            src_hdr_headroom: 1.0,
            output_linear: true,
            output_sdr_white: 203.0 / 80.0,
            output_hdr_headroom: 4.0,
            render_color_scale: 1.0,
            white_nits: 203.0,
            ten_bit_source: false,
            has_warp: false,
            direct_materialize: false,
        });
        assert_eq!(
            sdr_on_hdr.materialize,
            Some(IntermediateKind::Rgba64FloatLinear)
        );
        assert_eq!(sdr_on_hdr.src_mode, ColorMode::LinSrgb);
        assert_eq!(sdr_on_hdr.dst_mode, ColorMode::LinSrgb);
        // Scale ratio input_unit_nits / output_unit_nits == output_sdr_white (2.5375).
        assert!(
            ((sdr_on_hdr.input_unit_nits / sdr_on_hdr.output_unit_nits) - (203.0 / 80.0)).abs()
                < 1e-4
        );

        // Existing RGBA32 texture on linear SDL_GPU renderer is hardware-decoded to LinSrgb on sample.
        let rgba32_on_linear = plan_lut_pass(&LutPlanInput {
            backend: Backend::SdlGpu,
            kind: LutKind::Sdr,
            src_format: SDL_PIXELFORMAT_RGBA32,
            src_colorspace: SDL_COLORSPACE_SRGB,
            src_hdr_headroom: 1.0,
            output_linear: true,
            output_sdr_white: 2.5375,
            output_hdr_headroom: 4.0,
            render_color_scale: 1.0,
            white_nits: 203.0,
            ten_bit_source: false,
            has_warp: false,
            direct_materialize: false,
        });
        assert_eq!(rgba32_on_linear.materialize, None);
        assert_eq!(rgba32_on_linear.src_mode, ColorMode::LinSrgb);
        assert_eq!(rgba32_on_linear.dst_mode, ColorMode::LinSrgb);
    }

    #[test]
    fn plan_d3d11_enhanced_pq_runs_direct_pq_to_pq_and_tonemapped_pq_materializes_linear() {
        // Direct ABGR2101010 HDR10 without tone-mapping or Frame Warp runs PQ -> PQ directly.
        let pq_direct = plan_lut_pass(&LutPlanInput {
            backend: Backend::D3d11,
            kind: LutKind::Hdr,
            src_format: SDL_PIXELFORMAT_ABGR2101010,
            src_colorspace: SDL_COLORSPACE_HDR10,
            src_hdr_headroom: 4.0,
            output_linear: true,
            output_sdr_white: 2.5375,
            output_hdr_headroom: 5.0,
            render_color_scale: 1.0,
            white_nits: 203.0,
            ten_bit_source: true,
            has_warp: false,
            direct_materialize: false,
        });
        assert_eq!(pq_direct.materialize, None);
        assert_eq!(
            pq_direct.d3d11_output,
            Some(IntermediateKind::Abgr2101010Hdr10)
        );
        assert_eq!(pq_direct.src_mode, ColorMode::Pq2020);
        assert_eq!(pq_direct.dst_mode, ColorMode::Pq2020);

        // Enhanced ABGR2101010 HDR10 needing tone-mapping materializes into RGBA64_FLOAT first!
        let pq_tonemap = plan_lut_pass(&LutPlanInput {
            backend: Backend::D3d11,
            kind: LutKind::Hdr,
            src_format: SDL_PIXELFORMAT_ABGR2101010,
            src_colorspace: SDL_COLORSPACE_HDR10,
            src_hdr_headroom: 10.0,
            output_linear: true,
            output_sdr_white: 2.5375,
            output_hdr_headroom: 4.0,
            render_color_scale: 1.0,
            white_nits: 203.0,
            ten_bit_source: true,
            has_warp: false,
            direct_materialize: false,
        });
        assert_eq!(
            pq_tonemap.materialize,
            Some(IntermediateKind::Rgba64FloatLinear)
        );
        assert_eq!(
            pq_tonemap.d3d11_output,
            Some(IntermediateKind::Rgba64FloatLinear)
        );
        assert_eq!(pq_tonemap.src_mode, ColorMode::Lin709);
        assert_eq!(pq_tonemap.dst_mode, ColorMode::Lin709);
        assert!((pq_tonemap.input_unit_nits - pq_tonemap.output_unit_nits).abs() < 1e-4);
    }

    #[test]
    fn renderer_capability_gating_and_crop_uv_math() {
        assert!(can_apply_lut_on_renderer_for("gpu", false));
        assert!(can_apply_lut_on_renderer_for("gpu", true));
        assert!(can_apply_lut_on_renderer_for("direct3d11", true));
        assert!(!can_apply_lut_on_renderer_for("direct3d11", false));
        assert!(!can_apply_lut_on_renderer_for("opengl", false));
        assert!(!can_apply_lut_on_renderer_for("metal", false));

        assert!(gates_direct_paths(true));
        assert!(!gates_direct_paths(false));

        assert_eq!(uv_rect_for_crop(1920.0, 1088.0, None), [0.0, 0.0, 1.0, 1.0]);
        let crop = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        };
        let uv = uv_rect_for_crop(1920.0, 1088.0, Some(&crop));
        assert_eq!(uv[0], 0.0);
        assert_eq!(uv[1], 0.0);
        assert!((uv[2] - 1.0).abs() < 1e-6);
        assert!((uv[3] - (1080.0 / 1088.0)).abs() < 1e-6);
    }

    #[test]
    fn display_has_enabled_lut_respects_enabled_flag_and_foldable_fallback() {
        let mut store = ColorLutStore::default();
        assert!(!display_has_enabled_lut(&store, "monitor-a"));

        let slot = LutSlot::new("0123456789abcdef0123456789abcdef", "Cal", 33, false).unwrap();
        store.set_slot("monitor-a", "Monitor A", LutKind::Sdr, slot);
        assert!(!display_has_enabled_lut(&store, "monitor-a"));

        store.set_enabled("monitor-a", LutKind::Sdr, true);
        assert!(display_has_enabled_lut(&store, "monitor-a"));
        assert!(!display_has_enabled_lut(&store, "monitor-b"));
    }

    #[test]
    fn effective_lut_domain_respects_debounce_rtx_hdr_and_hdr_to_sdr_fallback() {
        // SDR on HDR desktop stays in SDR domain.
        assert_eq!(
            effective_lut_domain(None, false, StreamTransfer::Sdr, false, true),
            (false, StreamTransfer::Sdr)
        );
        // RTX Video HDR promotes SDR stream into HDR10 PQ domain.
        assert_eq!(
            effective_lut_domain(None, false, StreamTransfer::Sdr, true, true),
            (true, StreamTransfer::Pq)
        );
        // HDR10 on HDR display stays HDR10 PQ.
        assert_eq!(
            effective_lut_domain(Some(true), true, StreamTransfer::Pq, false, true),
            (true, StreamTransfer::Pq)
        );
        // Debounced HDR->SDR transition switches to SDR output (never applies HDR10 LUT to SDR).
        assert_eq!(
            effective_lut_domain(Some(false), true, StreamTransfer::Pq, false, true),
            (false, StreamTransfer::Pq)
        );
        // Debounced HDR stays HDR during transient renderer_hdr_available=false flicker.
        assert_eq!(
            effective_lut_domain(Some(true), true, StreamTransfer::Pq, false, false),
            (true, StreamTransfer::Pq)
        );
        // HLG and Dolby Vision keep their transfers so ColorLutStore bypasses HDR10 LUT.
        assert_eq!(
            effective_lut_domain(Some(true), true, StreamTransfer::Hlg, false, true),
            (true, StreamTransfer::Hlg)
        );
        assert_eq!(
            effective_lut_domain(Some(true), true, StreamTransfer::DolbyVision, false, true),
            (true, StreamTransfer::DolbyVision)
        );
    }

    #[test]
    fn gpu_promotion_unknown_display_direct_materialize_and_pool_fallback() {
        let dir = std::env::temp_dir().join(format!("nightjar-lut-b-fixes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let id_hdr = "0123456789abcdef0123456789abcdef";
        let id_sdr = "fedcba9876543210fedcba9876543210";
        let mut store = ColorLutStore::default();
        store.set_slot(
            "monitor-a",
            "Monitor A",
            LutKind::Hdr,
            LutSlot::new(id_hdr, "HDR.cube", 33, true).unwrap(),
        );
        // Missing asset on disk must NOT trigger Auto -> GPU promotion.
        assert!(!display_needs_gpu_for_lut(
            &store,
            &dir,
            "monitor-a",
            true,
            true
        ));

        std::fs::write(dir.join(format!("{id_hdr}.njlut")), b"stub").unwrap();
        // HDR-only LUT must NOT promote an SDR stream, nor an HDR stream on an SDR display.
        assert!(!display_needs_gpu_for_lut(
            &store,
            &dir,
            "monitor-a",
            false,
            false
        ));
        assert!(!display_needs_gpu_for_lut(
            &store,
            &dir,
            "monitor-a",
            true,
            false
        ));
        assert!(display_needs_gpu_for_lut(
            &store,
            &dir,
            "monitor-a",
            true,
            true
        ));

        store.set_slot(
            "monitor-a",
            "Monitor A",
            LutKind::Sdr,
            LutSlot::new(id_sdr, "SDR.cube", 33, true).unwrap(),
        );
        std::fs::write(dir.join(format!("{id_sdr}.njlut")), b"stub").unwrap();
        assert!(display_needs_gpu_for_lut(
            &store,
            &dir,
            "monitor-a",
            false,
            false
        ));

        // Moving to an unknown display (empty ID) clears LUT eligibility immediately.
        let mut stream_lut =
            StreamLut::new(store, dir.clone(), "monitor-a".into(), "Monitor A".into());
        assert!(stream_lut.has_any_enabled_for_display());
        stream_lut.set_display(String::new(), String::new());
        assert!(!stream_lut.has_any_enabled_for_display());

        // Cached 10-bit SDR fallback resolves ABGR2101010Srgb -> Rgba32Srgb cleanly.
        assert_eq!(
            stream_lut.effective_pool_kind(IntermediateKind::Abgr2101010Srgb),
            IntermediateKind::Abgr2101010Srgb
        );
        stream_lut.abgr2101010_srgb_unsupported = true;
        assert_eq!(
            stream_lut.effective_pool_kind(IntermediateKind::Abgr2101010Srgb),
            IntermediateKind::Rgba32Srgb
        );

        // D3D11 direct_materialize forces materialization for both 10-bit SDR P010 and HDR10+ P010.
        let d3d_sdr10 = plan_lut_pass(&LutPlanInput {
            backend: Backend::D3d11,
            kind: LutKind::Sdr,
            src_format: SDL_PIXELFORMAT_P010,
            src_colorspace: SDL_COLORSPACE_BT709_LIMITED,
            src_hdr_headroom: 1.0,
            output_linear: false,
            output_sdr_white: 1.0,
            output_hdr_headroom: 1.0,
            render_color_scale: 1.0,
            white_nits: 80.0,
            ten_bit_source: true,
            has_warp: false,
            direct_materialize: true,
        });
        assert_eq!(
            d3d_sdr10.materialize,
            Some(IntermediateKind::Abgr2101010Srgb)
        );
        assert_eq!(d3d_sdr10.src_mode, ColorMode::EncSdr);

        let d3d_hdr10p = plan_lut_pass(&LutPlanInput {
            backend: Backend::D3d11,
            kind: LutKind::Hdr,
            src_format: SDL_PIXELFORMAT_P010,
            src_colorspace: SDL_COLORSPACE_BT2020_LIMITED,
            src_hdr_headroom: 5.0,
            output_linear: true,
            output_sdr_white: 2.5375,
            output_hdr_headroom: 5.0,
            render_color_scale: 1.0,
            white_nits: 203.0,
            ten_bit_source: true,
            has_warp: false,
            direct_materialize: true,
        });
        assert_eq!(
            d3d_hdr10p.materialize,
            Some(IntermediateKind::Rgba64FloatLinear)
        );
        assert_eq!(d3d_hdr10p.src_mode, ColorMode::Lin709);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
