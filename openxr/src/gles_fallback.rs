//! OpenGL ES swapchain fallback for runtimes that omit `XR_KHR_android_surface_swapchain`
//! (such as Valve Steam Frame running Android APKs through Lepton / SteamVR).
//!
//! Ported from Moonlight XR (`Gilleece/moonlight-android-xr` commit `c5f4d08`,
//! `app/src/main/jni/xr-renderer/xr_session.c`, lines 555–580), GPL-3.0-only,
//! Copyright (c) Sean Gilleece and Moonlight Android contributors.
//! Changed by Rubylight, 2027-01-02: adapted to Rust OpenXR runtime trait with
//! explicit acquire/wait/release tracking and zero-leak teardown.

use crate::abi::{GL_SRGB8_ALPHA8, XrSwapchain};
use crate::runtime::{OpenXrError, OpenXrRuntime};

/// Picks the preferred OpenGL ES swapchain format (`GL_SRGB8_ALPHA8`, falling back to the
/// runtime's first advertised format), matching `moonlight-android-xr` `xr_session.c:568-578`.
pub fn choose_gles_swapchain_format(formats: &[i64]) -> Option<i64> {
    if formats.is_empty() {
        return None;
    }
    formats
        .iter()
        .copied()
        .find(|&f| f == GL_SRGB8_ALPHA8)
        .or_else(|| formats.first().copied())
}

/// Manages a standard OpenXR GLES 2D swapchain that receives frames blitted from an Android
/// `SurfaceTexture` (`GL_TEXTURE_EXTERNAL_OES`) when `XR_KHR_android_surface_swapchain` is absent.
#[derive(Debug)]
pub struct GlesSwapchainFallback {
    swapchain: XrSwapchain,
    format: i64,
    textures: Vec<u32>,
    acquired: bool,
}

impl GlesSwapchainFallback {
    pub fn create<R: OpenXrRuntime>(
        runtime: &mut R,
        session: crate::abi::XrSession,
        width: u32,
        height: u32,
    ) -> Result<Self, OpenXrError> {
        let formats = runtime.enumerate_swapchain_formats(session)?;
        let format = choose_gles_swapchain_format(&formats).ok_or(OpenXrError::InvalidConfig(
            "runtime offered no swapchain formats",
        ))?;
        let swapchain = runtime.create_gles_swapchain(session, width, height, format)?;
        let textures = match runtime.enumerate_gles_swapchain_images(swapchain) {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => {
                runtime.destroy_swapchain(swapchain);
                return Err(OpenXrError::InvalidConfig(
                    "runtime returned zero GLES swapchain images",
                ));
            }
            Err(err) => {
                runtime.destroy_swapchain(swapchain);
                return Err(err);
            }
        };
        Ok(Self {
            swapchain,
            format,
            textures,
            acquired: false,
        })
    }

    pub fn swapchain(&self) -> XrSwapchain {
        self.swapchain
    }

    pub fn format(&self) -> i64 {
        self.format
    }

    pub fn image_count(&self) -> usize {
        self.textures.len()
    }

    /// Acquires and waits on the next GLES swapchain texture ID for `SurfaceTexture` blitting.
    pub fn acquire_texture<R: OpenXrRuntime>(
        &mut self,
        runtime: &mut R,
    ) -> Result<u32, OpenXrError> {
        if self.acquired {
            return Err(OpenXrError::InvalidConfig(
                "GLES swapchain image already acquired",
            ));
        }
        let idx = runtime.acquire_swapchain_image(self.swapchain)?;
        if let Err(err) = runtime.wait_swapchain_image(self.swapchain) {
            let _ = runtime.release_swapchain_image(self.swapchain);
            return Err(err);
        }
        let Some(&tex) = self.textures.get(idx as usize) else {
            let _ = runtime.release_swapchain_image(self.swapchain);
            return Err(OpenXrError::InvalidConfig(
                "swapchain image index out of bounds",
            ));
        };
        self.acquired = true;
        Ok(tex)
    }

    /// Releases the currently acquired GLES swapchain image so `xrEndFrame` can composite it.
    pub fn release_texture<R: OpenXrRuntime>(
        &mut self,
        runtime: &mut R,
    ) -> Result<(), OpenXrError> {
        if !self.acquired {
            return Ok(());
        }
        self.acquired = false;
        runtime.release_swapchain_image(self.swapchain)
    }

    pub fn destroy<R: OpenXrRuntime>(mut self, runtime: &mut R) {
        if self.acquired {
            let _ = runtime.release_swapchain_image(self.swapchain);
            self.acquired = false;
        }
        runtime.destroy_swapchain(self.swapchain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_srgb8_alpha8_then_falls_back_to_first() {
        assert_eq!(
            choose_gles_swapchain_format(&[0x8058, GL_SRGB8_ALPHA8, 0x881A]),
            Some(GL_SRGB8_ALPHA8)
        );
        assert_eq!(
            choose_gles_swapchain_format(&[0x8058, 0x881A]),
            Some(0x8058)
        );
        assert_eq!(choose_gles_swapchain_format(&[]), None);
    }
}
