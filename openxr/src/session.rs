//! OpenXR screen session lifecycle: extension negotiation, MediaCodec `Surface` swapchain
//! ownership, event polling, and per-frame quad/cylinder + slim-bar layer submission.

use crate::abi::*;
use crate::actions::{HeadsetActions, yaw_from_quaternion};
use crate::bar::{BarAction, BarOutcome, apply_bar_action, bar_layer_config};
use crate::gles_fallback::GlesSwapchainFallback;
use crate::input::{
    AutoInputContext, AutoInputResult, ControllerHand, HeadsetInputRouter, InputTarget,
};
use crate::passthrough::PassthroughController;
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

/// Optional lifecycle hooks for promoting raw `xrCreateSwapchainAndroidSurfaceKHR` `jobject`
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
    pub graphics_binding_next: *const c_void,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoSurfacePath {
    DirectAndroidSurface,
    GlesSurfaceTextureFallback,
    HeadlessSimulated,
}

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
    pub alpha_blend_supported: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionLifecycle {
    Idle,
    Synchronized,
    Visible,
    Focused,
    Stopping,
    LossPending,
    Exiting,
}

impl SessionLifecycle {
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Synchronized | Self::Visible | Self::Focused)
    }

    pub const fn accepts_input(self) -> bool {
        matches!(self, Self::Focused)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickAction {
    NotRunning,
    Render {
        should_render: bool,
        predicted_display_time: XrTime,
        predicted_display_period: XrDuration,
    },
    SessionLost,
    Exited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameOutcome {
    NotRunning,
    SkippedRender {
        predicted_display_time: XrTime,
    },
    Submitted {
        predicted_display_time: XrTime,
        predicted_display_period: XrDuration,
        is_cylinder: bool,
        layer_count: u8,
    },
    SessionLost,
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

/// Owns an OpenXR instance, session, reference spaces, video & slim-bar swapchains, real
/// controller actions, and the single authoritative lifecycle state machine.
pub struct OpenXrScreenSession<R: OpenXrRuntime> {
    runtime: R,
    instance: XrInstance,
    runtime_name: String,
    session: XrSession,
    local_space: XrSpace,
    view_space: XrSpace,
    backing: Option<SwapchainBacking>,
    bar_backing: Option<SwapchainBacking>,
    bar_width: u32,
    bar_height: u32,
    bar_hovered: Option<BarAction>,
    actions: Option<HeadsetActions>,
    surface_hooks: Option<SurfaceRefHooks>,
    swapchain_width: u32,
    swapchain_height: u32,
    extensions: NegotiatedExtensions,
    screen: ScreenConfig,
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
    /// Opens an OpenXR session and creates the video swapchain (direct Android `Surface` or GLES).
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
        let mut push_if = |cond: bool, ext: &'static str| {
            if cond {
                enabled.push(ext);
            }
            cond
        };
        push_if(
            android_surface_swapchain,
            XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT,
        );
        let gles_on = push_if(
            opengl_es_enable && !mnd_headless,
            XR_KHR_OPENGL_ES_ENABLE_EXT,
        );
        let mndx_on = push_if(mndx_egl_enable && !mnd_headless, XR_MNDX_EGL_ENABLE_EXT);
        push_if(mnd_headless, XR_MND_HEADLESS_EXT);
        let fb_surface_create = push_if(
            android_surface_swapchain && has(XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT),
            XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT,
        );
        let android_create_instance = push_if(
            config.android.is_some() && has(XR_KHR_ANDROID_CREATE_INSTANCE_EXT),
            XR_KHR_ANDROID_CREATE_INSTANCE_EXT,
        );
        let composition_layer_cylinder = push_if(
            has(XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT),
            XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT,
        );
        let fb_passthrough = push_if(has(XR_FB_PASSTHROUGH_EXT), XR_FB_PASSTHROUGH_EXT);
        let fb_display_refresh_rate = push_if(
            has(XR_FB_DISPLAY_REFRESH_RATE_EXT),
            XR_FB_DISPLAY_REFRESH_RATE_EXT,
        );

        let mut extensions = NegotiatedExtensions {
            android_surface_swapchain,
            fb_android_surface_swapchain_create: fb_surface_create,
            opengl_es_enable: gles_on,
            mndx_egl_enable: mndx_on,
            mnd_headless,
            android_create_instance,
            composition_layer_cylinder,
            fb_passthrough,
            fb_display_refresh_rate,
            alpha_blend_supported: false,
        };

        let android_pair = android_create_instance
            .then(|| config.android.map(|a| (a.application_vm, a.activity)))
            .flatten();
        let instance = runtime.create_instance(config.app_name, &enabled, android_pair)?;
        let runtime_name = runtime
            .get_instance_properties(instance)
            .map_or_else(|_| "unknown".into(), |(n, _)| n);

        let setup =
            (|| -> Result<(XrSession, XrSpace, XrSpace, SwapchainBacking, bool), OpenXrError> {
                let system_id = runtime.get_hmd_system(instance)?;
                if extensions.opengl_es_enable {
                    runtime.get_gles_graphics_requirements(instance, system_id)?;
                }
                let alpha_blend = runtime
                    .enumerate_environment_blend_modes(instance, system_id)
                    .map(|m| m.contains(&XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND))
                    .unwrap_or(false);
                let session =
                    runtime.create_session(instance, system_id, config.graphics_binding_next)?;
                let local_space = runtime
                    .create_reference_space(session, XR_REFERENCE_SPACE_TYPE_LOCAL)
                    .inspect_err(|_| runtime.destroy_session(session))?;
                let view_space = runtime
                    .create_reference_space(session, XR_REFERENCE_SPACE_TYPE_VIEW)
                    .inspect_err(|_| {
                        runtime.destroy_space(local_space);
                        runtime.destroy_session(session);
                    })?;

                let cleanup_spaces = |rt: &mut R| {
                    rt.destroy_space(view_space);
                    rt.destroy_space(local_space);
                    rt.destroy_session(session);
                };
                let backing = if mnd_headless {
                    SwapchainBacking::Headless
                } else if android_surface_swapchain {
                    match Self::make_direct_backing(
                        &mut runtime,
                        session,
                        screen.video_width,
                        screen.video_height,
                        config.surface_hooks,
                    ) {
                        Ok(b) => b,
                        Err(_) if extensions.opengl_es_enable => GlesSwapchainFallback::create(
                            &mut runtime,
                            session,
                            screen.video_width,
                            screen.video_height,
                        )
                        .map(SwapchainBacking::GlesFallback)
                        .inspect_err(|_| cleanup_spaces(&mut runtime))?,
                        Err(e) => {
                            cleanup_spaces(&mut runtime);
                            return Err(e);
                        }
                    }
                } else {
                    GlesSwapchainFallback::create(
                        &mut runtime,
                        session,
                        screen.video_width,
                        screen.video_height,
                    )
                    .map(SwapchainBacking::GlesFallback)
                    .inspect_err(|_| cleanup_spaces(&mut runtime))?
                };
                Ok((session, local_space, view_space, backing, alpha_blend))
            })();

        let (session, local_space, view_space, backing, alpha_blend) = match setup {
            Ok(v) => v,
            Err(e) => {
                runtime.destroy_instance(instance);
                return Err(e);
            }
        };
        extensions.alpha_blend_supported = alpha_blend;

        let actions = HeadsetActions::create_and_attach(
            &mut runtime,
            instance,
            session,
            &runtime_name,
            &available,
        )
        .ok();
        let passthrough =
            PassthroughController::new(extensions.fb_passthrough, extensions.alpha_blend_supported);

        Ok(Self {
            runtime,
            instance,
            runtime_name,
            session,
            local_space,
            view_space,
            backing: Some(backing),
            bar_backing: None,
            bar_width: 0,
            bar_height: 0,
            bar_hovered: None,
            actions,
            surface_hooks: config.surface_hooks,
            swapchain_width: screen.video_width,
            swapchain_height: screen.video_height,
            extensions,
            screen,
            rate_guard: DisplayRateGuard::default(),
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

    fn make_direct_backing(
        runtime: &mut R,
        session: XrSession,
        width: u32,
        height: u32,
        hooks: Option<SurfaceRefHooks>,
    ) -> Result<SwapchainBacking, OpenXrError> {
        // M2: Omit SYNCHRONOUS_BIT_FB on live video swapchains so late frames drop cleanly.
        let (swapchain, raw_surface) =
            runtime.create_android_surface_swapchain(session, width, height, None)?;
        let surface = hooks.map_or(raw_surface, |h| (h.promote_global)(h.vm, raw_surface));
        if surface.is_null() {
            runtime.destroy_swapchain(swapchain);
            return Err(OpenXrError::NullSurface);
        }
        Ok(SwapchainBacking::DirectAndroid { swapchain, surface })
    }

    fn create_swapchain_backing(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<SwapchainBacking, OpenXrError> {
        match self.video_surface_path() {
            VideoSurfacePath::DirectAndroidSurface => Self::make_direct_backing(
                &mut self.runtime,
                self.session,
                width,
                height,
                self.surface_hooks,
            ),
            VideoSurfacePath::GlesSurfaceTextureFallback => Ok(SwapchainBacking::GlesFallback(
                GlesSwapchainFallback::create(&mut self.runtime, self.session, width, height)?,
            )),
            VideoSurfacePath::HeadlessSimulated => Ok(SwapchainBacking::Headless),
        }
    }

    /// Recreates the video swapchain (direct Android `Surface` or GLES fallback) at `(width, height)`,
    /// destroying the previous swapchain cleanly.
    ///
    /// **Caller invariant (teardown/wake order):** `MediaCodec` MUST already be detached from the old
    /// `Surface` (parked on `BackgroundOutput`'s draining sink) before calling this on the render thread.
    pub fn recreate_video_swapchain(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<*mut c_void, OpenXrError> {
        let (w, h) = (width.max(1), height.max(1));
        let next = self.create_swapchain_backing(w, h)?;
        if let Some(old) = self.backing.replace(next) {
            old.destroy(&mut self.runtime, self.surface_hooks);
        }
        self.swapchain_width = w;
        self.swapchain_height = h;
        self.screen.video_width = w;
        self.screen.video_height = h;
        Ok(self.surface_ptr())
    }

    pub fn surface_ptr(&self) -> *mut c_void {
        self.backing
            .as_ref()
            .map_or(std::ptr::null_mut(), SwapchainBacking::surface_ptr)
    }

    pub fn video_surface_path(&self) -> VideoSurfacePath {
        self.backing.as_ref().map_or(
            VideoSurfacePath::DirectAndroidSurface,
            SwapchainBacking::path,
        )
    }

    pub fn runtime_name(&self) -> &str {
        &self.runtime_name
    }

    pub fn swapchain(&self) -> XrSwapchain {
        self.backing
            .as_ref()
            .map_or(XR_NULL_HANDLE, SwapchainBacking::swapchain)
    }

    /// Returns `true` when the active GLES fallback swapchain uses `GL_SRGB8_ALPHA8` so the
    /// shader linearizes sRGB inputs before writing to the sRGB FBO (C4).
    pub fn is_srgb_swapchain(&self) -> bool {
        matches!(
            self.backing.as_ref(),
            Some(SwapchainBacking::GlesFallback(fb)) if fb.format() == GL_SRGB8_ALPHA8
        )
    }

    pub fn ensure_bar_swapchain(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<*mut c_void, OpenXrError> {
        let (width, height) = (width.max(1), height.max(1));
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

    pub fn acquire_fallback_texture(&mut self) -> Result<u32, OpenXrError> {
        match self.backing.as_mut() {
            Some(SwapchainBacking::GlesFallback(fb)) => fb.acquire_texture(&mut self.runtime),
            _ => Ok(0),
        }
    }

    pub fn release_fallback_texture(&mut self) -> Result<(), OpenXrError> {
        match self.backing.as_mut() {
            Some(SwapchainBacking::GlesFallback(fb)) => fb.release_texture(&mut self.runtime),
            _ => Ok(()),
        }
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

    pub fn bar_hovered(&self) -> Option<BarAction> {
        self.bar_hovered
    }

    pub fn frames_submitted(&self) -> u64 {
        self.frames_submitted
    }

    pub fn frames_late(&self) -> u64 {
        self.frames_late
    }

    pub fn take_stopping_event(&mut self) -> bool {
        std::mem::take(&mut self.stopping_pending)
    }

    pub fn take_stream_rebind_needed(&mut self) -> bool {
        std::mem::take(&mut self.needs_stream_rebind)
    }

    pub fn negotiated_extensions(&self) -> NegotiatedExtensions {
        self.extensions
    }

    pub fn enumerate_swapchain_formats(&self) -> Result<Vec<i64>, OpenXrError> {
        self.runtime.enumerate_swapchain_formats(self.session)
    }

    pub fn screen(&self) -> ScreenConfig {
        self.screen
    }

    pub fn set_screen(&mut self, mut next: ScreenConfig) {
        next.video_width = self.screen.video_width;
        next.video_height = self.screen.video_height;
        self.screen = next.sanitized();
    }

    /// Updates the logical picture aspect ratio (16:9, 16:10, 21:9, 32:9, or mid-stream resize)
    /// without violating `sub_image.image_rect` bounds against the active swapchain.
    pub fn set_video_size(&mut self, width: u32, height: u32) {
        self.screen.video_width = width.max(1);
        self.screen.video_height = height.max(1);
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
        } else {
            self.screen.yaw_radians = 0.0;
            self.screen.pitch_radians = 0.0;
            self.screen.vertical_offset_meters = 0.0;
        }
        self.recenter_events = self.recenter_events.saturating_add(1);
    }

    pub fn recenter_count(&self) -> u32 {
        self.recenter_events
    }

    pub fn resume_count(&self) -> u32 {
        self.resume_count
    }

    /// Formats a zero-personal-data summary with short tokens (< 32 chars) so `RedactedLog`
    /// never turns legitimate diagnostics into `[data]` (H1).
    pub fn diagnostics_summary(&self, frames_late: u64) -> String {
        let mut exts = Vec::new();
        let e = self.extensions;
        if e.android_surface_swapchain {
            exts.push("surface_swapchain");
        }
        if e.fb_android_surface_swapchain_create {
            exts.push("fb_surface_create");
        }
        if e.opengl_es_enable {
            exts.push("opengl_es");
        }
        if e.composition_layer_cylinder {
            exts.push("cylinder");
        }
        if e.fb_passthrough {
            exts.push("fb_passthrough");
        }
        if e.alpha_blend_supported {
            exts.push("alpha_blend");
        }
        if e.fb_display_refresh_rate {
            exts.push("fb_refresh_rate");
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

    pub fn is_passthrough_enabled(&self) -> bool {
        self.desired_passthrough
    }

    /// Polls real OpenXR actions, arbitrates controllers / external gamepad / slim bar, and
    /// applies clicked slim bar layout/passthrough/recenter actions directly in Rust.
    pub fn poll_auto_input(
        &mut self,
        external_gamepad_connected: bool,
        now_ns: i64,
    ) -> AutoInputResult {
        let focused = self.lifecycle().accepts_input();
        let (left, right) = if focused && let Some(ref actions) = self.actions {
            let space = match self.screen.lock_mode {
                LockMode::RoomLocal => self.local_space,
                LockMode::HeadFollow => self.view_space,
            };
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
        };
        let ctx = AutoInputContext {
            focused,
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

    /// Drains queued OpenXR events and advances `xrBeginSession` / `xrEndSession`.
    pub fn poll_events(&mut self) -> Result<SessionLifecycle, OpenXrError> {
        while let Some(event) = self.runtime.poll_event(self.instance)? {
            match event.ty {
                XR_TYPE_EVENT_DATA_INSTANCE_LOSS_PENDING => {
                    self.loss_pending = true;
                    self.exiting = true;
                }
                XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING => {
                    // SAFETY: OpenXR guarantees struct fits in XrEventDataBuffer for this ty.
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
                    // SAFETY: OpenXR guarantees struct fits in XrEventDataBuffer for this ty.
                    let changed = unsafe {
                        *(&event as *const XrEventDataBuffer)
                            .cast::<XrEventDataDisplayRefreshRateChangedFB>()
                    };
                    self.rate_guard
                        .note_runtime_rate(changed.to_display_refresh_rate);
                }
                XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED => {
                    // SAFETY: OpenXR guarantees struct fits in XrEventDataBuffer for this ty.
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

    /// Authoritative sleep/wake order of events (single owner):
    /// 1. `STOPPING`: calls `xrEndSession`, clears `session_running`, sets `had_stopping = true`
    ///    and sticky `stopping_pending = true`, and resets held inputs. Does NOT set
    ///    `needs_stream_rebind` here so `MediaCodec` stays parked on its draining sink during sleep
    ///    (`Game.onStop()` silences audio without closing `NvConnection`).
    /// 2. `IDLE`: `begin_tick()` returns `TickAction::NotRunning`; Java sleeps 60 ms.
    /// 3. `READY`: calls `xrBeginSession`, probes/applies refresh rate & passthrough, and ONLY
    ///    when `had_stopping` was true clears `had_stopping`, increments `resume_count`, and sets
    ///    `needs_stream_rebind = true`. Java immediately shows "Reconnecting" on the slim bar,
    ///    confirms `MediaCodec` is parked, recreates the video swapchain via
    ///    `recreate_video_swapchain` (avoiding stale pre-sleep `SurfaceSwapchain` consumers), and
    ///    reattaches `MediaCodec` via a planned restart + fresh IDR keyframe.
    fn handle_session_state(&mut self, state: i32) -> Result<(), OpenXrError> {
        self.session_state = state;
        match state {
            XR_SESSION_STATE_READY if !self.session_running => {
                self.runtime.begin_session(self.session)?;
                self.session_running = true;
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
            XR_SESSION_STATE_STOPPING => {
                if self.session_running {
                    self.runtime.end_session(self.session)?;
                    self.session_running = false;
                }
                self.had_stopping = true;
                self.stopping_pending = true;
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

    fn map_session_lost<T>(
        &mut self,
        res: Result<T, OpenXrError>,
    ) -> Result<Option<T>, OpenXrError> {
        match res {
            Ok(v) => Ok(Some(v)),
            Err(OpenXrError::XrCallFailed(_, XR_ERROR_SESSION_LOST | XR_ERROR_INSTANCE_LOST)) => {
                self.loss_pending = true;
                self.exiting = true;
                self.session_running = false;
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// First half of a frame tick (C3): polls events, waits on `xrWaitFrame`, calls `xrBeginFrame`,
    /// counts late frames against `predicted_display_period`, and applies deferred `LOCAL` recenter.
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

        let wait_res = self.runtime.wait_frame(self.session);
        let Some(frame_state) = self.map_session_lost(wait_res)? else {
            return Ok(TickAction::SessionLost);
        };
        let begin_res = self.runtime.begin_frame(self.session);
        if self.map_session_lost(begin_res)?.is_none() {
            return Ok(TickAction::SessionLost);
        }

        self.in_frame = true;
        self.last_display_time = frame_state.predicted_display_time;
        if frame_state.predicted_display_period > 0 {
            self.last_display_period = frame_state.predicted_display_period;
        }
        let now = Instant::now();
        if let Some(prev) = self.last_frame_instant
            && self.last_display_period > 0
            && (now.saturating_duration_since(prev).as_nanos() as i64)
                > (self.last_display_period.saturating_mul(3)) / 2
        {
            self.frames_late = self.frames_late.saturating_add(1);
        }
        self.last_frame_instant = Some(now);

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

    /// Second half of a frame tick (C3): submits the opaque stream layer and optional
    /// premultiplied-alpha slim 6-button bar layer (`bar_layer_config` 1:1 with `768x96`).
    pub fn end_tick(&mut self, should_render: bool) -> Result<FrameOutcome, OpenXrError> {
        if !self.in_frame {
            return Ok(FrameOutcome::NotRunning);
        }
        self.in_frame = false;
        let (display_time, display_period) = (self.last_display_time, self.last_display_period);

        if !should_render {
            let res = self.runtime.end_frame(
                self.session,
                display_time,
                self.screen.blend_mode,
                None,
                &[],
            );
            if self.map_session_lost(res)?.is_none() {
                return Ok(FrameOutcome::SessionLost);
            }
            return Ok(FrameOutcome::SkippedRender {
                predicted_display_time: display_time,
            });
        }

        let space = match self.screen.lock_mode {
            LockMode::RoomLocal => self.local_space,
            LockMode::HeadFollow => self.view_space,
        };
        let primary_layer = self.screen.build_layer_with_extent(
            space,
            self.swapchain(),
            self.swapchain_width,
            self.swapchain_height,
            self.extensions.composition_layer_cylinder,
            false,
        );
        let bar_sc = self.bar_swapchain();
        let bar_layer = (bar_sc != XR_NULL_HANDLE).then(|| {
            bar_layer_config(self.screen).build_layer_with_alpha(space, bar_sc, false, true)
        });

        let is_cylinder = matches!(primary_layer, ScreenLayer::Cylinder(_));
        let underlay = self.passthrough.underlay_header();
        let mut layers: Vec<&ScreenLayer> = Vec::with_capacity(2);
        layers.push(&primary_layer);
        if let Some(ref b) = bar_layer {
            layers.push(b);
        }
        let layer_count = layers.len() as u8;

        let res = self.runtime.end_frame(
            self.session,
            display_time,
            self.screen.blend_mode,
            underlay,
            &layers,
        );
        if self.map_session_lost(res)?.is_none() {
            return Ok(FrameOutcome::SessionLost);
        }

        self.frames_submitted = self.frames_submitted.saturating_add(1);
        Ok(FrameOutcome::Submitted {
            predicted_display_time: display_time,
            predicted_display_period: display_period,
            is_cylinder,
            layer_count,
        })
    }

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
            if self.session_state == XR_SESSION_STATE_STOPPING {
                let _ = self.runtime.end_session(self.session);
                self.session_running = false;
            } else if self.runtime.request_exit_session(self.session).is_ok() {
                // Drain boundedly until the runtime emits STOPPING -> poll_events() calls
                // xrEndSession cleanly before xrDestroySession (prevents stale Android XR CPM
                // client state when leaving and re-entering Big Screen in the same process).
                for step in 0..25 {
                    let _ = self.poll_events();
                    if !self.session_running || self.exiting || self.loss_pending {
                        break;
                    }
                    if step < 24 {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            }
        }
        if let Some(actions) = self.actions.take() {
            actions.destroy(&mut self.runtime);
        }
        if let Some(bar) = self.bar_backing.take() {
            bar.destroy(&mut self.runtime, self.surface_hooks);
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

    #[test]
    fn stopping_does_not_rebind_until_ready_returns() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        fake.push_session_state(XR_SESSION_STATE_READY);
        fake.push_session_state(XR_SESSION_STATE_FOCUSED);
        let mut session = OpenXrScreenSession::open(fake, SessionConfig::default()).unwrap();
        assert!(matches!(
            session.tick_frame().unwrap(),
            FrameOutcome::Submitted { .. }
        ));

        // Headset sleeps: STOPPING + IDLE must signal stopping WITHOUT rebinding the decoder!
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_STOPPING);
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_IDLE);
        assert_eq!(session.tick_frame().unwrap(), FrameOutcome::NotRunning);
        assert!(session.take_stopping_event());
        assert!(!session.take_stopping_event());
        assert!(
            !session.take_stream_rebind_needed(),
            "STOPPING must NOT trigger rebind while headset is asleep"
        );

        // Headset wakes: READY triggers stream rebind once; recreating the video swapchain
        // produces a brand-new Surface handle and destroys the old one cleanly.
        let before_surface = session.surface_ptr();
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_READY);
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_FOCUSED);
        assert!(matches!(
            session.tick_frame().unwrap(),
            FrameOutcome::Submitted { .. }
        ));
        assert_eq!(session.resume_count(), 1);
        assert!(session.take_stream_rebind_needed());
        assert!(!session.take_stream_rebind_needed());
        let after_surface = session.recreate_video_swapchain(1920, 1080).unwrap();
        assert!(!after_surface.is_null());
        assert_ne!(after_surface, before_surface);

        // Rapid second sleep/wake cycle also succeeds and leaks zero XR objects on drop.
        let leaks = session.runtime_mut().leak_tracker();
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_STOPPING);
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_IDLE);
        assert_eq!(session.tick_frame().unwrap(), FrameOutcome::NotRunning);
        assert!(session.take_stopping_event());
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_READY);
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_FOCUSED);
        assert!(matches!(
            session.tick_frame().unwrap(),
            FrameOutcome::Submitted { .. }
        ));
        assert_eq!(session.resume_count(), 2);
        assert!(session.take_stream_rebind_needed());
        let third_surface = session.recreate_video_swapchain(1920, 1080).unwrap();
        assert_ne!(third_surface, after_surface);
        drop(session);
        assert_eq!(leaks.live_objects(), 0);

        // Dropping a READY/VISIBLE session (such as probe exit) must NOT call xrEndSession
        // outside STOPPING (avoids XR_ERROR_SESSION_NOT_STOPPING on Android XR).
        let mut probe_fake = FakeOpenXrRuntime::quest3_like();
        let end_calls = probe_fake.end_session_calls();
        probe_fake.push_session_state(XR_SESSION_STATE_READY);
        probe_fake.push_session_state(XR_SESSION_STATE_VISIBLE);
        let mut probe_sess =
            OpenXrScreenSession::open(probe_fake, SessionConfig::default()).unwrap();
        assert!(matches!(
            probe_sess.tick_frame().unwrap(),
            FrameOutcome::Submitted { .. }
        ));
        drop(probe_sess);
        assert_eq!(*end_calls.lock().unwrap(), 0);

        // When a running session exits on a runtime that responds to xrRequestExitSession with
        // STOPPING (e.g. Android XR / Quest), Drop must call xrRequestExitSession -> poll STOPPING
        // -> xrEndSession before destroying the session so re-entering Big Screen works cleanly.
        let mut exit_fake = FakeOpenXrRuntime::quest3_like();
        exit_fake.emit_stopping_on_exit_request = true;
        let req_calls = exit_fake.request_exit_calls();
        let end_calls2 = exit_fake.end_session_calls();
        let exit_leaks = exit_fake.leak_tracker();
        exit_fake.push_session_state(XR_SESSION_STATE_READY);
        exit_fake.push_session_state(XR_SESSION_STATE_VISIBLE);
        let mut exit_sess = OpenXrScreenSession::open(exit_fake, SessionConfig::default()).unwrap();
        assert!(matches!(
            exit_sess.tick_frame().unwrap(),
            FrameOutcome::Submitted { .. }
        ));
        drop(exit_sess);
        assert_eq!(*req_calls.lock().unwrap(), 1);
        assert_eq!(*end_calls2.lock().unwrap(), 1);
        assert_eq!(exit_leaks.live_objects(), 0);
    }

    #[test]
    fn lifecycle_cylinder_quad_skip_gles_fallback_and_missing_ext_clean_up() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        fake.push_session_state(XR_SESSION_STATE_READY);
        fake.push_session_state(XR_SESSION_STATE_FOCUSED);
        let mut vm_dummy = 1usize;
        let mut ctx_dummy = 2usize;
        let cfg = SessionConfig {
            screen: ScreenConfig {
                curve: 0.6,
                ..ScreenConfig::default()
            },
            android: Some(AndroidInit {
                application_vm: (&mut vm_dummy as *mut usize).cast(),
                loader_context: (&mut ctx_dummy as *mut usize).cast(),
                activity: (&mut ctx_dummy as *mut usize).cast(),
            }),
            ..SessionConfig::default()
        };
        let mut session = OpenXrScreenSession::open(fake, cfg).unwrap();
        assert!(!session.surface_ptr().is_null());
        assert!(matches!(
            session.tick_frame().unwrap(),
            FrameOutcome::Submitted {
                is_cylinder: true,
                ..
            }
        ));

        let mut flat = session.screen();
        flat.curve = 0.0;
        flat.blend_mode = BlendMode::PassthroughAlpha;
        session.set_screen(flat);
        assert!(matches!(
            session.tick_frame().unwrap(),
            FrameOutcome::Submitted {
                is_cylinder: false,
                ..
            }
        ));

        session.runtime_mut().next_should_render = false;
        assert!(matches!(
            session.tick_frame().unwrap(),
            FrameOutcome::SkippedRender { .. }
        ));

        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_STOPPING);
        session
            .runtime_mut()
            .push_session_state(XR_SESSION_STATE_EXITING);
        assert_eq!(session.tick_frame().unwrap(), FrameOutcome::Exited);
        let leaks = session.runtime_mut().leak_tracker();
        drop(session);
        assert_eq!(leaks.live_objects(), 0);

        // Runtime without cylinder falls back to quad.
        let mut no_cyl = FakeOpenXrRuntime::without_cylinder();
        no_cyl.push_session_state(XR_SESSION_STATE_READY);
        let mut s2 = OpenXrScreenSession::open(no_cyl, SessionConfig::default()).unwrap();
        assert!(matches!(
            s2.tick_frame().unwrap(),
            FrameOutcome::Submitted {
                is_cylinder: false,
                ..
            }
        ));

        // Steam Frame / Lepton GLES fallback acquires, releases, submits, and cleans up.
        let mut lepton = FakeOpenXrRuntime::steam_frame_lepton_without_surface_swapchain();
        let leaks_l = lepton.leak_tracker();
        lepton.push_session_state(XR_SESSION_STATE_READY);
        let mut s3 = OpenXrScreenSession::open(lepton, SessionConfig::default()).unwrap();
        assert_eq!(
            s3.video_surface_path(),
            VideoSurfacePath::GlesSurfaceTextureFallback
        );
        assert_eq!(s3.acquire_fallback_texture().unwrap(), 101);
        s3.release_fallback_texture().unwrap();
        assert!(matches!(
            s3.tick_frame().unwrap(),
            FrameOutcome::Submitted {
                is_cylinder: true,
                ..
            }
        ));
        drop(s3);
        assert_eq!(leaks_l.live_objects(), 0);

        // Missing both surface swapchain and GLES fails cleanly.
        let missing = FakeOpenXrRuntime::with_extensions(&["XR_KHR_composition_layer_cylinder"]);
        assert_eq!(
            OpenXrScreenSession::open(missing, SessionConfig::default()).err(),
            Some(OpenXrError::ExtensionMissing(
                XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT
            ))
        );
    }

    #[test]
    fn dynamic_video_size_updates_layer_aspect_and_preserves_swapchain_rect() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        fake.push_session_state(XR_SESSION_STATE_READY);
        fake.push_session_state(XR_SESSION_STATE_FOCUSED);
        let mut session = OpenXrScreenSession::open(fake, SessionConfig::default()).unwrap();
        // Starts 1920x1080 (16:9).
        assert!(matches!(
            session.tick_frame().unwrap(),
            FrameOutcome::Submitted { .. }
        ));
        // Mid-stream resize to 21:9 (2560x1080), then 16:10 (2560x1600), then 32:9 (3840x1080),
        // including a user layout tweak via set_screen() which must NOT clobber video aspect.
        for (w, h, want) in [
            (2560u32, 1080u32, 2560.0 / 1080.0),
            (2560u32, 1600u32, 16.0 / 10.0),
            (3840u32, 1080u32, 32.0 / 9.0),
        ] {
            session.set_video_size(w, h);
            let mut tweak = session.screen();
            tweak.width_meters = 3.0;
            session.set_screen(tweak);
            assert!(matches!(
                session.tick_frame().unwrap(),
                FrameOutcome::Submitted { .. }
            ));
            let Some(ScreenLayer::Cylinder(c)) =
                session.runtime_mut().submitted_frames.last().unwrap().layer
            else {
                panic!("expected cylinder layer");
            };
            assert!((c.aspect_ratio - want).abs() < 1e-4, "{w}x{h}");
            assert_eq!(c.sub_image.image_rect.extent.width, 1920);
            assert_eq!(c.sub_image.image_rect.extent.height, 1080);
        }
    }

    #[test]
    fn passthrough_refresh_rate_recenter_actions_and_session_lost() {
        let mut fake = FakeOpenXrRuntime::quest3_like();
        let leaks = fake.leak_tracker();
        let rate_log = fake.rate_log();
        fake.push_session_state(XR_SESSION_STATE_READY);
        fake.push_session_state(XR_SESSION_STATE_FOCUSED);

        let mut session = OpenXrScreenSession::open(fake, SessionConfig::default()).unwrap();
        assert!(session.set_passthrough_enabled(true).unwrap());
        assert_eq!(
            session.request_stream_refresh_rate(60.0, true).unwrap(),
            None
        );
        assert!(matches!(
            session.tick_frame().unwrap(),
            FrameOutcome::Submitted { .. }
        ));
        assert_eq!(session.display_refresh_rate_hz(), Some(120.0));
        assert!(session.runtime_mut().submitted_frames[0].has_passthrough_underlay);

        // Runtime-initiated rate change updates diagnostics.
        session.runtime_mut().push_refresh_rate_changed(120.0, 90.0);
        session.poll_events().unwrap();
        assert_eq!(session.display_refresh_rate_hz(), Some(90.0));

        // Real OpenXR action polling + head-pose recenter + LOCAL-only space reset.
        let auto = session.poll_auto_input(false, 1_000);
        assert_eq!(auto.target, InputTarget::StreamGamepad);
        assert_eq!(session.runtime_mut().synced_action_count, 1);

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

        let before = session.recenter_count();
        session
            .runtime_mut()
            .push_reference_space_change(XR_REFERENCE_SPACE_TYPE_STAGE);
        session.poll_events().unwrap();
        assert_eq!(session.recenter_count(), before);
        session
            .runtime_mut()
            .push_reference_space_change(XR_REFERENCE_SPACE_TYPE_LOCAL);
        session.poll_events().unwrap();
        assert_eq!(session.recenter_count(), before + 1);
        assert_eq!(session.screen().yaw_radians, 0.0);

        let diag = session.diagnostics_summary(2);
        assert!(diag.contains("runtime: FakeOpenXR") && diag.contains("refresh_hz: 90.0 Hz"));
        assert!(diag.contains("frames_late: 2"));

        session.runtime_mut().fail_next_wait_with_session_lost = true;
        assert_eq!(session.tick_frame().unwrap(), FrameOutcome::SessionLost);
        assert_eq!(session.lifecycle(), SessionLifecycle::LossPending);

        drop(session);
        assert_eq!(leaks.live_objects(), 0);
        assert_eq!(rate_log.lock().unwrap().as_slice(), &[120.0, 0.0]);
    }
}
