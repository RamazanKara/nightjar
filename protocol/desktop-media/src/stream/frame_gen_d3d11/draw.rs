//! Drawing the newest picture moved on: a second form of the presenter's own pixel shaders with
//! the shared draw function in front (`frame_gen/draw.hlsl`), used only for predicted pictures. A
//! real one is drawn by the shader it always had.

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D11::*;

use super::passes::create_sampler;
use crate::motion_search::d3d11::fail;
use crate::stream::d3d11::{create_dynamic_cb, write_cb};

/// Where a shader finds what it needs: registers no presenter's shader uses.
const TEXTURES: u32 = 8;
const SAMPLER: u32 = 3;
const CONSTANTS: u32 = 3;

/// The newest picture's vectors and how far to go.
#[derive(Clone, Debug)]
pub struct Moved {
    pub motion: ID3D11ShaderResourceView,
    pub still: ID3D11ShaderResourceView,
    /// In picture periods, above 0.
    pub phase: f32,
    /// `frameGenGrid` in draw.hlsl.
    pub grid: [f32; 4],
    /// A draw read it: SDL, an upscaler or a scaled picture's way cannot.
    pub drawn: std::cell::Cell<bool>,
}

/// A shader's source with `FRAME_GEN` on: what it reads besides, and the draw function.
pub fn source(shader: &[u8]) -> Vec<u8> {
    let head = format!(
        "#define FRAME_GEN\n\
         Texture2D<float4> motionTex : register(t{TEXTURES});\n\
         Texture2D<float4> stillTex : register(t{});\n\
         SamplerState motionSampler : register(s{SAMPLER});\n\
         cbuffer FrameGenDraw : register(b{CONSTANTS}) {{ float4 frameGen; float4 frameGenGrid; }};\n",
        TEXTURES + 1
    );
    [
        head.as_bytes(),
        include_bytes!("../../frame_gen/draw.hlsl"),
        b"\n#line 1\n",
        shader,
    ]
    .concat()
}

/// Compiles every presenter's shader for predicted pictures. Never on the presenting thread.
pub fn compile_all() -> Result<(), String> {
    crate::stream::direct::compile_moving()?;
    crate::stream::d3d11::compile_all_moving()
}

/// A pixel shader from its bytecode.
///
/// # Safety
/// `device` is live.
pub unsafe fn shader(device: &ID3D11Device, code: &ID3DBlob) -> Result<ID3D11PixelShader, String> {
    let mut made = None;
    // SAFETY: the caller's contract; a blob is plain memory of its own size.
    unsafe {
        device.CreatePixelShader(
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize()),
            None,
            Some(&mut made),
        )
    }
    .map_err(fail("the predicted picture's shader"))?;
    made.ok_or_else(|| "no shader for predicted pictures".into())
}

/// The constants and sampler such a shader reads.
pub struct Inputs {
    constants: ID3D11Buffer,
    sampler: ID3D11SamplerState,
}

impl Inputs {
    /// # Safety
    /// `device` is live.
    pub unsafe fn new(device: &ID3D11Device) -> Result<Self, String> {
        // SAFETY: the caller's contract.
        unsafe {
            Ok(Self {
                constants: create_dynamic_cb(device, 32)
                    .map_err(fail("the predicted picture's constants"))?,
                sampler: create_sampler(device)?,
            })
        }
    }

    /// Binds what the pixel shader reads for `moved`.
    ///
    /// # Safety
    /// `moved` and `c` are of this device; called on its thread, after `c`'s state was cleared.
    pub unsafe fn bind(&self, c: &ID3D11DeviceContext, moved: &Moved) -> Result<(), String> {
        let rows = [[moved.phase, 0.0, 0.0, 0.0], moved.grid];
        // SAFETY: the caller's contract; the buffer holds two rows.
        unsafe {
            write_cb(c, &self.constants, &rows)
                .map_err(fail("the predicted picture's constants"))?;
            c.PSSetConstantBuffers(CONSTANTS, Some(&[Some(self.constants.clone())]));
            c.PSSetSamplers(SAMPLER, Some(&[Some(self.sampler.clone())]));
            c.PSSetShaderResources(
                TEXTURES,
                Some(&[Some(moved.motion.clone()), Some(moved.still.clone())]),
            );
        }
        moved.drawn.set(true);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The draw function comes before the shader, and the shader calls it only with it.
    #[test]
    fn a_real_pictures_shader_has_none_of_it() {
        for shader in [
            include_str!("../../direct.hlsl"),
            include_str!("../../planes_direct.hlsl"),
        ] {
            let at = shader.find("frameGenSource").expect("the call");
            let on = shader[..at].rfind("#ifdef FRAME_GEN").expect("the switch");
            assert!(!shader[on..at].contains("#endif"));
            assert_eq!(shader.matches("frameGen").count(), 1);
            let with = String::from_utf8(source(shader.as_bytes())).unwrap();
            assert!(with.starts_with("#define FRAME_GEN\n"));
            assert!(with.find("float2 frameGenSource(").unwrap() < with.find(shader).unwrap());
            for register in [
                "register(t8)",
                "register(t9)",
                "register(s3)",
                "register(b3)",
            ] {
                assert_eq!(with.matches(register).count(), 1, "{register}");
            }
        }
    }
}
