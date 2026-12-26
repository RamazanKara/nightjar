//! The compute passes of frame generation on Direct3D 11: their shaders, and one recorded pass.

use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

use crate::motion_search::d3d11::fail;
use crate::stream::d3d11::{compile, create_dynamic_cb, write_cb};

const PASSES: &[u8] = include_bytes!("../../frame_gen/passes.hlsl");
const LUMA: &[u8] = include_bytes!("luma.hlsl");

/// The last picture's vectors and HUD are there (`FG_LAST` in passes.hlsl).
pub const LAST: u32 = 1;
/// Frame Warp moves the camera (`FG_LESS_CAMERA`).
pub const LESS_CAMERA: u32 = 2;
/// Check ambiguous matches in the Direct3D 12 search.
pub const DRIVER_GRID: u32 = 4;

/// The shared passes, in the order of [`ENTRIES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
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

const ENTRIES: [PCSTR; 9] = [
    s!("search"),
    s!("cells"),
    s!("hud"),
    s!("middle"),
    s!("fill"),
    s!("errors"),
    s!("gate"),
    s!("compare"),
    s!("finish"),
];

/// `FrameGen` in passes.hlsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Constants {
    pub size: [f32; 2],
    pub level: u32,
    pub flags: u32,
}

/// `Take` in luma.hlsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Take {
    pub pick: [f32; 4],
    pub part: [f32; 2],
    pub half_texel: [f32; 2],
    pub size: [f32; 2],
    pub taps: u32,
    pub unused: u32,
}

/// The luma shader's source for a picture in a texture array, or in a texture of its own.
fn luma_source(array: bool) -> Vec<u8> {
    let first: &[u8] = if array { b"#define ARRAY\n" } else { b"" };
    [first, LUMA].concat()
}

/// Compiles every pass, so the first stream that needs them does not wait. Takes a while: never on
/// the presenting thread.
pub fn compile_all() -> Result<(), String> {
    for entry in ENTRIES {
        // SAFETY: NUL-terminated literals.
        unsafe { compile(PASSES, entry, s!("cs_5_0")) }.map_err(|e| {
            // SAFETY: as above.
            let entry = unsafe { entry.display() };
            format!("frame generation's {entry} does not compile: {e}")
        })?;
    }
    for array in [false, true] {
        // SAFETY: as above.
        unsafe { compile(&luma_source(array), s!("take"), s!("cs_5_0")) }
            .map_err(fail("frame generation's luma does not compile"))?;
    }
    Ok(())
}

/// The one sampler: linear, of the nearest mip level, clamped to the edge.
///
/// # Safety
/// `device` is live.
pub unsafe fn create_sampler(device: &ID3D11Device) -> Result<ID3D11SamplerState, String> {
    let mut sampler = None;
    // SAFETY: the caller's contract and an owned output.
    unsafe {
        device.CreateSamplerState(
            &D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                MaxLOD: f32::MAX,
                ..Default::default()
            },
            Some(&mut sampler),
        )
    }
    .map_err(fail("CreateSamplerState"))?;
    sampler.ok_or_else(|| "no sampler".into())
}

/// The passes on one device.
pub struct Passes {
    shaders: Vec<ID3D11ComputeShader>,
    luma: [ID3D11ComputeShader; 2],
    constants: ID3D11Buffer,
    take: ID3D11Buffer,
    sampler: ID3D11SamplerState,
}

impl Passes {
    /// # Safety
    /// `device` is live. Nothing is given to its context.
    pub unsafe fn new(device: &ID3D11Device) -> Result<Self, String> {
        // SAFETY: the caller's contract; blobs are plain memory of their own size, outputs owned.
        unsafe {
            let shader = |source: &[u8], entry| -> Result<ID3D11ComputeShader, String> {
                let code = compile(source, entry, s!("cs_5_0"))
                    .map_err(fail("a frame generation shader does not compile"))?;
                let mut made = None;
                device
                    .CreateComputeShader(
                        std::slice::from_raw_parts(
                            code.GetBufferPointer().cast::<u8>(),
                            code.GetBufferSize(),
                        ),
                        None,
                        Some(&mut made),
                    )
                    .map_err(fail("CreateComputeShader"))?;
                made.ok_or_else(|| "no compute shader".into())
            };
            let shaders = ENTRIES
                .iter()
                .map(|entry| shader(PASSES, *entry))
                .collect::<Result<_, _>>()?;
            let luma = [
                shader(&luma_source(false), s!("take"))?,
                shader(&luma_source(true), s!("take"))?,
            ];
            let buffer = |bytes: usize| {
                create_dynamic_cb(device, bytes as u32)
                    .map_err(fail("frame generation's constants"))
            };
            Ok(Self {
                shaders,
                luma,
                constants: buffer(std::mem::size_of::<Constants>())?,
                take: buffer(std::mem::size_of::<Take>())?,
                sampler: create_sampler(device)?,
            })
        }
    }

    /// Records one pass: `read` at t0 and up, `written` at u0.
    ///
    /// # Safety
    /// Everything belongs to `c`'s device; called on its thread.
    pub unsafe fn record(
        &self,
        c: &ID3D11DeviceContext,
        pass: Pass,
        constants: Constants,
        read: &[&ID3D11ShaderResourceView],
        written: &ID3D11UnorderedAccessView,
        groups: (u32, u32),
    ) -> Result<(), String> {
        // SAFETY: the caller's contract.
        unsafe {
            write_cb(c, &self.constants, &constants)
                .map_err(fail("frame generation's constants"))?;
            self.dispatch(
                c,
                &self.shaders[pass as usize],
                &self.constants,
                read,
                written,
                groups,
            );
        }
        Ok(())
    }

    /// Records the luma of `view`, a slice's with `array`.
    ///
    /// # Safety
    /// As [`Self::record`].
    pub unsafe fn record_luma(
        &self,
        c: &ID3D11DeviceContext,
        take: Take,
        array: bool,
        view: &ID3D11ShaderResourceView,
        written: &ID3D11UnorderedAccessView,
    ) -> Result<(), String> {
        let groups = (take.size[0] as u32, take.size[1] as u32);
        // SAFETY: the caller's contract.
        unsafe {
            write_cb(c, &self.take, &take).map_err(fail("the luma's constants"))?;
            self.dispatch(
                c,
                &self.luma[usize::from(array)],
                &self.take,
                &[view],
                written,
                (groups.0.div_ceil(8), groups.1.div_ceil(8)),
            );
        }
        Ok(())
    }

    unsafe fn dispatch(
        &self,
        c: &ID3D11DeviceContext,
        shader: &ID3D11ComputeShader,
        constants: &ID3D11Buffer,
        read: &[&ID3D11ShaderResourceView],
        written: &ID3D11UnorderedAccessView,
        groups: (u32, u32),
    ) {
        let mut views: [Option<ID3D11ShaderResourceView>; 6] = Default::default();
        for (slot, view) in views.iter_mut().zip(read) {
            *slot = Some((*view).clone());
        }
        // SAFETY: the caller's contract.
        unsafe {
            c.CSSetShader(shader, None);
            c.CSSetConstantBuffers(0, Some(&[Some(constants.clone())]));
            c.CSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            // The written one first: it takes the place of the last pass's, which this one may
            // read, and Direct3D refuses to read what is still bound for writing.
            c.CSSetShaderResources(0, Some(&[None, None, None, None, None, None]));
            c.CSSetUnorderedAccessViews(0, 1, Some(&Some(written.clone())), None);
            c.CSSetShaderResources(0, Some(&views));
            c.Dispatch(groups.0, groups.1, 1);
        }
    }
}

/// A texture of the passes: `R8_UNORM` with `levels`, or the `RGBA16F` everything else is.
pub struct Kept {
    pub texture: ID3D11Texture2D,
    pub read: ID3D11ShaderResourceView,
    pub write: ID3D11UnorderedAccessView,
}

impl Kept {
    /// # Safety
    /// `device` is live.
    pub unsafe fn new(
        device: &ID3D11Device,
        size: (u32, u32),
        levels: u32,
    ) -> Result<Self, String> {
        let luma = levels > 1;
        let (bind, misc) = if luma {
            (
                D3D11_BIND_RENDER_TARGET.0,
                D3D11_RESOURCE_MISC_GENERATE_MIPS.0,
            )
        } else {
            (0, 0)
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: levels,
            ArraySize: 1,
            Format: if luma {
                DXGI_FORMAT_R8_UNORM
            } else {
                DXGI_FORMAT_R16G16B16A16_FLOAT
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (bind | D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_UNORDERED_ACCESS.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: misc as u32,
        };
        let (mut texture, mut write) = (None, None);
        // SAFETY: a live device and owned outputs; the default view for writing is of level 0.
        unsafe {
            device
                .CreateTexture2D(&desc, None, Some(&mut texture))
                .map_err(|e| format!("a {}x{} frame generation texture: {e}", size.0, size.1))?;
            let texture: ID3D11Texture2D = texture.ok_or("no texture")?;
            device
                .CreateUnorderedAccessView(&texture, None, Some(&mut write))
                .map_err(fail("a view to write to"))?;
            Ok(Self {
                read: crate::motion_search::d3d11::view(device, &texture)?,
                write: write.ok_or("no view to write to")?,
                texture,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shaders' blocks and what is written into them.
    #[test]
    fn the_constants_are_the_shaders() {
        let passes = std::str::from_utf8(PASSES).unwrap();
        assert!(passes.contains("static const uint FG_LAST = 1;"));
        assert!(passes.contains("static const uint FG_LESS_CAMERA = 2;"));
        assert!(passes.contains(&format!(
            "static const uint FG_DRIVER_GRID = {DRIVER_GRID};"
        )));
        assert_eq!(std::mem::size_of::<Constants>(), 16);
        assert_eq!(std::mem::size_of::<Take>(), 48);
        assert_eq!(std::mem::offset_of!(Take, size), 32);
    }

    #[test]
    fn every_pass_compiles_for_direct3d_11() {
        compile_all().unwrap();
        assert_eq!(Pass::Finish as usize, ENTRIES.len() - 1);
    }
}
