//! Frame generation's side of the plane pass (Linux): the shown picture's planes for the motion
//! search, and drawing a predicted picture's planes in their place (`frame_gen::sdl_gpu`).

use super::*;
use crate::stream::frame_gen::sdl_gpu::Shape;

/// A predicted picture's planes in place of the shown picture's.
pub(super) struct Moved {
    pub state: *mut SDL_GPURenderState,
    pub textures: [*mut SDL_GPUTexture; 3],
    /// The next draws read them.
    pub shown: bool,
}

impl PlanesPass {
    /// The shown picture's own planes (one with both chromas counts twice) and their shape;
    /// None before the first picture. `vulkan` is the shape of planes the pass only borrows.
    pub fn own_planes(&self, vulkan: Option<Shape>) -> Option<([*mut SDL_GPUTexture; 3], Shape)> {
        let sampled = self
            .sampled_states
            .values()
            .find(|(state, _)| !self.sampled_active.is_null() && *state == self.sampled_active)
            .map(|&(_, textures)| textures);
        let held = || {
            let wrapped = self.wrapped.as_ref()?;
            let set = self.handover.held()?;
            (set < wrapped.states.len()).then(|| wrapped.sets[set])
        };
        let textures = sampled.or_else(held).unwrap_or(self.bound);
        let shape = vulkan.unwrap_or(Shape {
            luma: self.sizes[0],
            chroma: self.sizes[1],
            deep: self.sample_bytes == 2,
            paired: self.semi_planar,
        });
        (!textures[0].is_null() && shape.luma.0 != 0).then_some((textures, shape))
    }

    /// The next draws read `planes` in place of the shown picture's own, or with None those again.
    ///
    /// # Safety
    /// `planes` are live textures of the renderer's device, on whose thread this is, and stay so
    /// until others are shown or the pass is gone.
    pub unsafe fn show_moved(
        &mut self,
        planes: Option<[*mut SDL_GPUTexture; 3]>,
    ) -> Result<(), String> {
        let Some(textures) = planes else {
            if let Some(moved) = &mut self.moved {
                moved.shown = false;
            }
            return Ok(());
        };
        if self.moved.as_ref().is_none_or(|m| m.textures != textures) {
            // SAFETY: the caller's textures, this pass's renderer.
            let state = unsafe { self.make_state(self.renderer, textures) }?;
            self.drop_moved();
            self.last_uniforms.remove(&(state as usize));
            self.moved = Some(Moved {
                state,
                textures,
                shown: true,
            });
        }
        if let Some(moved) = &mut self.moved {
            moved.shown = true;
        }
        Ok(())
    }

    /// Lets the predicted picture's planes go: their owner may release them then.
    pub fn drop_moved(&mut self) {
        if let Some(moved) = self.moved.take() {
            self.last_uniforms.remove(&(moved.state as usize));
            // SAFETY: made on this pass's live renderer; SDL flushes what it still draws first.
            unsafe { SDL_DestroyGPURenderState(moved.state) };
        }
    }
}
