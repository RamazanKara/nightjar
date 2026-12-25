//! Direct3D 11 target views (`BackBuffer`), plane/surface texture holders, shader source builders,
//! and plane-set handback helpers.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D::D3D_SRV_DIMENSION_TEXTURE2D;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGISwapChain;
use windows::core::Interface;

use super::super::gpu_planes::Lease;
use crate::media;

/// The pixel shaders of the direct draw (planes_direct.hlsl) and its constants (b1).
pub(super) struct DirectShaders {
    pub(super) planes: ID3D11PixelShader,
    pub(super) surface: ID3D11PixelShader,
    pub(super) surface_array: ID3D11PixelShader,
    /// `surfaceArray444`: an in-place surface converted into the RGBA64F texture.
    pub(super) surface_array_target: ID3D11PixelShader,
    pub(super) constants: ID3D11Buffer,
}

/// The direct draw's shaders for a predicted picture (`frame_gen_d3d11::draw`).
pub(super) struct MovingShaders {
    pub(super) planes: ID3D11PixelShader,
    pub(super) surface: ID3D11PixelShader,
    pub(super) surface_array: ID3D11PixelShader,
    pub(super) inputs: crate::stream::frame_gen_d3d11::draw::Inputs,
}

/// A 4:4:4 surface ready to be drawn: read in place through `view` (a slice of the decoder's
/// texture array), or copied into the pass's `SurfaceCopy`. `parameters` are the surface
/// entries' (`surface_parameters`).
pub(super) struct BoundSurface {
    pub(super) view: Option<ID3D11ShaderResourceView>,
    pub(super) parameters: [u32; 8],
}

/// Transient view helper for SDL's swapchain back buffer (buffer 0).
///
/// Never caches an `ID3D11RenderTargetView` across `Present` or `SDL_FlushRenderer`:
/// DXGI `IDXGISwapChain::ResizeBuffers` fails if any outstanding COM reference to buffer 0
/// remains alive when SDL3 handles a resize or mode change.
#[derive(Default)]
pub struct BackBuffer {
    _private: (),
}

impl BackBuffer {
    /// No-op: back-buffer RTVs are acquired transiently after `SDL_FlushRenderer` and dropped
    /// immediately after `ExecuteCommandList`, so nothing is retained across flushes.
    pub fn keep_if(&mut self, _swap_chain: usize, _size: (i32, i32)) {}

    /// No-op: back-buffer RTVs are never retained between frames.
    pub fn release(&mut self) {}

    /// Acquires a fresh `ID3D11RenderTargetView` for buffer 0 of `swap_chain` without caching it.
    /// The caller must drop the returned RTV before the next `Present` or `SDL_FlushRenderer`.
    ///
    /// # Safety
    /// `swap_chain` is the live `IDXGISwapChain` of the renderer, called after `SDL_FlushRenderer`.
    pub unsafe fn view(
        &mut self,
        swap_chain: *mut c_void,
        _size: (i32, i32),
    ) -> Result<ID3D11RenderTargetView, String> {
        // SAFETY: caller guarantees `swap_chain` is the live `IDXGISwapChain` of the renderer.
        unsafe {
            let chain = IDXGISwapChain::from_raw_borrowed(&swap_chain)
                .ok_or("the renderer has no swap chain")?;
            let buffer = chain
                .GetBuffer::<ID3D11Texture2D>(0)
                .map_err(|e| format!("the back buffer: {e}"))?;
            let device = buffer
                .GetDevice()
                .map_err(|e| format!("the back buffer's device: {e}"))?;
            let mut target = None;
            device
                .CreateRenderTargetView(&buffer, None, Some(&mut target))
                .map_err(|e| format!("the back buffer's view: {e}"))?;
            target.ok_or_else(|| "no back buffer view".to_owned())
        }
    }

    #[cfg(test)]
    pub fn is_held(&self) -> bool {
        false
    }
}

/// The source of the plane pass with the 4:4:4 surface entry (`surface444.hlsl`) appended.
pub(super) fn surface_source() -> Vec<u8> {
    [
        include_bytes!("../../pyrowave.hlsl").as_slice(),
        b"\n",
        include_bytes!("../../surface444.hlsl"),
    ]
    .concat()
}

/// The source of the direct draw: the plane shader with the surface entry and the direct entries
/// (`planes_direct.hlsl`) appended.
pub(super) fn direct_source() -> Vec<u8> {
    [
        surface_source().as_slice(),
        b"\n",
        include_bytes!("../../planes_direct.hlsl"),
    ]
    .concat()
}

/// How the surface entry reads a 4:4:4 D3D11VA surface of `format` (`media::FRAME_D3D11_444`):
/// the view format of its copy and the entry's flags for it. AYUV is read as R8G8B8A8 (Cr, Cb, Y,
/// A); Y410 as R10G10B10A2 and Y416 as R16G16B16A16 (Cb, Y, Cr, A), both 10-bit (flag 16), Y416's
/// samples in the high bits (flag 256). These are the views Direct3D allows on these formats.
/// None for any other format.
pub(crate) fn surface_view(format: DXGI_FORMAT) -> Option<(DXGI_FORMAT, u32)> {
    match format {
        DXGI_FORMAT_AYUV => Some((DXGI_FORMAT_R8G8B8A8_UNORM, 0)),
        DXGI_FORMAT_Y410 => Some((DXGI_FORMAT_R10G10B10A2_UNORM, 16)),
        DXGI_FORMAT_Y416 => Some((DXGI_FORMAT_R16G16B16A16_UNORM, 16 | 256)),
        _ => None,
    }
}

/// The surface entry's constants for a surface of `format`: the planar picture's
/// (`present::planar_parameters`: size, range, matrix, HDR, HLG) with the depth and sample flags of
/// the surface in place of the planes' (16, 64).
pub(crate) fn surface_parameters(
    mut parameters: [u32; 8],
    format: DXGI_FORMAT,
) -> Option<[u32; 8]> {
    let (_, flags) = surface_view(format)?;
    parameters[6] = parameters[6] & !(16 | 64 | 256) | flags;
    Some(parameters)
}

/// A texture of the pass that a 4:4:4 decoder picture is copied into for the surface entry: the
/// decoder's textures are seldom shader-readable (`direct::bind_decoder_textures`).
pub(super) struct SurfaceCopy {
    pub(super) format: DXGI_FORMAT,
    pub(super) size: (u32, u32),
    pub(super) texture: ID3D11Texture2D,
    pub(super) view: [Option<ID3D11ShaderResourceView>; 1],
}

impl SurfaceCopy {
    pub(super) unsafe fn new(
        device: &ID3D11Device,
        format: DXGI_FORMAT,
        view_format: DXGI_FORMAT,
        size: (u32, u32),
    ) -> windows::core::Result<Self> {
        // SAFETY: caller guarantees `device` is live on this thread.
        unsafe {
            let mut texture = None;
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut texture),
            )?;
            let texture = texture.unwrap();
            let mut view = None;
            device.CreateShaderResourceView(
                &texture,
                Some(&D3D11_SHADER_RESOURCE_VIEW_DESC {
                    Format: view_format,
                    ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_SRV {
                            MostDetailedMip: 0,
                            MipLevels: 1,
                        },
                    },
                }),
                Some(&mut view),
            )?;
            Ok(Self {
                format,
                size,
                texture,
                view: [view],
            })
        }
    }
}

/// The textures a planar picture is uploaded into, kept while pictures keep their shape.
pub(super) struct FramePlanes {
    pub(super) layout: media::PlanarLayout,
    pub(super) textures: [ID3D11Texture2D; 3],
    pub(super) views: [Option<ID3D11ShaderResourceView>; 3],
}

impl FramePlanes {
    pub(super) unsafe fn new(
        device: &ID3D11Device,
        layout: media::PlanarLayout,
    ) -> windows::core::Result<Self> {
        let format = if layout.ten_bit {
            DXGI_FORMAT_R16_UNORM
        } else {
            DXGI_FORMAT_R8_UNORM
        };
        let mut textures = Vec::with_capacity(3);
        let mut views = [None, None, None];
        // SAFETY: caller guarantees `device` is live on this thread.
        unsafe {
            for (plane, view) in views.iter_mut().enumerate() {
                let (width, height) = layout.plane_size(plane);
                let mut texture = None;
                device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: width,
                        Height: height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: format,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut texture),
                )?;
                let texture = texture.unwrap();
                device.CreateShaderResourceView(&texture, None, Some(view))?;
                textures.push(texture);
            }
        }
        let textures: [ID3D11Texture2D; 3] = textures.try_into().unwrap_or_else(|_| unreachable!());
        Ok(Self {
            layout,
            textures,
            views,
        })
    }
}

/// A queued draw still reads the set if its signal fails. Retire the pool
/// before propagating that error so no decoder can reuse an unsignalled set.
pub(crate) fn hand_back(
    lease: &Lease,
    value: u64,
    signal: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    lease.finish_draw(signal().map(|()| value))
}
