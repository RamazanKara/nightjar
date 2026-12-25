//! Frame generation on the video texture (Linux): the shown picture's planes, and a predicted
//! picture's in their place, for the direct draw as well as for the texture that an upscaler, a
//! color lookup or SDL reads.

use super::super::frame_gen::sdl_gpu::Shape;
use super::*;

/// The shown picture as the plane pass has it.
#[derive(Clone, Copy)]
pub struct ShownPlanes {
    pub textures: [*mut SDL_GPUTexture; 3],
    pub shape: Shape,
    /// The luma's texels that are the picture, from the top left.
    pub visible: (u32, u32),
    /// Its 10-bit codes are in the low bits of 16 ([`low_samples`]).
    pub low: bool,
}

impl VideoTexture {
    /// None for a picture that did not come as planes, or whose planes hold all colors in one.
    pub fn shown_planes(&self) -> Option<ShownPlanes> {
        let vulkan = match &self.vulkan {
            Some(planes) => Some(planes.shape()?),
            None => None,
        };
        let (textures, shape) = self.planes.as_ref()?.own_planes(vulkan)?;
        let (width, height) = self.size();
        Some(ShownPlanes {
            textures,
            shape,
            visible: (
                (width.max(0) as u32).min(shape.luma.0),
                (height.max(0) as u32).min(shape.luma.1),
            ),
            low: self.pyrowave_format.as_ref().is_some_and(low_samples),
        })
    }

    /// Shows `planes`, a predicted picture made of [`Self::shown_planes`], until the next upload
    /// or [`Self::show_own_planes`].
    ///
    /// # Safety
    /// As `PlanesPass::show_moved`; this is the presenting thread.
    pub unsafe fn show_moved_planes(
        &mut self,
        planes: [*mut SDL_GPUTexture; 3],
    ) -> Result<(), String> {
        let pass = self.planes.as_mut().ok_or("the picture has no planes")?;
        // SAFETY: the caller's.
        unsafe { pass.show_moved(Some(planes)) }?;
        self.redraw_planes();
        self.moved = true;
        Ok(())
    }

    /// Shows the picture as it came again. Nothing changes when it is shown already.
    pub fn show_own_planes(&mut self) {
        if !std::mem::take(&mut self.moved) {
            return;
        }
        if let Some(pass) = &mut self.planes {
            // SAFETY: no planes are given.
            let _ = unsafe { pass.show_moved(None) };
            self.redraw_planes();
        }
    }

    /// Whether the shown picture is a predicted one.
    pub fn shows_moved(&self) -> bool {
        self.moved
    }

    /// The planes are drawn anew, wherever the picture was drawn to so far.
    fn redraw_planes(&mut self) {
        if !self.texture.is_null() {
            self.planes_pending = self.pyrowave_format;
        }
    }
}
