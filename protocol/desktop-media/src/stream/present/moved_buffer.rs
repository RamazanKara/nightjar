//! A picture frame generation moved on, drawn in place of the decoder's: the same format, size and
//! colours in a buffer of its own, so SDL, MetalFX and Frame Warp treat it like any other. The
//! decoder's picture stays held and is what every later draw shows again.

use std::ffi::c_void;

use sdl3_sys::everything::*;

use super::VideoTexture;

/// How the decoder's picture is wrapped (`ensure_videotoolbox`). The same again for a moved one, or
/// the textures kept for the decoder's pictures would be thrown away with each.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub format: SDL_PixelFormat,
    pub width: i32,
    pub height: i32,
    pub space: SDL_Colorspace,
    pub white_level: f32,
    pub dynamic_peak: Option<f32>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Moved {
    pub look: Option<Look>,
    /// The buffer shown now, for the draw between `show_moved` and `show_decoded`.
    buffer: Option<*mut c_void>,
    /// MetalFX's last output is of a moved picture: no later draw may show it again.
    scaled: bool,
}

impl VideoTexture {
    /// The decoder's picture on the screen, a `CVPixelBufferRef` that lives as long as it is held.
    /// None for one that SDL does not draw from its own buffer.
    pub(in crate::stream) fn decoded_buffer(&self) -> Option<*mut c_void> {
        self.moved_buffer.look?;
        if self.texture.is_null() {
            return None;
        }
        self.held_videotoolbox().map(|(buffer, _)| buffer)
    }

    /// The buffer the next draw shows.
    pub(super) fn shown_buffer(&self, decoded: *mut c_void) -> *mut c_void {
        self.moved_buffer.buffer.unwrap_or(decoded)
    }

    /// Shows `buffer` until `show_decoded`. False, with the decoder's picture still shown, when SDL
    /// cannot wrap it.
    ///
    /// # Safety
    /// `renderer` is live and this thread's; `buffer` is a live `CVPixelBufferRef` in the format and
    /// size of `decoded_buffer`, and stays so until `show_decoded`.
    pub(in crate::stream) unsafe fn show_moved(
        &mut self,
        renderer: *mut SDL_Renderer,
        buffer: *mut c_void,
    ) -> bool {
        // SAFETY: the caller's promise.
        let shown = unsafe { self.wrap_again(renderer, buffer) };
        if shown {
            self.moved_buffer.buffer = Some(buffer);
        }
        shown
    }

    /// Shows the decoder's picture again after `show_moved`.
    ///
    /// # Safety
    /// `renderer` is live and this thread's.
    pub(in crate::stream) unsafe fn show_decoded(&mut self, renderer: *mut SDL_Renderer) {
        if self.moved_buffer.buffer.take().is_none() {
            return;
        }
        if let Some(buffer) = self.decoded_buffer() {
            // SAFETY: the picture held.
            unsafe { self.wrap_again(renderer, buffer) };
        }
    }

    /// Whether MetalFX has to scale the picture although it is not a new one: it is a moved one, or
    /// the last scaled one was.
    pub(in crate::stream) fn scales_anew(&mut self) -> bool {
        let moved = self.moved_buffer.buffer.is_some();
        std::mem::replace(&mut self.moved_buffer.scaled, moved) || moved
    }

    /// # Safety
    /// As `show_moved`.
    unsafe fn wrap_again(&mut self, renderer: *mut SDL_Renderer, buffer: *mut c_void) -> bool {
        let Some(look) = self.moved_buffer.look else {
            return false;
        };
        // SAFETY: the caller's promise.
        unsafe {
            self.ensure_videotoolbox(
                renderer,
                look.format,
                look.width,
                look.height,
                look.space,
                look.white_level,
                buffer,
                look.dynamic_peak,
            )
        }
    }
}
