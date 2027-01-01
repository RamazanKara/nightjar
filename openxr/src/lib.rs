//! Opt-in OpenXR virtual screen layer for standalone headsets (Meta Quest 3/3S and Valve Steam Frame).
//!
//! Creates an `XR_KHR_android_surface_swapchain` backed by an Android `Surface` that Nightjar's
//! existing `MediaCodecDecoderRenderer` decodes into directly (zero extra GPU copy), and submits
//! it to the headset compositor as an `XrCompositionLayerQuad` or `XrCompositionLayerCylinderKHR`.
//!
//! This crate lives in its own Cargo workspace so normal Android, desktop, and Apple builds pay
//! zero compile time and never link it.

pub mod abi;
pub mod gles_fallback;
pub mod probe;
pub mod runtime;
pub mod screen;
pub mod session;

#[cfg(any(feature = "android-jni", target_os = "android", test))]
pub mod jni;

#[cfg(test)]
mod fake;

pub use gles_fallback::{GlesSwapchainFallback, choose_gles_swapchain_format};
pub use probe::{ProbeExtensions, ProbeReport, VideoPathRecommendation, run_probe};
pub use runtime::{DynamicOpenXrRuntime, OpenXrError, OpenXrRuntime};
pub use screen::{
    BlendMode, CylinderParams, LockMode, QuadParams, RayHit, ScreenConfig, ScreenLayer,
    ScreenShape, Vec3,
};
pub use session::{
    AndroidInit, FrameOutcome, NegotiatedExtensions, OpenXrScreenSession, SessionConfig,
    SessionLifecycle, VideoSurfacePath,
};
