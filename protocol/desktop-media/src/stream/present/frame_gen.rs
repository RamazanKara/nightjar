//! Frame generation's way to the current picture on Windows: its luma, read from the same planes the
//! passes draw, and the motion those passes draw it with.

use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::*;
use crate::stream::d3d11::DirectSource;
use crate::stream::frame_gen_d3d11::draw::Moved;
use crate::stream::frame_gen_d3d11::{Lock, Source};

impl VideoTexture {
    /// The renderer's device and the picture's size, when the current picture goes the way that can
    /// move it on: by the plane pass or the direct pass, not by SDL.
    pub(in crate::stream) fn movable(
        &self,
        renderer: *mut SDL_Renderer,
    ) -> Option<(ID3D11Device, (u32, u32))> {
        let planes = self.direct_planes.is_some() && !self.direct_planes_failed;
        let direct = self.direct_planes.is_none()
            && !self.direct_failed
            && super::super::direct::enabled()
            && self.picture().is_some();
        if !planes && !direct {
            return None;
        }
        let device = crate::render_device::live_renderer_pointer(
            renderer,
            SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
        );
        // SAFETY: the renderer's live device; the clone holds it.
        let device = unsafe {
            use windows::core::Interface;
            ID3D11Device::from_raw_borrowed(&device)?.clone()
        };
        let (w, h) = self.size();
        Some((device, (u32::try_from(w).ok()?, u32::try_from(h).ok()?)))
    }

    /// Gives `read` the luma of the current picture and the lock its reads are submitted under. The
    /// picture was drawn before, so there is nothing to wait for.
    pub(in crate::stream) fn read_luma<T>(
        &mut self,
        renderer: *mut SDL_Renderer,
        read: impl FnOnce(&Source, Lock<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let visible = self.size();
        if let Some(DirectPlanes {
            source, parameters, ..
        }) = &self.direct_planes
        {
            let pass = self.planes.as_mut().ok_or("the plane pass is gone")?;
            let from = match source {
                PlanesHold::Lease { lease, fence_value } => DirectSource::Lease {
                    lease,
                    fence_value: *fence_value,
                    deadline: PLANES_DECODE_DEADLINE,
                },
                PlanesHold::Frame => DirectSource::Frame,
                PlanesHold::Surface { .. } => DirectSource::Surface,
            };
            let luma = pass.luma(&from, parameters, visible)?;
            return read(&luma, &mut |submit| match source {
                PlanesHold::Surface { held: Some(frame) } => frame.with_decoder_lock(submit),
                _ => submit(),
            });
        }
        let picture = self
            .picture()
            .ok_or("the picture is not on the renderer's device")?;
        let held = &self.held;
        let lock: Lock<'_> = &mut |submit| lock_for(held, picture.texture, submit);
        let pass = direct_pass(&mut self.direct, renderer)?;
        // SAFETY: the picture's texture and the renderer belong to the pass's device.
        let luma = unsafe { pass.luma(&picture, lock) }?;
        read(&luma, lock)
    }

    /// The next draws show the current picture moved on; None as it came.
    pub(in crate::stream) fn set_moved(&mut self, moved: Option<Moved>) {
        if self.direct_planes.is_some() {
            if let Some(pass) = &mut self.planes {
                pass.moved = moved;
            }
        } else if let Some((_, pass)) = &mut self.direct {
            pass.moved = moved;
        }
    }

    /// Ends [`Self::set_moved`]. True when a draw moved the picture on.
    pub(in crate::stream) fn take_moved(&mut self) -> bool {
        let planes = self.planes.as_mut().and_then(|pass| pass.moved.take());
        let direct = self.direct.as_mut().and_then(|(_, pass)| pass.moved.take());
        planes.or(direct).is_some_and(|moved| moved.drawn.get())
    }
}
