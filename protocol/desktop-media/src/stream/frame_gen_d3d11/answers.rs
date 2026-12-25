//! What the `compare` pass said about each picture, on its way from the card, never waited for.

use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

use crate::motion_search::d3d11::{fail, half};

pub struct Answers {
    /// In turns: the last picture's may still be written when the next one is asked about.
    staging: Vec<ID3D11Texture2D>,
    at: usize,
    asked: Option<u32>,
}

impl Answers {
    /// # Safety
    /// `device` is live.
    pub unsafe fn new(device: &ID3D11Device) -> Result<Self, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let one = || {
            let mut made = None;
            // SAFETY: the caller's contract and an owned output.
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut made)) }
                .map_err(fail("the comparison's read-back"))?;
            made.ok_or_else(|| "no read-back texture".to_string())
        };
        Ok(Self {
            staging: (0..3).map(|_| one()).collect::<Result<_, _>>()?,
            at: 0,
            asked: None,
        })
    }

    /// Records the copy of what the pass wrote for picture `number` into `compared`.
    ///
    /// # Safety
    /// Everything belongs to `c`'s device; called on its thread.
    pub unsafe fn record(
        &mut self,
        c: &ID3D11DeviceContext,
        compared: &ID3D11Texture2D,
        number: Option<u32>,
    ) {
        self.at = (self.at + 1) % self.staging.len();
        self.asked = number;
        // SAFETY: the caller's contract; both are one texel of the same format.
        unsafe { c.CopyResource(&self.staging[self.at], compared) };
    }

    pub fn forget(&mut self) {
        self.asked = None;
    }

    /// The picture asked about last and the pass's two numbers, once, as soon as they are there.
    ///
    /// # Safety
    /// `context` is the device's immediate context, on its thread.
    pub unsafe fn take(&mut self, context: &ID3D11DeviceContext) -> Option<(u32, [f32; 2])> {
        let number = self.asked?;
        let texture = &self.staging[self.at];
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the caller's contract; the mapped row holds one texel of four halves.
        unsafe {
            let there = context.Map(
                texture,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapped),
            );
            match there {
                Ok(()) => {
                    let halves = *mapped.pData.cast::<[u16; 2]>();
                    context.Unmap(texture, 0);
                    self.asked = None;
                    Some((number, halves.map(half)))
                }
                Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => None,
                // The picture counts as a new one then.
                Err(_) => {
                    self.asked = None;
                    None
                }
            }
        }
    }
}
