//! Opt-in OpenXR virtual screen layer for standalone headsets (Meta Quest 3/3S and Valve Steam Frame).
//!
//! Creates an `XR_KHR_android_surface_swapchain` backed by an Android `Surface` that Nightjar's
//! existing `MediaCodecDecoderRenderer` decodes into directly (zero extra GPU copy), and submits
//! it to the headset compositor as an `XrCompositionLayerQuad` or `XrCompositionLayerCylinderKHR`.
//!
//! This crate lives in its own Cargo workspace so normal Android, desktop, and Apple builds pay
//! zero compile time and never link it.

pub mod abi;
pub mod actions;
pub mod bar;
pub mod gles_fallback;
pub mod input;
pub mod passthrough;
pub mod probe;
pub mod rate;
pub mod runtime;
pub mod screen;
pub mod session;

#[cfg(any(feature = "android-jni", target_os = "android", test))]
pub mod jni;

#[cfg(test)]
mod fake;

pub use actions::{HeadsetActions, rotate_forward, yaw_from_quaternion};
pub use bar::{
    BarAction, BarOutcome, HeadsetRoute, apply_bar_action, bar_layer_config, hit_test_bar,
};
pub use gles_fallback::{GlesSwapchainFallback, choose_gles_swapchain_format};
pub use input::{
    AutoInputContext, AutoInputResult, ControllerHand, GamepadState, HeadsetInputRouter, InputMode,
    InputSource, InputTarget, PointerState,
};
pub use passthrough::{PassthroughController, PassthroughMode};
pub use probe::{
    ProbeExtensions, ProbeReport, VideoPathRecommendation, run_probe, run_probe_with_wait,
};
pub use rate::{DisplayRateGuard, rate_for_stream, rate_offered, rate_step_down};
pub use runtime::{DynamicOpenXrRuntime, OpenXrError, OpenXrRuntime};
pub use screen::{
    BlendMode, CylinderParams, LockMode, QuadParams, RayHit, ScreenConfig, ScreenLayer,
    ScreenShape, Vec3,
};
pub use session::{
    AndroidInit, FrameOutcome, NegotiatedExtensions, OpenXrScreenSession, PacingWaitPoint,
    PresentationPhase, SessionConfig, SessionLifecycle, SurfaceRefHooks, TickAction,
    VideoSurfacePath,
};
