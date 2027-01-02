//! Room passthrough management (`XR_FB_passthrough` with `ALPHA_BLEND` fallback).
//!
//! Ported from ALVR (`alvr-org/ALVR` commit `d20d507`,
//! `alvr/client_openxr/src/extra_extensions/passthrough_fb.rs`, MIT License, Copyright (c) ALVR
//! contributors) and WiVRn (`WiVRn/WiVRn` commit `acfb0a1`, `client/xr/passthrough.cpp`,
//! GPL-3.0-or-later, Copyright (C) 2022 Guillaume Meunier, Patrick Nicolas).
//! Changed by Rubylight, 2027-01-02: combined into a single runtime-trait controller supporting
//! Meta Quest 3 (`XR_FB_passthrough` underlay layer) and Steam Frame / Android XR
//! (`XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND`).

use crate::abi::{
    XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT, XR_NULL_HANDLE,
    XR_TYPE_COMPOSITION_LAYER_PASSTHROUGH_FB, XrCompositionLayerBaseHeader,
    XrCompositionLayerPassthroughFB, XrPassthroughFB, XrPassthroughLayerFB, XrSession,
};
use crate::runtime::{OpenXrError, OpenXrRuntime};

/// Active passthrough backend for the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassthroughMode {
    /// Headset does not offer passthrough; stays in opaque dark void.
    Unsupported,
    /// Uses `XR_FB_passthrough` underlay layer (Meta Quest 3 / 3S).
    FbLayer,
    /// Uses `XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND` (Valve Steam Frame / Android XR).
    AlphaBlend,
}

/// Owns `XR_FB_passthrough` handles when active and tears them down cleanly on exit.
#[derive(Debug)]
pub struct PassthroughController {
    mode: PassthroughMode,
    enabled: bool,
    passthrough: XrPassthroughFB,
    layer_handle: XrPassthroughLayerFB,
    composition_layer: Option<XrCompositionLayerPassthroughFB>,
}

impl PassthroughController {
    pub fn new(fb_passthrough_supported: bool, alpha_blend_supported: bool) -> Self {
        let mode = if fb_passthrough_supported {
            PassthroughMode::FbLayer
        } else if alpha_blend_supported {
            PassthroughMode::AlphaBlend
        } else {
            PassthroughMode::Unsupported
        };
        Self {
            mode,
            enabled: false,
            passthrough: XR_NULL_HANDLE,
            layer_handle: XR_NULL_HANDLE,
            composition_layer: None,
        }
    }

    pub fn mode(&self) -> PassthroughMode {
        self.mode
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Turns room passthrough on or off. Lazily creates `XR_FB_passthrough` handles on first
    /// enable so sessions that stay in dark void allocate zero passthrough layers.
    pub fn set_enabled<R: OpenXrRuntime>(
        &mut self,
        runtime: &mut R,
        session: XrSession,
        want: bool,
    ) -> Result<bool, OpenXrError> {
        if self.mode == PassthroughMode::Unsupported {
            self.enabled = false;
            return Ok(false);
        }
        if want == self.enabled {
            return Ok(self.enabled);
        }
        match self.mode {
            PassthroughMode::Unsupported => Ok(false),
            PassthroughMode::AlphaBlend => {
                self.enabled = want;
                Ok(self.enabled)
            }
            PassthroughMode::FbLayer => {
                if want {
                    if self.passthrough == XR_NULL_HANDLE {
                        let (pt, layer) = runtime.create_passthrough_fb(session)?;
                        self.passthrough = pt;
                        self.layer_handle = layer;
                        self.composition_layer = Some(XrCompositionLayerPassthroughFB {
                            ty: XR_TYPE_COMPOSITION_LAYER_PASSTHROUGH_FB,
                            next: std::ptr::null(),
                            flags: XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT,
                            space: XR_NULL_HANDLE,
                            layer_handle: layer,
                        });
                    } else {
                        runtime.start_passthrough_fb(self.passthrough)?;
                    }
                    self.enabled = true;
                } else {
                    if self.passthrough != XR_NULL_HANDLE {
                        let _ = runtime.pause_passthrough_fb(self.passthrough);
                    }
                    self.enabled = false;
                }
                Ok(self.enabled)
            }
        }
    }

    /// Returns the underlay passthrough layer pointer to place at layer index 0 before the screen
    /// layer in `xrEndFrame`, or `None` if passthrough is off or uses `ALPHA_BLEND`.
    pub fn underlay_header(&self) -> Option<*const XrCompositionLayerBaseHeader> {
        if !self.enabled || self.mode != PassthroughMode::FbLayer {
            return None;
        }
        self.composition_layer
            .as_ref()
            .map(|layer| std::ptr::from_ref(layer).cast())
    }

    /// Whether `xrEndFrame` should submit `XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND`.
    pub fn wants_alpha_blend_mode(&self) -> bool {
        self.enabled && self.mode == PassthroughMode::AlphaBlend
    }

    /// Destroys the passthrough layer and handle in reverse creation order.
    pub fn destroy<R: OpenXrRuntime>(&mut self, runtime: &mut R) {
        self.enabled = false;
        self.composition_layer = None;
        if self.layer_handle != XR_NULL_HANDLE || self.passthrough != XR_NULL_HANDLE {
            runtime.destroy_passthrough_fb(self.passthrough, self.layer_handle);
            self.layer_handle = XR_NULL_HANDLE;
            self.passthrough = XR_NULL_HANDLE;
        }
    }
}
