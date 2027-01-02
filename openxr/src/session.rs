//! OpenXR screen session lifecycle: extension negotiation, MediaCodec `Surface` swapchain
//! ownership, event polling, and per-frame quad/cylinder layer submission.

use crate::abi::*;
use crate::actions::{HeadsetActions, yaw_from_quaternion};
use crate::bar::{BarAction, BarOutcome, apply_bar_action, bar_layer_config};
use crate::gles_fallback::GlesSwapchainFallback;
use crate::input::{
    AutoInputContext, AutoInputResult, ControllerHand, HeadsetInputRouter, InputMode, InputTarget,
};
use crate::passthrough::{PassthroughController, PassthroughMode};
use crate::rate::DisplayRateGuard;
use crate::runtime::{OpenXrError, OpenXrRuntime};
use crate::screen::{BlendMode, LockMode, ScreenConfig, ScreenLayer};
use std::ffi::c_void;
use std::time::Instant;

/// Android JVM, application context (for process-global `xrInitializeLoaderKHR`), and Activity
/// global reference (for `XR_KHR_android_create_instance`).
#[derive(Clone, Copy, Debug)]
pub struct AndroidInit {
    pub application_vm: *mut c_void,
    pub loader_context: *mut c_void,
    pub activity: *mut c_void,
}

/// Optional lifecycle hooks for promoting raw `xrCreateSwapchainAndroidSurfaceKHR` local `jobject`
/// references to JNI global references and deleting them when the swapchain is destroyed.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceRefHooks {
    pub vm: *mut c_void,
    pub promote_global: fn(vm: *mut c_void, raw_local: *mut c_void) -> *mut c_void,
    pub release_global: fn(vm: *mut c_void, global_ref: *mut c_void),
}

/// Configuration used to open an [`OpenXrScreenSession`].
#[derive(Clone, Copy, Debug)]
pub struct SessionConfig {
    pub app_name: &'static str,
    pub screen: ScreenConfig,
    pub android: Option<AndroidInit>,
    pub surface_hooks: Option<SurfaceRefHooks>,
    /// Optional graphics binding struct pointer chained into `XrSessionCreateInfo.next`
    /// (e.g., `XrGraphicsBindingOpenGLESAndroidKHR` or `XrGraphicsBindingEGLMNDX`).
    pub graphics_binding_next: *const c_void,
    /// Allows `XR_MND_headless` fallback when no graphics binding is supplied (desktop Monado tests).
    pub allow_headless: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            app_name: "Nightjar",
            screen: ScreenConfig::default(),
            android: None,
            surface_hooks: None,
            graphics_binding_next: std::ptr::null(),
            allow_headless: false,
        }
    }
}

/// Which video swapchain path the session negotiated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoSurfacePath {
    /// Zero-copy `XR_KHR_android_surface_swapchain` (`MediaCodec` -> OpenXR `Surface`).
    DirectAndroidSurface,
    /// `SurfaceTexture` (GLES OES) blitted into a standard OpenXR GLES swapchain (Steam Frame / Lepton).
    GlesSurfaceTextureFallback,
    /// Headless OpenXR session (`XR_MND_headless`, no swapchain textures; desktop simulator tests only).
    HeadlessSimulated,
}

/// Explicit wait points along the headset frame pipeline (no extra copy or hidden frame queue).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacingWaitPoint {
    /// 1. Network packet arrival and depacketization in `nightjar-core` / `NvConnection`.
    NetworkAndDepacketize,
    /// 2. Hardware `MediaCodec` decode into the OpenXR swapchain surface (`DirectAndroidSurface`)
    ///    or external OES `SurfaceTexture` (`GlesSurfaceTextureFallback`), paced by Nightjar's
    ///    existing `MediaCodecDecoderRenderer` pacing policy.
    MediaCodecDecode,
    /// 3. Fallback-only single GPU OES->2D blit inside `xrWaitFrame`..`xrEndFrame` (zero CPU copy).
    GlesFallbackBlit,
    /// 4. OpenXR compositor `xrWaitFrame` pacing fence and optical scanout at `predictedDisplayTime`.
    OpenXrWaitFrameAndScanout,
}

/// Presentation phase for zero-black-gap switching between real Nightjar pages (`VirtualDisplay` +
/// `Presentation`) and the live game stream (`MediaCodec`) on the same curved virtual screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PresentationPhase {
    /// Displaying real Nightjar UI (`VirtualDisplay` + `Presentation`) on the virtual screen.
    UiPage,
    /// Stream decoder is warming up on `stream_swapchain`; keep presenting the UI layer until the
    /// first decoded video frame lands (`notify_stream_frame_ready`), preventing any black gap.
    SwitchingToStream,
    /// Live PC game stream presented directly on the virtual screen (default for Big Screen).
    #[default]
    LiveStream,
    /// Control Center or real Nightjar sheet composited directly over the live stream without
    /// detaching `MediaCodec` or dropping video frames.
    StreamWithUiOverlay,
    /// Returning from live stream to a full-screen Nightjar page; keep presenting the last stream
    /// frame until `notify_ui_frame_ready` fires, preventing any black gap.
    SwitchingToUi,
}

/// Extensions discovered and enabled on the active OpenXR instance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NegotiatedExtensions {
    pub android_surface_swapchain: bool,
    pub fb_android_surface_swapchain_create: bool,
    pub opengl_es_enable: bool,
    pub mndx_egl_enable: bool,
    pub mnd_headless: bool,
    pub android_create_instance: bool,
    pub composition_layer_cylinder: bool,
    pub fb_passthrough: bool,
    pub fb_display_refresh_rate: bool,
    pub ext_hand_tracking: bool,
    pub fb_hand_tracking_aim: bool,
    pub alpha_blend_supported: bool,
}

/// High-level session lifecycle state derived from `XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionLifecycle {
    Idle,
    /// Running in background / waking; `should_render` is typically false and input is inactive.
    Synchronized,
    /// System menu / Horizon OS / SteamVR dashboard is on top: keep submitting frames so the
    /// virtual screen stays visible behind the menu, but suppress app input forwarding.
    Visible,
    /// Interactive session: rendering and routing headset controllers/hands.
    Focused,
    /// Headset sleep or leaving the VR activity: `xrEndSession` called; caller detaches/flushes
    /// `MediaCodec` cleanly while preserving screen layout and passthrough settings for resume.
    Stopping,
    /// Runtime reported `LOSS_PENDING` / `INSTANCE_LOSS_PENDING` or `XR_ERROR_SESSION_LOST`.
    LossPending,
    /// Runtime requested clean exit back to the headset's 2D system panel.
    Exiting,
}

impl SessionLifecycle {
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Synchronized | Self::Visible | Self::Focused)
    }

    /// True only when our app has interactive focus (false when a system menu is on top).
    pub const fn accepts_input(self) -> bool {
        matches!(self, Self::Focused)
    }
}

/// Outcome of [`OpenXrScreenSession::begin_tick`] (C3: split wait/begin from draw/end).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickAction {
    /// Session is `Idle` or `Stopping`; caller should sleep ~10 ms (zero busy-spin) and skip draw.
    NotRunning,
    /// `xrWaitFrame` + `xrBeginFrame` succeeded; caller draws only if `should_render` is true and
    /// a fresh video/UI/bar image arrived, then calls [`OpenXrScreenSession::end_tick`].
    Render {
        should_render: bool,
        predicted_display_time: XrTime,
        predicted_display_period: XrDuration,
    },
    SessionLost,
    Exited,
}

/// Outcome of one [`OpenXrScreenSession::tick_frame`] step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameOutcome {
    /// Session is not yet running (`Idle` / `Stopping`); no OpenXR frame was waited on.
    NotRunning,
    /// Runtime reported `should_render == XR_FALSE`; ended frame with zero layers.
    SkippedRender { predicted_display_time: XrTime },
    /// Submitted the active quad or cylinder composition layer(s) to the compositor.
    Submitted {
        predicted_display_time: XrTime,
        predicted_display_period: XrDuration,
        is_cylinder: bool,
        phase: PresentationPhase,
        layer_count: u8,
    },
    /// Runtime lost the session (`LOSS_PENDING` / `XR_ERROR_SESSION_LOST`); exit cleanly to 2D.
    SessionLost,
    /// Runtime requested exit cleanly back to the 2D system panel.
    Exited,
}

enum SwapchainBacking {
    DirectAndroid {
        swapchain: XrSwapchain,
        surface: *mut c_void,
    },
    GlesFallback(GlesSwapchainFallback),
    Headless,
}

impl SwapchainBacking {
    fn swapchain(&self) -> XrSwapchain {
        match self {
            Self::DirectAndroid { swapchain, .. } => *swapchain,
            Self::GlesFallback(fb) => fb.swapchain(),
            Self::Headless => XR_NULL_HANDLE,
        }
    }

    fn surface_ptr(&self) -> *mut c_void {
        match self {
            Self::DirectAndroid { surface, .. } => *surface,
            Self::GlesFallback(_) | Self::Headless => std::ptr::null_mut(),
        }
    }

    fn path(&self) -> VideoSurfacePath {
        match self {
            Self::DirectAndroid { .. } => VideoSurfacePath::DirectAndroidSurface,
            Self::GlesFallback(_) => VideoSurfacePath::GlesSurfaceTextureFallback,
            Self::Headless => VideoSurfacePath::HeadlessSimulated,
        }
    }

    fn destroy<R: OpenXrRuntime>(self, runtime: &mut R, hooks: Option<SurfaceRefHooks>) {
        match self {
            Self::DirectAndroid { swapchain, surface } => {
                runtime.destroy_swapchain(swapchain);
                if let Some(h) = hooks
                    && !surface.is_null()
                {
                    (h.release_global)(h.vm, surface);
                }
            }
            Self::GlesFallback(fb) => fb.destroy(runtime),
            Self::Headless => {}
        }
    }
}

/// Owns an OpenXR instance, session, reference spaces, stream swapchain, optional UI swapchain
/// (`VirtualDisplay` + `Presentation`), and lifecycle state machine.
pub struct OpenXrScreenSession<R: OpenXrRuntime> {
    runtime: R,
    instance: XrInstance,
    runtime_name: String,
    runtime_version: XrVersion,
    system_id: XrSystemId,
    session: XrSession,
    local_space: XrSpace,
    view_space: XrSpace,
    backing: Option<SwapchainBacking>,
    ui_backing: Option<SwapchainBacking>,
    bar_backing: Option<SwapchainBacking>,
    bar_width: u32,
    bar_height: u32,
    bar_visible: bool,
    bar_hovered: Option<BarAction>,
    actions: Option<HeadsetActions>,
    surface_hooks: Option<SurfaceRefHooks>,
    ui_width: u32,
    ui_height: u32,
    swapchain_width: u32,
    swapchain_height: u32,
    extensions: NegotiatedExtensions,
    screen: ScreenConfig,
    phase: PresentationPhase,
    stream_frame_ready: bool,
    ui_frame_ready: bool,
    rate_guard: DisplayRateGuard,
    desired_stream_fps: Option<f32>,
    desired_passthrough: bool,
    passthrough: PassthroughController,
    input_router: HeadsetInputRouter,
    session_state: i32,
    session_running: bool,
    had_stopping: bool,
    stopping_pending: bool,
    needs_stream_rebind: bool,
    resume_count: u32,
    recenter_events: u32,
    pending_space_reset_time: Option<XrTime>,
    last_display_time: XrTime,
    last_display_period: XrDuration,
    last_frame_instant: Option<Instant>,
    frames_submitted: u64,
    frames_late: u64,
    in_frame: bool,
    loss_pending: bool,
    exiting: bool,
}

impl<R: OpenXrRuntime> OpenXrScreenSession<R> {
    /// Opens an OpenXR session and creates the `XR_KHR_android_surface_swapchain` backing
    /// Nightjar's video `Surface`.
    pub fn open(mut runtime: R, config: SessionConfig) -> Result<Self, OpenXrError> {
        let screen = config.screen.sanitized();
        if let Some(android) = config.android {
            if android.application_vm.is_null()
                || android.loader_context.is_null()
                || android.activity.is_null()
            {
                return Err(OpenXrError::InvalidConfig(
                    "Android JavaVM, loader Context, and Activity must be non-null",
                ));
            }
            runtime.initialize_loader_android(android.application_vm, android.loader_context)?;
        }

        let available = runtime.enumerate_instance_extensions()?;
        let has = |name: &str| available.iter().any(|ext| ext == name);

        let android_surface_swapchain = has(XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT);
        let opengl_es_enable = has(XR_KHR_OPENGL_ES_ENABLE_EXT);
        let mndx_egl_enable =
            opengl_es_enable && config.android.is_none() && has(XR_MNDX_EGL_ENABLE_EXT);
        let mnd_headless = config.allow_headless
            && config.graphics_binding_next.is_null()
            && has(XR_MND_HEADLESS_EXT);
        if !android_surface_swapchain && !opengl_es_enable && !mnd_headless {
            return Err(OpenXrError::ExtensionMissing(
                XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT,
            ));
        }

        let mut enabled: Vec<&str> = Vec::new();
        if android_surface_swapchain {
            enabled.push(XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT);
        }
        if opengl_es_enable && !mnd_headless {
            enabled.push(XR_KHR_OPENGL_ES_ENABLE_EXT);
        }
        if mndx_egl_enable && !mnd_headless {
            enabled.push(XR_MNDX_EGL_ENABLE_EXT);
        }
        if mnd_headless {
            enabled.push(XR_MND_HEADLESS_EXT);
        }
        let fb_android_surface_swapchain_create =
            android_surface_swapchain && has(XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT);
        if fb_android_surface_swapchain_create {
            enabled.push(XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT);
        }
        let android_create_instance =
            config.android.is_some() && has(XR_KHR_ANDROID_CREATE_INSTANCE_EXT);
        if android_create_instance {
            enabled.push(XR_KHR_ANDROID_CREATE_INSTANCE_EXT);
        }
        let composition_layer_cylinder = has(XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT);
        if composition_layer_cylinder {
            enabled.push(XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT);
        }
        let fb_passthrough = has(XR_FB_PASSTHROUGH_EXT);
        if fb_passthrough {
            enabled.push(XR_FB_PASSTHROUGH_EXT);
        }
        let fb_display_refresh_rate = has(XR_FB_DISPLAY_REFRESH_RATE_EXT);
        if fb_display_refresh_rate {
            enabled.push(XR_FB_DISPLAY_REFRESH_RATE_EXT);
        }
        // M5: Only mark extensions enabled when they are actually passed to xrCreateInstance.
        let mut extensions = NegotiatedExtensions {
            android_surface_swapchain,
            fb_android_surface_swapchain_create,
            opengl_es_enable: opengl_es_enable && !mnd_headless,
            mndx_egl_enable: mndx_egl_enable && !mnd_headless,
            mnd_headless,
            android_create_instance,
            composition_layer_cylinder,
            fb_passthrough,
            fb_display_refresh_rate,
            ext_hand_tracking: false,
            fb_hand_tracking_aim: false,
            alpha_blend_supported: false,
        };
        // M2: Omit SYNCHRONOUS_BIT_FB on live video swapchains so late frames drop cleanly rather
        // than backpressuring MediaCodec or holding on mismatched timestamps.
        let fb_surface_flags: Option<XrAndroidSurfaceSwapchainFlagsFB> = None;

        let android_pair = if android_create_instance {
            config.android.map(|a| (a.application_vm, a.activity))
        } else {
            None
        };

        let instance = runtime.create_instance(config.app_name, &enabled, android_pair)?;
        let (runtime_name, runtime_version) = runtime
            .get_instance_properties(instance)
            .unwrap_or_else(|_| ("unknown".into(), 0));

        let setup_res = (|| -> Result<
            (
                XrSystemId,
                XrSession,
                XrSpace,
                XrSpace,
                SwapchainBacking,
                bool,
            ),
            OpenXrError,
        > {
            let system_id = runtime.get_hmd_system(instance)?;
            if extensions.opengl_es_enable {
                // Spec requires xrGetOpenGLESGraphicsRequirementsKHR before xrCreateSession.
                runtime.get_gles_graphics_requirements(instance, system_id)?;
            }
            let alpha_blend_supported = runtime
                .enumerate_environment_blend_modes(instance, system_id)
                .map(|modes| modes.contains(&XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND))
                .unwrap_or(false);
            let session =
                runtime.create_session(instance, system_id, config.graphics_binding_next)?;
            let local_space =
                match runtime.create_reference_space(session, XR_REFERENCE_SPACE_TYPE_LOCAL) {
                    Ok(s) => s,
                    Err(e) => {
                        runtime.destroy_session(session);
                        return Err(e);
                    }
                };
            let view_space =
                match runtime.create_reference_space(session, XR_REFERENCE_SPACE_TYPE_VIEW) {
                    Ok(s) => s,
                    Err(e) => {
                        runtime.destroy_space(local_space);
                        runtime.destroy_session(session);
                        return Err(e);
                    }
                };
            let backing = if mnd_headless {
                SwapchainBacking::Headless
            } else if android_surface_swapchain {
                match runtime.create_android_surface_swapchain(
                    session,
                    screen.video_width,
                    screen.video_height,
                    fb_surface_flags,
                ) {
                    Ok((swapchain, raw_surface)) => {
                        let surface = if let Some(h) = config.surface_hooks {
                            (h.promote_global)(h.vm, raw_surface)
                        } else {
                            raw_surface
                        };
                        if surface.is_null() {
                            runtime.destroy_swapchain(swapchain);
                            runtime.destroy_space(view_space);
                            runtime.destroy_space(local_space);
                            runtime.destroy_session(session);
                            return Err(OpenXrError::NullSurface);
                        }
                        SwapchainBacking::DirectAndroid { swapchain, surface }
                    }
                    Err(_) if extensions.opengl_es_enable => {
                        match GlesSwapchainFallback::create(
                            &mut runtime,
                            session,
                            screen.video_width,
                            screen.video_height,
                        ) {
                            Ok(fb) => SwapchainBacking::GlesFallback(fb),
                            Err(fb_err) => {
                                runtime.destroy_space(view_space);
                                runtime.destroy_space(local_space);
                                runtime.destroy_session(session);
                                return Err(fb_err);
                            }
                        }
                    }
                    Err(e) => {
                        runtime.destroy_space(view_space);
                        runtime.destroy_space(local_space);
                        runtime.destroy_session(session);
                        return Err(e);
                    }
                }
            } else {
                match GlesSwapchainFallback::create(
                    &mut runtime,
                    session,
                    screen.video_width,
                    screen.video_height,
                ) {
                    Ok(fb) => SwapchainBacking::GlesFallback(fb),
                    Err(e) => {
                        runtime.destroy_space(view_space);
                        runtime.destroy_space(local_space);
                        runtime.destroy_session(session);
                        return Err(e);
                    }
                }
            };
            Ok((
                system_id,
                session,
                local_space,
                view_space,
                backing,
                alpha_blend_supported,
            ))
        })();

        let (system_id, session, local_space, view_space, backing, alpha_blend_supported) =
            match setup_res {
                Ok(v) => v,
                Err(e) => {
                    runtime.destroy_instance(instance);
                    return Err(e);
                }
            };
        extensions.alpha_blend_supported = alpha_blend_supported;

        // C6: Attach real OpenXR action sets (Quest Touch, Steam Frame, KHR Simple).
        let actions = HeadsetActions::create_and_attach(&mut runtime, instance, session).ok();

        // H3: Do not probe/request XR_FB_display_refresh_rate in IDLE; probe & apply on READY
        // right after xrBeginSession.
        let rate_guard = DisplayRateGuard::default();
        let passthrough =
            PassthroughController::new(extensions.fb_passthrough, extensions.alpha_blend_supported);

        Ok(Self {
            runtime,
            instance,
            runtime_name,
            runtime_version,
            system_id,
            session,
            local_space,
            view_space,
            backing: Some(backing),
            ui_backing: None,
            bar_backing: None,
            bar_width: 0,
            bar_height: 0,
            bar_visible: true,
            bar_hovered: None,
            actions,
            surface_hooks: config.surface_hooks,
            ui_width: 0,
            ui_height: 0,
            swapchain_width: screen.video_width,
            swapchain_height: screen.video_height,
            extensions,
            screen,
            phase: PresentationPhase::LiveStream,
            stream_frame_ready: false,
            ui_frame_ready: false,
            rate_guard,
            desired_stream_fps: None,
            desired_passthrough: false,
            passthrough,
            input_router: HeadsetInputRouter::default(),
            session_state: XR_SESSION_STATE_IDLE,
            session_running: false,
            had_stopping: false,
            stopping_pending: false,
            needs_stream_rebind: false,
            resume_count: 0,
            recenter_events: 0,
            pending_space_reset_time: None,
            last_display_time: 0,
            last_display_period: 0,
            last_frame_instant: None,
            frames_submitted: 0,
            frames_late: 0,
            in_frame: false,
            loss_pending: false,
            exiting: false,
        })
    }

    /// Raw Android `Surface` (`jobject`) created by `xrCreateSwapchainAndroidSurfaceKHR`, or null
    /// when running in [`VideoSurfacePath::GlesSurfaceTextureFallback`] mode.
    pub fn surface_ptr(&self) -> *mut c_void {
        self.backing
            .as_ref()
            .map_or(std::ptr::null_mut(), SwapchainBacking::surface_ptr)
    }

    /// Which video swapchain path is active (`DirectAndroidSurface` vs `GlesSurfaceTextureFallback`).
    pub fn video_surface_path(&self) -> VideoSurfacePath {
        self.backing.as_ref().map_or(
            VideoSurfacePath::DirectAndroidSurface,
            SwapchainBacking::path,
        )
    }

    pub fn runtime_name(&self) -> &str {
        &self.runtime_name
    }

    pub fn runtime_version(&self) -> XrVersion {
        self.runtime_version
    }

    pub fn system_id(&self) -> XrSystemId {
        self.system_id
    }

    pub fn swapchain(&self) -> XrSwapchain {
        self.backing
            .as_ref()
            .map_or(XR_NULL_HANDLE, SwapchainBacking::swapchain)
    }

    pub fn ui_swapchain(&self) -> XrSwapchain {
        self.ui_backing
            .as_ref()
            .map_or(XR_NULL_HANDLE, SwapchainBacking::swapchain)
    }

    pub fn ui_surface_ptr(&self) -> *mut c_void {
        self.ui_backing
            .as_ref()
            .map_or(std::ptr::null_mut(), SwapchainBacking::surface_ptr)
    }

    /// Ensures a dedicated swapchain exists for real Nightjar UI (`VirtualDisplay` +
    /// `Presentation`) so switching between pages, Control Center, and live streams never detaches
    /// `MediaCodec` or causes a black gap.
    pub fn ensure_ui_swapchain(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<*mut c_void, OpenXrError> {
        let width = width.max(1);
        let height = height.max(1);
        if self.ui_backing.is_some() && self.ui_width == width && self.ui_height == height {
            return Ok(self.ui_surface_ptr());
        }
        let next = self.create_swapchain_backing(width, height)?;
        if let Some(old) = self.ui_backing.replace(next) {
            old.destroy(&mut self.runtime, self.surface_hooks);
        }
        self.ui_width = width;
        self.ui_height = height;
        self.ui_frame_ready = false;
        Ok(self.ui_surface_ptr())
    }

    /// Returns `true` when the active GLES fallback swapchain uses `GL_SRGB8_ALPHA8` so the
    /// shader applies exact `sRGB -> Linear` conversion before writing to the sRGB FBO (C4).
    pub fn is_srgb_swapchain(&self) -> bool {
        matches!(
            self.backing.as_ref(),
            Some(SwapchainBacking::GlesFallback(fb)) if fb.format() == GL_SRGB8_ALPHA8
        )
    }

    /// Releases the idle UI swapchain to free GPU memory on low-memory events (H7).
    pub fn release_ui_swapchain(&mut self) {
        if let Some(old) = self.ui_backing.take() {
            old.destroy(&mut self.runtime, self.surface_hooks);
        }
        self.ui_width = 0;
        self.ui_height = 0;
        self.ui_frame_ready = false;
    }

    /// Ensures the small slim-bar swapchain (`width x height`, e.g. 768x96) for the drawn
    /// 6-button bar beneath the virtual screen.
    pub fn ensure_bar_swapchain(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<*mut c_void, OpenXrError> {
        let width = width.max(1);
        let height = height.max(1);
        if self.bar_backing.is_some() && self.bar_width == width && self.bar_height == height {
            return Ok(self.bar_surface_ptr());
        }
        let next = self.create_swapchain_backing(width, height)?;
        if let Some(old) = self.bar_backing.replace(next) {
            old.destroy(&mut self.runtime, self.surface_hooks);
        }
        self.bar_width = width;
        self.bar_height = height;
        Ok(self.bar_surface_ptr())
    }

    pub fn bar_surface_ptr(&self) -> *mut c_void {
        self.bar_backing
            .as_ref()
            .map_or(std::ptr::null_mut(), SwapchainBacking::surface_ptr)
    }

    pub fn bar_swapchain(&self) -> XrSwapchain {
        self.bar_backing
            .as_ref()
            .map_or(XR_NULL_HANDLE, SwapchainBacking::swapchain)
    }

    pub fn acquire_bar_fallback_texture(&mut self) -> Result<u32, OpenXrError> {
        match self.bar_backing.as_mut() {
            Some(SwapchainBacking::GlesFallback(fb)) => fb.acquire_texture(&mut self.runtime),
            _ => Ok(0),
        }
    }

    pub fn release_bar_fallback_texture(&mut self) -> Result<(), OpenXrError> {
        match self.bar_backing.as_mut() {
            Some(SwapchainBacking::GlesFallback(fb)) => fb.release_texture(&mut self.runtime),
            _ => Ok(()),
        }
    }

    pub fn set_bar_visible(&mut self, visible: bool) {
        self.bar_visible = visible;
    }

    pub fn bar_hovered(&self) -> Option<BarAction> {
        self.bar_hovered
    }

    pub fn frames_late(&self) -> u64 {
        self.frames_late
    }

    pub fn predicted_display_period_ns(&self) -> XrDuration {
        self.last_display_period
    }

    /// Sticky `STOPPING` flag consumed once by the caller so `STOPPING -> IDLE` in one
    /// `poll_events()` drain is never swallowed (C7).
    pub fn take_stopping_event(&mut self) -> bool {
        std::mem::take(&mut self.stopping_pending)
    }

    fn create_swapchain_backing(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<SwapchainBacking, OpenXrError> {
        match self.video_surface_path() {
            VideoSurfacePath::DirectAndroidSurface => {
                // M2: Non-blocking video swapchain (omit SYNCHRONOUS_BIT_FB).
                let (swapchain, raw_surface) = self.runtime.create_android_surface_swapchain(
                    self.session,
                    width,
                    height,
                    None,
                )?;
                let surface = if let Some(h) = self.surface_hooks {
                    (h.promote_global)(h.vm, raw_surface)
                } else {
                    raw_surface
                };
                if surface.is_null() {
                    self.runtime.destroy_swapchain(swapchain);
                    return Err(OpenXrError::NullSurface);
                }
                Ok(SwapchainBacking::DirectAndroid { swapchain, surface })
            }
            VideoSurfacePath::GlesSurfaceTextureFallback => Ok(SwapchainBacking::GlesFallback(
                GlesSwapchainFallback::create(&mut self.runtime, self.session, width, height)?,
            )),
            VideoSurfacePath::HeadlessSimulated => Ok(SwapchainBacking::Headless),
        }
    }

    /// Acquires the next OpenGL ES texture ID in `GlesSurfaceTextureFallback` mode.
    /// Returns `Ok(0)` in `DirectAndroidSurface` mode (no GL blit required).
    pub fn acquire_fallback_texture(&mut self) -> Result<u32, OpenXrError> {
        match self.backing.as_mut() {
            Some(SwapchainBacking::GlesFallback(fb)) => fb.acquire_texture(&mut self.runtime),
            _ => Ok(0),
        }
    }

    /// Releases the previously acquired OpenGL ES swapchain image before `tick_frame`.
    pub fn release_fallback_texture(&mut self) -> Result<(), OpenXrError> {
        match self.backing.as_mut() {
            Some(SwapchainBacking::GlesFallback(fb)) => fb.release_texture(&mut self.runtime),
            _ => Ok(()),
        }
    }

    /// Acquires the next OpenGL ES texture ID for the UI swapchain in GLES fallback mode.
    pub fn acquire_ui_fallback_texture(&mut self) -> Result<u32, OpenXrError> {
        match self.ui_backing.as_mut() {
            Some(SwapchainBacking::GlesFallback(fb)) => fb.acquire_texture(&mut self.runtime),
            _ => Ok(0),
        }
    }

    /// Releases the previously acquired UI swapchain image before `tick_frame`.
    pub fn release_ui_fallback_texture(&mut self) -> Result<(), OpenXrError> {
        match self.ui_backing.as_mut() {
            Some(SwapchainBacking::GlesFallback(fb)) => fb.release_texture(&mut self.runtime),
            _ => Ok(()),
        }
    }

    pub fn negotiated_extensions(&self) -> NegotiatedExtensions {
        self.extensions
    }

    /// Enumerates raw OpenXR swapchain pixel formats offered by the active runtime.
    pub fn enumerate_swapchain_formats(&self) -> Result<Vec<i64>, OpenXrError> {
        self.runtime.enumerate_swapchain_formats(self.session)
    }

    pub fn screen(&self) -> ScreenConfig {
        self.screen
    }

    pub fn presentation_phase(&self) -> PresentationPhase {
        self.phase
    }

    /// Starts showing a real Nightjar UI page (`VirtualDisplay` + `Presentation`). If currently
    /// streaming, keeps presenting the last stream frame until [`Self::notify_ui_frame_ready`]
    /// arrives so there is never a black gap.
    pub fn begin_switch_to_ui(&mut self) {
        self.ui_frame_ready = false;
        self.phase = match self.phase {
            PresentationPhase::LiveStream | PresentationPhase::StreamWithUiOverlay => {
                PresentationPhase::SwitchingToUi
            }
            _ => PresentationPhase::UiPage,
        };
    }

    /// Starts switching from a Nightjar UI page to a live game stream. Keeps presenting the UI
    /// page until [`Self::notify_stream_frame_ready`] fires so there is never a black gap.
    pub fn begin_switch_to_stream(&mut self) {
        self.stream_frame_ready = false;
        self.phase = if self.ui_backing.is_some()
            && matches!(
                self.phase,
                PresentationPhase::UiPage | PresentationPhase::SwitchingToUi
            ) {
            PresentationPhase::SwitchingToStream
        } else {
            PresentationPhase::LiveStream
        };
    }

    /// Marks that `MediaCodecDecoderRenderer` has rendered its first decoded video frame into
    /// the stream swapchain; atomically completes `SwitchingToStream -> LiveStream`.
    pub fn notify_stream_frame_ready(&mut self) {
        self.stream_frame_ready = true;
        if self.phase == PresentationPhase::SwitchingToStream {
            self.phase = PresentationPhase::LiveStream;
        }
    }

    /// Marks that `OpenXrVirtualDisplayHost` has drawn a Nightjar UI frame into `ui_backing`;
    /// atomically completes `SwitchingToUi -> UiPage`.
    pub fn notify_ui_frame_ready(&mut self) {
        self.ui_frame_ready = true;
        if self.phase == PresentationPhase::SwitchingToUi {
            self.phase = PresentationPhase::UiPage;
        }
    }

    /// Shows or hides Control Center / real Nightjar overlay directly on top of the live stream
    /// without detaching `MediaCodec` or causing a black gap.
    pub fn set_ui_overlay_visible(&mut self, visible: bool) {
        if visible {
            if matches!(
                self.phase,
                PresentationPhase::LiveStream | PresentationPhase::SwitchingToStream
            ) {
                self.phase = PresentationPhase::StreamWithUiOverlay;
            }
        } else if self.phase == PresentationPhase::StreamWithUiOverlay {
            self.phase = PresentationPhase::LiveStream;
        }
    }

    /// Recenters the virtual screen straight ahead of the player's current head pose in `LOCAL`
    /// space via `xrLocateSpace(view_space, local_space, last_display_time)` (H5).
    pub fn recenter(&mut self) {
        if self.session_running
            && self.last_display_time > 0
            && let Ok(Some(head)) =
                self.runtime
                    .locate_space(self.view_space, self.local_space, self.last_display_time)
        {
            self.screen.yaw_radians = yaw_from_quaternion(head.orientation);
            self.screen.pitch_radians = 0.0;
            self.screen.vertical_offset_meters = head.position.y.clamp(-1.0, 1.0);
            self.recenter_events = self.recenter_events.saturating_add(1);
            return;
        }
        self.screen.yaw_radians = 0.0;
        self.screen.pitch_radians = 0.0;
        self.screen.vertical_offset_meters = 0.0;
        self.recenter_events = self.recenter_events.saturating_add(1);
    }

    pub fn recenter_count(&self) -> u32 {
        self.recenter_events
    }

    pub fn resume_count(&self) -> u32 {
        self.resume_count
    }

    pub fn frames_submitted(&self) -> u64 {
        self.frames_submitted
    }

    /// Formats a zero-personal-data summary of headset runtime, enabled extensions, refresh rate,
    /// chosen video path, and late frames for Nightjar's built-in diagnostics report.
    ///
    /// Every contiguous token is kept under 32 characters with `": "` separators so
    /// `RedactedLog.redact()` never mangles legitimate diagnostics into `[data]` (H1).
    pub fn diagnostics_summary(&self, frames_late: u64) -> String {
        let mut exts: Vec<&str> = Vec::new();
        if self.extensions.android_surface_swapchain {
            exts.push("surface_swapchain");
        }
        if self.extensions.fb_android_surface_swapchain_create {
            exts.push("fb_surface_create");
        }
        if self.extensions.opengl_es_enable {
            exts.push("opengl_es");
        }
        if self.extensions.composition_layer_cylinder {
            exts.push("cylinder");
        }
        if self.extensions.fb_passthrough {
            exts.push("fb_passthrough");
        }
        if self.extensions.alpha_blend_supported {
            exts.push("alpha_blend");
        }
        if self.extensions.fb_display_refresh_rate {
            exts.push("fb_refresh_rate");
        }
        if self.extensions.ext_hand_tracking {
            exts.push("ext_hand_tracking");
        }
        if self.extensions.fb_hand_tracking_aim {
            exts.push("fb_hand_aim");
        }
        let runtime_clean: String = self
            .runtime_name
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .take(64)
            .collect();
        let path_short = match self.video_surface_path() {
            VideoSurfacePath::DirectAndroidSurface => "direct_surface",
            VideoSurfacePath::GlesSurfaceTextureFallback => "gles_fallback",
            VideoSurfacePath::HeadlessSimulated => "headless_sim",
        };
        let rate_str = self
            .display_refresh_rate_hz()
            .map_or_else(|| "system".to_string(), |hz| format!("{hz:.1} Hz"));
        let ext_list = if exts.is_empty() {
            "none".to_string()
        } else {
            exts.join(", ")
        };
        format!(
            "runtime: {runtime_clean}\npath: {path_short}\nrefresh_hz: {rate_str}\nextensions: {ext_list}\nframes_submitted: {}\nframes_late: {frames_late}",
            self.frames_submitted,
        )
    }

    /// Returns true once after waking from sleep / returning from `STOPPING` so the caller knows
    /// to re-bind `MediaCodecDecoderRenderer.setRenderTarget` onto the active swapchain surface.
    pub fn take_stream_rebind_needed(&mut self) -> bool {
        std::mem::take(&mut self.needs_stream_rebind)
    }

    pub fn lifecycle(&self) -> SessionLifecycle {
        if self.loss_pending {
            SessionLifecycle::LossPending
        } else if self.exiting {
            SessionLifecycle::Exiting
        } else if self.session_state == XR_SESSION_STATE_STOPPING {
            SessionLifecycle::Stopping
        } else if !self.session_running {
            SessionLifecycle::Idle
        } else {
            match self.session_state {
                XR_SESSION_STATE_VISIBLE => SessionLifecycle::Visible,
                XR_SESSION_STATE_FOCUSED => SessionLifecycle::Focused,
                _ => SessionLifecycle::Synchronized,
            }
        }
    }

    /// Requests the best headset display refresh rate for `stream_fps`. If the session is still
    /// `IDLE`, remembers `stream_fps` and applies it on `XR_SESSION_STATE_READY` after
    /// `xrBeginSession` (H3).
    pub fn request_stream_refresh_rate(
        &mut self,
        stream_fps: f32,
        passthrough_active: bool,
    ) -> Result<Option<f32>, OpenXrError> {
        self.desired_stream_fps = Some(stream_fps);
        self.desired_passthrough = passthrough_active;
        if !self.session_running {
            return Ok(None);
        }
        if self.extensions.fb_display_refresh_rate && self.rate_guard.supported_rates().is_empty() {
            self.rate_guard = DisplayRateGuard::probe(&self.runtime, self.session);
        }
        self.rate_guard.apply_for_stream(
            &mut self.runtime,
            self.session,
            stream_fps,
            passthrough_active,
        )
    }

    pub fn display_refresh_rate_hz(&self) -> Option<f32> {
        self.rate_guard.current_hz()
    }

    /// Toggles room passthrough (`XR_FB_passthrough` underlay on Quest 3, `ALPHA_BLEND` on
    /// Steam Frame / Android XR).
    pub fn set_passthrough_enabled(&mut self, want: bool) -> Result<bool, OpenXrError> {
        self.desired_passthrough = want;
        let on = self
            .passthrough
            .set_enabled(&mut self.runtime, self.session, want)?;
        self.screen.blend_mode = if self.passthrough.wants_alpha_blend_mode() {
            BlendMode::PassthroughAlpha
        } else {
            BlendMode::Opaque
        };
        Ok(on)
    }

    pub fn passthrough_mode(&self) -> PassthroughMode {
        self.passthrough.mode()
    }

    pub fn is_passthrough_enabled(&self) -> bool {
        self.desired_passthrough
    }

    pub fn input_mode(&self) -> InputMode {
        self.input_router.mode()
    }

    pub fn set_input_mode(&mut self, mode: InputMode) {
        self.input_router.set_mode(mode);
    }

    /// Polls real OpenXR actions (`xrSyncActions` + `xrGetActionState*` + `xrLocateSpace`),
    /// arbitrates controllers / external gamepad / slim bar, and applies any clicked slim bar
    /// layout/passthrough/recenter action directly in Rust (C6, H2, M3, M4).
    pub fn poll_auto_input(
        &mut self,
        external_gamepad_connected: bool,
        now_ns: i64,
    ) -> AutoInputResult {
        let focused = self.lifecycle().accepts_input();
        let (left, right) = if focused {
            let space = match self.screen.lock_mode {
                LockMode::RoomLocal => self.local_space,
                LockMode::HeadFollow => self.view_space,
            };
            if let Some(ref actions) = self.actions {
                actions
                    .poll_hands(
                        &mut self.runtime,
                        self.session,
                        space,
                        self.last_display_time,
                    )
                    .unwrap_or_default()
            } else {
                (ControllerHand::default(), ControllerHand::default())
            }
        } else {
            (ControllerHand::default(), ControllerHand::default())
        };
        let ctx = AutoInputContext {
            focused,
            phase: self.phase,
            external_gamepad_connected,
            screen: self.screen,
            cylinder_supported: self.extensions.composition_layer_cylinder,
        };
        let res = self.input_router.step_auto(left, right, ctx, now_ns);
        self.bar_hovered = match res.target {
            InputTarget::SlimBar(action) => Some(action),
            _ => None,
        };
        if let Some(clicked) = res.bar_clicked {
            match apply_bar_action(clicked, self.screen, self.desired_passthrough) {
                BarOutcome::UpdatedScreen(next) => self.set_screen(next),
                BarOutcome::TogglePassthrough(want) => {
                    let _ = self.set_passthrough_enabled(want);
                }
                BarOutcome::RecenterRequested => self.recenter(),
                BarOutcome::ExitRequested => {}
            }
        }
        res
    }

    /// Updates virtual screen size, distance, curvature, orientation, lock mode, and blend mode.
    /// Does not touch the swapchain; call [`Self::reconfigure_video_size`] if the stream's pixel
    /// resolution changed.
    pub fn set_screen(&mut self, mut next: ScreenConfig) {
        next.video_width = self.swapchain_width;
        next.video_height = self.swapchain_height;
        self.screen = next.sanitized();
    }

    /// Recreates the active video swapchain when the host stream changes resolution.
    /// Returns the new `Surface` pointer in direct mode, or null in GLES fallback mode.
    pub fn reconfigure_video_size(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<*mut c_void, OpenXrError> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.swapchain_width && height == self.swapchain_height {
            return Ok(self.surface_ptr());
        }
        let next_backing = self.create_swapchain_backing(width, height)?;
        if let Some(old) = self.backing.replace(next_backing) {
            old.destroy(&mut self.runtime, self.surface_hooks);
        }
        self.swapchain_width = width;
        self.swapchain_height = height;
        self.screen.video_width = width;
        self.screen.video_height = height;
        Ok(self.surface_ptr())
    }

    /// Drains queued OpenXR events and advances `xrBeginSession` / `xrEndSession`.
    pub fn poll_events(&mut self) -> Result<SessionLifecycle, OpenXrError> {
        while let Some(event) = self.runtime.poll_event(self.instance)? {
            match event.ty {
                XR_TYPE_EVENT_DATA_INSTANCE_LOSS_PENDING => {
                    self.loss_pending = true;
                    self.exiting = true;
                }
                XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING => {
                    // H5: Only react to LOCAL space resets and apply at/after `change_time`.
                    let recenter = unsafe {
                        *(&event as *const XrEventDataBuffer)
                            .cast::<XrEventDataReferenceSpaceChangePending>()
                    };
                    if recenter.session == self.session
                        && recenter.reference_space_type == XR_REFERENCE_SPACE_TYPE_LOCAL
                    {
                        if recenter.change_time <= self.last_display_time {
                            self.reset_local_space_offsets();
                        } else {
                            self.pending_space_reset_time = Some(recenter.change_time);
                        }
                    }
                }
                XR_TYPE_EVENT_DATA_DISPLAY_REFRESH_RATE_CHANGED_FB => {
                    // H3: Track thermal/system-initiated display refresh-rate shifts.
                    let changed = unsafe {
                        *(&event as *const XrEventDataBuffer)
                            .cast::<XrEventDataDisplayRefreshRateChangedFB>()
                    };
                    self.rate_guard
                        .note_runtime_rate(changed.to_display_refresh_rate);
                }
                XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED => {
                    // SAFETY: OpenXR guarantees XrEventDataSessionStateChanged fits in
                    // XrEventDataBuffer when event.ty == XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED.
                    let changed = unsafe {
                        *(&event as *const XrEventDataBuffer)
                            .cast::<XrEventDataSessionStateChanged>()
                    };
                    if changed.session == self.session {
                        self.handle_session_state(changed.state)?;
                    }
                }
                _ => {}
            }
        }
        Ok(self.lifecycle())
    }

    fn reset_local_space_offsets(&mut self) {
        self.screen.yaw_radians = 0.0;
        self.screen.pitch_radians = 0.0;
        self.screen.vertical_offset_meters = 0.0;
        self.recenter_events = self.recenter_events.saturating_add(1);
    }

    fn handle_session_state(&mut self, state: i32) -> Result<(), OpenXrError> {
        self.session_state = state;
        match state {
            XR_SESSION_STATE_READY => {
                if !self.session_running {
                    self.runtime.begin_session(self.session)?;
                    self.session_running = true;
                    // H3: Probe and apply refresh rate on EVERY READY right after xrBeginSession.
                    if self.extensions.fb_display_refresh_rate {
                        self.rate_guard = DisplayRateGuard::probe(&self.runtime, self.session);
                    }
                    let _ = self.set_passthrough_enabled(self.desired_passthrough);
                    if let Some(fps) = self.desired_stream_fps {
                        let _ = self.rate_guard.apply_for_stream(
                            &mut self.runtime,
                            self.session,
                            fps,
                            self.desired_passthrough,
                        );
                    }
                    if self.had_stopping {
                        self.had_stopping = false;
                        self.resume_count = self.resume_count.saturating_add(1);
                        self.needs_stream_rebind = true;
                    }
                }
            }
            XR_SESSION_STATE_STOPPING => {
                if self.session_running {
                    self.runtime.end_session(self.session)?;
                    self.session_running = false;
                }
                self.had_stopping = true;
                self.stopping_pending = true;
                self.needs_stream_rebind = true;
                self.last_frame_instant = None;
                self.input_router.reset_held_state();
            }
            XR_SESSION_STATE_LOSS_PENDING => {
                self.session_running = false;
                self.loss_pending = true;
                self.exiting = true;
                self.input_router.reset_held_state();
            }
            XR_SESSION_STATE_EXITING => {
                self.session_running = false;
                self.exiting = true;
                self.input_router.reset_held_state();
            }
            _ => {}
        }
        Ok(())
    }

    /// First half of a frame tick (C3): polls events, waits on `xrWaitFrame`, calls `xrBeginFrame`,
    /// updates late-frame counts against the headset's own `predicted_display_period` (H3), and
    /// applies deferred `LOCAL` recenter at `change_time` (H5).
    pub fn begin_tick(&mut self) -> Result<TickAction, OpenXrError> {
        match self.poll_events()? {
            SessionLifecycle::LossPending => return Ok(TickAction::SessionLost),
            SessionLifecycle::Exiting => return Ok(TickAction::Exited),
            SessionLifecycle::Idle | SessionLifecycle::Stopping => {
                return Ok(TickAction::NotRunning);
            }
            SessionLifecycle::Synchronized
            | SessionLifecycle::Visible
            | SessionLifecycle::Focused => {}
        }

        let frame_state = match self.runtime.wait_frame(self.session) {
            Ok(s) => s,
            Err(OpenXrError::XrCallFailed(_, XR_ERROR_SESSION_LOST | XR_ERROR_INSTANCE_LOST)) => {
                self.loss_pending = true;
                self.exiting = true;
                self.session_running = false;
                return Ok(TickAction::SessionLost);
            }
            Err(e) => return Err(e),
        };
        if let Err(err) = self.runtime.begin_frame(self.session) {
            if matches!(
                err,
                OpenXrError::XrCallFailed(_, XR_ERROR_SESSION_LOST | XR_ERROR_INSTANCE_LOST)
            ) {
                self.loss_pending = true;
                self.exiting = true;
                self.session_running = false;
                return Ok(TickAction::SessionLost);
            }
            return Err(err);
        }

        self.in_frame = true;
        self.last_display_time = frame_state.predicted_display_time;
        if frame_state.predicted_display_period > 0 {
            self.last_display_period = frame_state.predicted_display_period;
        }
        // H3: Count late frames against the headset's own `predicted_display_period`.
        let now = Instant::now();
        if let Some(prev) = self.last_frame_instant
            && self.last_display_period > 0
        {
            let elapsed_ns = now.saturating_duration_since(prev).as_nanos() as i64;
            let late_threshold = (self.last_display_period.saturating_mul(3)) / 2;
            if elapsed_ns > late_threshold {
                self.frames_late = self.frames_late.saturating_add(1);
            }
        }
        self.last_frame_instant = Some(now);

        // H5: Apply deferred LOCAL reference-space recenter once predicted_display_time reaches it.
        if let Some(change_t) = self.pending_space_reset_time
            && frame_state.predicted_display_time >= change_t
        {
            self.pending_space_reset_time = None;
            self.reset_local_space_offsets();
        }

        let should_render = frame_state.should_render != XR_FALSE
            && self.video_surface_path() != VideoSurfacePath::HeadlessSimulated;
        Ok(TickAction::Render {
            should_render,
            predicted_display_time: frame_state.predicted_display_time,
            predicted_display_period: frame_state.predicted_display_period,
        })
    }

    /// Second half of a frame tick (C3): submits the active opaque stream layer, optional
    /// premultiplied-alpha UI overlay layer, and optional slim 6-button bar layer to `xrEndFrame`
    /// (M1).
    pub fn end_tick(&mut self, should_render: bool) -> Result<FrameOutcome, OpenXrError> {
        if !self.in_frame {
            return Ok(FrameOutcome::NotRunning);
        }
        self.in_frame = false;
        let display_time = self.last_display_time;
        let display_period = self.last_display_period;

        if !should_render {
            if let Err(err) = self.runtime.end_frame(
                self.session,
                display_time,
                self.screen.blend_mode,
                None,
                &[],
            ) {
                if matches!(
                    err,
                    OpenXrError::XrCallFailed(_, XR_ERROR_SESSION_LOST | XR_ERROR_INSTANCE_LOST)
                ) {
                    self.loss_pending = true;
                    self.exiting = true;
                    self.session_running = false;
                    return Ok(FrameOutcome::SessionLost);
                }
                return Err(err);
            }
            return Ok(FrameOutcome::SkippedRender {
                predicted_display_time: display_time,
            });
        }

        let space = match self.screen.lock_mode {
            LockMode::RoomLocal => self.local_space,
            LockMode::HeadFollow => self.view_space,
        };
        let ui_sc = self.ui_swapchain();
        let stream_sc = self.swapchain();
        let bar_sc = self.bar_swapchain();
        let cyl = self.extensions.composition_layer_cylinder;

        let ui_screen = if self.ui_width > 0 && self.ui_height > 0 {
            ScreenConfig {
                video_width: self.ui_width,
                video_height: self.ui_height,
                ..self.screen
            }
        } else {
            self.screen
        };

        // M1: Stream video layer is opaque (`alpha_premultiplied = false`); Android UI overlay and
        // slim bar layers use premultiplied source alpha (`alpha_premultiplied = true`, no
        // UNPREMULTIPLIED_ALPHA_BIT).
        let (primary_layer, overlay_layer) = match self.phase {
            PresentationPhase::UiPage | PresentationPhase::SwitchingToStream => {
                let sc = if ui_sc != XR_NULL_HANDLE {
                    ui_sc
                } else {
                    stream_sc
                };
                let cfg = if ui_sc != XR_NULL_HANDLE {
                    ui_screen
                } else {
                    self.screen
                };
                (
                    cfg.build_layer_with_alpha(space, sc, cyl, ui_sc != XR_NULL_HANDLE),
                    None,
                )
            }
            PresentationPhase::LiveStream | PresentationPhase::SwitchingToUi => (
                self.screen
                    .build_layer_with_alpha(space, stream_sc, cyl, false),
                None,
            ),
            PresentationPhase::StreamWithUiOverlay => {
                let base = self
                    .screen
                    .build_layer_with_alpha(space, stream_sc, cyl, false);
                let overlay = if ui_sc != XR_NULL_HANDLE {
                    // M1: Strictly closer than primary even at MIN_DISTANCE_METERS (0.6 m).
                    let overlay_cfg = ScreenConfig {
                        distance_meters: (ui_screen.distance_meters - 0.02).max(0.55),
                        ..ui_screen
                    };
                    Some(overlay_cfg.build_layer_with_alpha(space, ui_sc, cyl, true))
                } else {
                    None
                };
                (base, overlay)
            }
        };

        let bar_layer = if self.bar_visible && bar_sc != XR_NULL_HANDLE {
            let mut bar_cfg = bar_layer_config(self.screen);
            bar_cfg.video_width = self.bar_width;
            bar_cfg.video_height = self.bar_height;
            Some(bar_cfg.build_layer_with_alpha(space, bar_sc, false, true))
        } else {
            None
        };

        let is_cylinder = matches!(primary_layer, ScreenLayer::Cylinder(_));
        let underlay = self.passthrough.underlay_header();
        let mut submit_layers: Vec<&ScreenLayer> = Vec::with_capacity(3);
        submit_layers.push(&primary_layer);
        if let Some(ref ov) = overlay_layer {
            submit_layers.push(ov);
        }
        if let Some(ref b) = bar_layer {
            submit_layers.push(b);
        }
        let layer_count = submit_layers.len() as u8;

        if let Err(err) = self.runtime.end_frame(
            self.session,
            display_time,
            self.screen.blend_mode,
            underlay,
            &submit_layers,
        ) {
            if matches!(
                err,
                OpenXrError::XrCallFailed(_, XR_ERROR_SESSION_LOST | XR_ERROR_INSTANCE_LOST)
            ) {
                self.loss_pending = true;
                self.exiting = true;
                self.session_running = false;
                return Ok(FrameOutcome::SessionLost);
            }
            return Err(err);
        }

        self.frames_submitted = self.frames_submitted.saturating_add(1);
        Ok(FrameOutcome::Submitted {
            predicted_display_time: display_time,
            predicted_display_period: display_period,
            is_cylinder,
            phase: self.phase,
            layer_count,
        })
    }

    /// Convenience one-shot tick (`begin_tick` + `end_tick`) used by probes, Monado tests, and
    /// unit tests.
    pub fn tick_frame(&mut self) -> Result<FrameOutcome, OpenXrError> {
        match self.begin_tick()? {
            TickAction::NotRunning => Ok(FrameOutcome::NotRunning),
            TickAction::SessionLost => Ok(FrameOutcome::SessionLost),
            TickAction::Exited => Ok(FrameOutcome::Exited),
            TickAction::Render { should_render, .. } => self.end_tick(should_render),
        }
    }

    #[cfg(test)]
    pub(crate) fn runtime_mut(&mut self) -> &mut R {
        &mut self.runtime
    }
}

impl<R: OpenXrRuntime> Drop for OpenXrScreenSession<R> {
    fn drop(&mut self) {
        self.rate_guard.restore(&mut self.runtime, self.session);
        self.passthrough.destroy(&mut self.runtime);
        if self.session_running {
            let _ = self.runtime.end_session(self.session);
            self.session_running = false;
        }
        if let Some(actions) = self.actions.take() {
            actions.destroy(&mut self.runtime);
        }
        if let Some(bar) = self.bar_backing.take() {
            bar.destroy(&mut self.runtime, self.surface_hooks);
        }
        if let Some(ui) = self.ui_backing.take() {
            ui.destroy(&mut self.runtime, self.surface_hooks);
        }
        if let Some(backing) = self.backing.take() {
            backing.destroy(&mut self.runtime, self.surface_hooks);
        }
        self.runtime.destroy_space(self.view_space);
        self.runtime.destroy_space(self.local_space);
        self.runtime.destroy_session(self.session);
        self.runtime.destroy_instance(self.instance);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeOpenXrRuntime;
    use crate::screen::BlendMode;

    #[test]
    fn full_lifecycle_submits_cylinder_then_quad_and_cleans_up() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        fake.push_session_state(XR_SESSION_STATE_READY);
        fake.push_session_state(XR_SESSION_STATE_FOCUSED);

        let mut vm_dummy = 1usize;
        let mut ctx_dummy = 2usize;
        let cfg = SessionConfig {
            screen: ScreenConfig {
                width_meters: 2.8,
                distance_meters: 2.5,
                curve: 0.6,
                video_width: 2560,
                video_height: 1440,
                ..ScreenConfig::default()
            },
            android: Some(AndroidInit {
                application_vm: (&mut vm_dummy as *mut usize).cast(),
                loader_context: (&mut ctx_dummy as *mut usize).cast(),
                activity: (&mut ctx_dummy as *mut usize).cast(),
            }),
            ..SessionConfig::default()
        };

        let mut session = OpenXrScreenSession::open(fake, cfg).expect("open session");
        assert!(!session.surface_ptr().is_null());
        assert!(session.negotiated_extensions().composition_layer_cylinder);
        assert!(session.negotiated_extensions().android_surface_swapchain);
        assert!(session.negotiated_extensions().fb_passthrough);
        assert!(session.negotiated_extensions().fb_display_refresh_rate);

        // First frame submits a curved cylinder layer.
        let out = session.tick_frame().expect("first frame");
        assert!(matches!(
            out,
            FrameOutcome::Submitted {
                is_cylinder: true,
                ..
            }
        ));

        // Switching curve to 0.0 and passthrough on submits a flat quad with alpha blend.
        let mut flat = session.screen();
        flat.curve = 0.0;
        flat.blend_mode = BlendMode::PassthroughAlpha;
        flat.lock_mode = LockMode::HeadFollow;
        session.set_screen(flat);

        let out2 = session.tick_frame().expect("second frame");
        assert!(matches!(
            out2,
            FrameOutcome::Submitted {
                is_cylinder: false,
                ..
            }
        ));

        // Stream resolution change recreates the MediaCodec Surface swapchain cleanly.
        let old_surface = session.surface_ptr();
        let new_surface = session
            .reconfigure_video_size(3840, 2160)
            .expect("reconfigure");
        assert_ne!(old_surface, new_surface);

        // Frame with should_render == false submits zero layers.
        session.runtime_mut().next_should_render = false;
        let out3 = session.tick_frame().expect("skipped frame");
        assert!(matches!(out3, FrameOutcome::SkippedRender { .. }));

        // Exiting state ends cleanly.
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_STOPPING);
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_EXITING);
        let out4 = session.tick_frame().expect("exit tick");
        assert_eq!(out4, FrameOutcome::Exited);

        let recorded = session.runtime_mut().submitted_frames.clone();
        assert_eq!(recorded.len(), 3);
        assert!(matches!(recorded[0].layer, Some(ScreenLayer::Cylinder(_))));
        assert!(matches!(recorded[1].layer, Some(ScreenLayer::Quad(_))));
        assert_eq!(recorded[1].blend_mode, BlendMode::PassthroughAlpha);
        assert!(recorded[2].layer.is_none());

        // Drop asserts every swapchain, space, session, and instance is destroyed.
        let leaks = session.runtime_mut().leak_tracker();
        drop(session);
        assert_eq!(leaks.live_objects(), 0);
    }

    #[test]
    fn falls_back_to_quad_on_runtime_without_cylinder_extension() {
        let mut fake = FakeOpenXrRuntime::without_cylinder();
        fake.push_session_state(XR_SESSION_STATE_READY);

        let mut session = OpenXrScreenSession::open(fake, SessionConfig::default())
            .expect("open without cylinder");
        assert!(!session.negotiated_extensions().composition_layer_cylinder);
        let out = session.tick_frame().expect("frame");
        assert!(matches!(
            out,
            FrameOutcome::Submitted {
                is_cylinder: false,
                ..
            }
        ));
    }

    #[test]
    fn steam_frame_lepton_uses_gles_surface_texture_fallback_and_submits_layers() {
        let mut fake = FakeOpenXrRuntime::steam_frame_lepton_without_surface_swapchain();
        let leaks = fake.leak_tracker();
        fake.push_session_state(XR_SESSION_STATE_READY);

        let mut session =
            OpenXrScreenSession::open(fake, SessionConfig::default()).expect("open GLES fallback");
        assert_eq!(
            session.video_surface_path(),
            VideoSurfacePath::GlesSurfaceTextureFallback
        );
        assert!(session.surface_ptr().is_null());
        assert_eq!(session.acquire_fallback_texture().expect("tex"), 101);
        session.release_fallback_texture().expect("release");
        let out = session.tick_frame().expect("frame");
        assert!(matches!(
            out,
            FrameOutcome::Submitted {
                is_cylinder: true,
                ..
            }
        ));
        drop(session);
        assert_eq!(leaks.live_objects(), 0);
    }

    #[test]
    fn passthrough_and_refresh_rate_submit_underlay_and_restore_on_drop() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        let leaks = fake.leak_tracker();
        let rate_log = fake.rate_log();
        fake.push_session_state(XR_SESSION_STATE_READY);

        let mut session =
            OpenXrScreenSession::open(fake, SessionConfig::default()).expect("open quest3");
        assert_eq!(session.passthrough_mode(), PassthroughMode::FbLayer);
        assert!(session.set_passthrough_enabled(true).expect("enable pt"));
        // H3: Calling request_stream_refresh_rate in IDLE queues it for READY (60 fps + passthrough
        // chooses smooth 120 Hz whole multiple, not juddery 72 Hz!).
        assert_eq!(
            session
                .request_stream_refresh_rate(60.0, true)
                .expect("queue 60fps"),
            None
        );
        let out = session.tick_frame().expect("frame with pt");
        assert!(matches!(out, FrameOutcome::Submitted { .. }));
        assert_eq!(session.display_refresh_rate_hz(), Some(120.0));
        assert!(session.runtime_mut().submitted_frames[0].has_passthrough_underlay);

        // Runtime-initiated refresh-rate change event updates current_hz (H3).
        session.runtime_mut().push_refresh_rate_changed(120.0, 90.0);
        session.poll_events().expect("poll rate change");
        assert_eq!(session.display_refresh_rate_hz(), Some(90.0));

        // Dropping restores system default rate (0.0f per XR_FB_display_refresh_rate spec)
        // and frees all passthrough/swapchain/action handles.
        drop(session);
        assert_eq!(leaks.live_objects(), 0);
        let rates = rate_log.lock().expect("lock").clone();
        assert_eq!(rates, vec![120.0, 0.0]);
    }

    #[test]
    fn rejects_runtime_missing_both_surface_swapchain_and_gles() {
        let fake = FakeOpenXrRuntime::with_extensions(&["XR_KHR_composition_layer_cylinder"]);
        let err = OpenXrScreenSession::open(fake, SessionConfig::default())
            .err()
            .expect("should fail without android surface swapchain or GLES");
        assert_eq!(
            err,
            OpenXrError::ExtensionMissing(XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT)
        );
    }

    #[test]
    fn seamless_page_to_stream_and_control_center_overlay_has_no_black_gap() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        let leaks = fake.leak_tracker();
        fake.push_session_state(XR_SESSION_STATE_READY);
        fake.push_session_state(XR_SESSION_STATE_FOCUSED);

        let mut session =
            OpenXrScreenSession::open(fake, SessionConfig::default()).expect("open session");
        let ui_surface = session
            .ensure_ui_swapchain(1920, 1080)
            .expect("create ui swapchain");
        assert!(!ui_surface.is_null());
        let stream_sc = session.swapchain();
        let ui_sc = session.ui_swapchain();
        assert_ne!(stream_sc, ui_sc);

        // Start on real Nightjar UI page.
        session.begin_switch_to_ui();
        session.notify_ui_frame_ready();
        let f1 = session.tick_frame().expect("ui frame");
        assert!(matches!(
            f1,
            FrameOutcome::Submitted {
                phase: PresentationPhase::UiPage,
                layer_count: 1,
                ..
            }
        ));

        // Start switching to stream: keeps submitting UI swapchain until first decoded frame lands.
        session.begin_switch_to_stream();
        let f2 = session.tick_frame().expect("switching frame");
        assert!(matches!(
            f2,
            FrameOutcome::Submitted {
                phase: PresentationPhase::SwitchingToStream,
                layer_count: 1,
                ..
            }
        ));

        // First decoded video frame arrives -> atomically flips to stream swapchain (no black gap).
        session.notify_stream_frame_ready();
        let f3 = session.tick_frame().expect("live stream frame");
        assert!(matches!(
            f3,
            FrameOutcome::Submitted {
                phase: PresentationPhase::LiveStream,
                layer_count: 1,
                ..
            }
        ));

        // Open Control Center overlay on top of live stream: submits 2 layers (stream + UI).
        session.set_ui_overlay_visible(true);
        let f4 = session.tick_frame().expect("overlay frame");
        assert!(matches!(
            f4,
            FrameOutcome::Submitted {
                phase: PresentationPhase::StreamWithUiOverlay,
                layer_count: 2,
                ..
            }
        ));

        // Close overlay -> back to single stream layer immediately.
        session.set_ui_overlay_visible(false);
        let f5 = session.tick_frame().expect("back to stream");
        assert!(matches!(
            f5,
            FrameOutcome::Submitted {
                phase: PresentationPhase::LiveStream,
                layer_count: 1,
                ..
            }
        ));

        // Switch back to full UI page: keeps showing stream until UI draws a frame.
        session.begin_switch_to_ui();
        let f6 = session.tick_frame().expect("switching to ui");
        assert!(matches!(
            f6,
            FrameOutcome::Submitted {
                phase: PresentationPhase::SwitchingToUi,
                layer_count: 1,
                ..
            }
        ));
        session.notify_ui_frame_ready();
        let f7 = session.tick_frame().expect("ui page again");
        assert!(matches!(
            f7,
            FrameOutcome::Submitted {
                phase: PresentationPhase::UiPage,
                layer_count: 1,
                ..
            }
        ));

        let frames = &session.runtime_mut().submitted_frames;
        let layer_sc = |l: &Option<ScreenLayer>| match l {
            Some(ScreenLayer::Cylinder(c)) => c.sub_image.swapchain,
            Some(ScreenLayer::Quad(q)) => q.sub_image.swapchain,
            None => 0,
        };
        assert_eq!(layer_sc(&frames[0].layer), ui_sc);
        assert_eq!(layer_sc(&frames[1].layer), ui_sc); // still UI while stream warms up
        assert_eq!(layer_sc(&frames[2].layer), stream_sc);
        assert_eq!(layer_sc(&frames[3].layer), stream_sc);
        assert_eq!(layer_sc(&frames[3].overlay_layer), ui_sc);
        assert_eq!(layer_sc(&frames[4].layer), stream_sc);
        assert_eq!(layer_sc(&frames[5].layer), stream_sc); // still stream while UI warms up
        assert_eq!(layer_sc(&frames[6].layer), ui_sc);

        drop(session);
        assert_eq!(leaks.live_objects(), 0);
    }

    #[test]
    fn sleep_wake_system_menu_recenter_and_session_lost_behave_cleanly() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        let leaks = fake.leak_tracker();
        let rate_log = fake.rate_log();
        fake.push_session_state(XR_SESSION_STATE_READY);
        fake.push_session_state(XR_SESSION_STATE_FOCUSED);

        let mut session =
            OpenXrScreenSession::open(fake, SessionConfig::default()).expect("open session");
        session.set_passthrough_enabled(true).expect("pt");
        session
            .request_stream_refresh_rate(90.0, true)
            .expect("90Hz");
        let mut shifted = session.screen();
        shifted.yaw_radians = 0.4;
        shifted.vertical_offset_meters = 0.25;
        session.set_screen(shifted);

        // Focused frame renders, accepts input, and syncs real OpenXR actions (C6).
        assert!(matches!(
            session.tick_frame().expect("focused"),
            FrameOutcome::Submitted { .. }
        ));
        assert_eq!(session.lifecycle(), SessionLifecycle::Focused);
        assert!(session.lifecycle().accepts_input());
        let auto = session.poll_auto_input(false, 1_000);
        assert_eq!(auto.target, InputTarget::StreamGamepad);
        assert_eq!(session.runtime_mut().synced_action_count, 1);

        // Manual Recenter aligns to actual head pose via xrLocateSpace (H5).
        session.runtime_mut().head_pose = XrPosef {
            orientation: XrQuaternionf {
                x: 0.0,
                y: (0.25_f32).sin(),
                z: 0.0,
                w: (0.25_f32).cos(),
            },
            position: XrVector3f {
                x: 0.0,
                y: 0.15,
                z: 0.0,
            },
        };
        session.recenter();
        assert!((session.screen().yaw_radians - 0.5).abs() < 0.01);
        assert!((session.screen().vertical_offset_meters - 0.15).abs() < 0.01);

        // System menu opens on top (VISIBLE): still renders frames, suppresses input.
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_VISIBLE);
        assert!(matches!(
            session.tick_frame().expect("visible"),
            FrameOutcome::Submitted { .. }
        ));
        assert_eq!(session.lifecycle(), SessionLifecycle::Visible);
        assert!(!session.lifecycle().accepts_input());

        // STAGE space change is ignored; LOCAL space change resets offsets (H5).
        let before_recenter = session.recenter_count();
        session
            .runtime_mut()
            .push_reference_space_change(XR_REFERENCE_SPACE_TYPE_STAGE);
        session.poll_events().expect("ignore stage");
        assert_eq!(session.recenter_count(), before_recenter);

        session
            .runtime_mut()
            .push_reference_space_change(XR_REFERENCE_SPACE_TYPE_LOCAL);
        session.poll_events().expect("poll local recenter");
        assert_eq!(session.recenter_count(), before_recenter + 1);
        assert_eq!(session.screen().yaw_radians, 0.0);
        assert_eq!(session.screen().vertical_offset_meters, 0.0);

        // Headset sleep: STOPPING + IDLE queued together in one drain MUST NOT lose stopping (C7)!
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_STOPPING);
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_IDLE);
        assert_eq!(
            session.tick_frame().expect("stopping+idle"),
            FrameOutcome::NotRunning
        );
        assert!(session.take_stopping_event());
        assert!(!session.take_stopping_event());

        // Wake / return (READY -> FOCUSED) resumes, flags stream rebind, re-applies 90 Hz.
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_READY);
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_FOCUSED);
        assert!(matches!(
            session.tick_frame().expect("resumed"),
            FrameOutcome::Submitted { .. }
        ));
        assert_eq!(session.resume_count(), 1);
        assert!(session.take_stream_rebind_needed());
        assert!(!session.take_stream_rebind_needed());

        let diag = session.diagnostics_summary(2);
        assert!(diag.contains("runtime: FakeOpenXR"));
        assert!(diag.contains("path: direct_surface"));
        assert!(diag.contains("refresh_hz: 90.0 Hz"));
        assert!(diag.contains("cylinder"));
        assert!(diag.contains("frames_late: 2"));
        assert!(!session.negotiated_extensions().ext_hand_tracking);

        // Lost session from runtime exits gracefully without panicking or leaking.
        session.runtime_mut().fail_next_wait_with_session_lost = true;
        assert_eq!(
            session.tick_frame().expect("lost"),
            FrameOutcome::SessionLost
        );
        assert_eq!(session.lifecycle(), SessionLifecycle::LossPending);

        drop(session);
        assert_eq!(leaks.live_objects(), 0);
        // System default rate (0.0f) is restored at the end (H3).
        assert_eq!(rate_log.lock().expect("lock").last().copied(), Some(0.0));
    }
}
