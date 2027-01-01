//! OpenXR screen session lifecycle: extension negotiation, MediaCodec `Surface` swapchain
//! ownership, event polling, and per-frame quad/cylinder layer submission.

use crate::abi::*;
use crate::runtime::{OpenXrError, OpenXrRuntime};
use crate::screen::{LockMode, ScreenConfig, ScreenLayer};
use std::ffi::c_void;

/// Android JVM and Activity/Context pointers passed to `xrInitializeLoaderKHR` and
/// `XR_KHR_android_create_instance`.
#[derive(Clone, Copy, Debug)]
pub struct AndroidInit {
    pub application_vm: *mut c_void,
    pub application_context: *mut c_void,
}

/// Configuration used to open an [`OpenXrScreenSession`].
#[derive(Clone, Copy, Debug)]
pub struct SessionConfig {
    pub app_name: &'static str,
    pub screen: ScreenConfig,
    pub android: Option<AndroidInit>,
    /// Optional graphics binding struct pointer chained into `XrSessionCreateInfo.next`
    /// (e.g., `XrGraphicsBindingOpenGLESAndroidKHR` or `XrGraphicsBindingVulkanKHR`).
    pub graphics_binding_next: *const c_void,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            app_name: "Nightjar",
            screen: ScreenConfig::default(),
            android: None,
            graphics_binding_next: std::ptr::null(),
        }
    }
}

/// Extensions discovered and enabled on the active OpenXR instance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NegotiatedExtensions {
    pub android_surface_swapchain: bool,
    pub fb_android_surface_swapchain_create: bool,
    pub android_create_instance: bool,
    pub composition_layer_cylinder: bool,
    pub fb_passthrough: bool,
    pub fb_display_refresh_rate: bool,
    pub ext_hand_tracking: bool,
    pub fb_hand_tracking_aim: bool,
}

/// High-level session lifecycle state derived from `XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionLifecycle {
    Idle,
    Running,
    /// Runtime entered `STOPPING`; callers should detach/flush `MediaCodec` to avoid Quest 3
    /// `[SurfaceUtils] disconnecting from surface` stalls on resume.
    Stopping,
    Exiting,
}

/// Outcome of one [`OpenXrScreenSession::tick_frame`] step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameOutcome {
    /// Session is not yet running (`IDLE` / `STOPPING`); no OpenXR frame was waited on.
    NotRunning,
    /// Runtime reported `should_render == XR_FALSE`; ended frame with zero layers.
    SkippedRender { predicted_display_time: XrTime },
    /// Submitted the active quad or cylinder composition layer to the compositor.
    Submitted {
        predicted_display_time: XrTime,
        predicted_display_period: XrDuration,
        is_cylinder: bool,
    },
    /// Runtime requested exit or reported instance/session loss.
    Exited,
}

/// Owns an OpenXR instance, session, reference spaces, and an Android `Surface` swapchain fed
/// directly by `MediaCodecDecoderRenderer`.
pub struct OpenXrScreenSession<R: OpenXrRuntime> {
    runtime: R,
    instance: XrInstance,
    system_id: XrSystemId,
    session: XrSession,
    local_space: XrSpace,
    view_space: XrSpace,
    swapchain: XrSwapchain,
    surface: *mut c_void,
    swapchain_width: u32,
    swapchain_height: u32,
    extensions: NegotiatedExtensions,
    screen: ScreenConfig,
    session_state: i32,
    session_running: bool,
    exiting: bool,
}

impl<R: OpenXrRuntime> OpenXrScreenSession<R> {
    /// Opens an OpenXR session and creates the `XR_KHR_android_surface_swapchain` backing
    /// Nightjar's video `Surface`.
    pub fn open(mut runtime: R, config: SessionConfig) -> Result<Self, OpenXrError> {
        let screen = config.screen.sanitized();
        if let Some(android) = config.android {
            if android.application_vm.is_null() || android.application_context.is_null() {
                return Err(OpenXrError::InvalidConfig(
                    "Android JavaVM and Context must be non-null",
                ));
            }
            runtime
                .initialize_loader_android(android.application_vm, android.application_context)?;
        }

        let available = runtime.enumerate_instance_extensions()?;
        let has = |name: &str| available.iter().any(|ext| ext == name);

        if !has(XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT) {
            return Err(OpenXrError::ExtensionMissing(
                XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT,
            ));
        }

        let mut enabled: Vec<&str> = vec![XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT];
        let fb_android_surface_swapchain_create = has(XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT);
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
        // Recorded now for probe diagnostics and Slices 3–4; only enabled when used.
        let extensions = NegotiatedExtensions {
            android_surface_swapchain: true,
            fb_android_surface_swapchain_create,
            android_create_instance,
            composition_layer_cylinder,
            fb_passthrough: has(XR_FB_PASSTHROUGH_EXT),
            fb_display_refresh_rate: has(XR_FB_DISPLAY_REFRESH_RATE_EXT),
            ext_hand_tracking: has(XR_EXT_HAND_TRACKING_EXT),
            fb_hand_tracking_aim: has(XR_FB_HAND_TRACKING_AIM_EXT),
        };
        let fb_surface_flags = fb_android_surface_swapchain_create.then_some(
            XR_ANDROID_SURFACE_SWAPCHAIN_SYNCHRONOUS_BIT_FB
                | XR_ANDROID_SURFACE_SWAPCHAIN_USE_TIMESTAMPS_BIT_FB,
        );

        let android_pair = if android_create_instance {
            config
                .android
                .map(|a| (a.application_vm, a.application_context))
        } else {
            None
        };

        let instance = runtime.create_instance(config.app_name, &enabled, android_pair)?;

        let setup_res = (|| -> Result<
            (XrSystemId, XrSession, XrSpace, XrSpace, XrSwapchain, *mut c_void),
            OpenXrError,
        > {
            let system_id = runtime.get_hmd_system(instance)?;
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
            let (swapchain, surface) = match runtime.create_android_surface_swapchain(
                session,
                screen.video_width,
                screen.video_height,
                fb_surface_flags,
            ) {
                Ok(pair) => pair,
                Err(e) => {
                    runtime.destroy_space(view_space);
                    runtime.destroy_space(local_space);
                    runtime.destroy_session(session);
                    return Err(e);
                }
            };
            Ok((system_id, session, local_space, view_space, swapchain, surface))
        })();

        let (system_id, session, local_space, view_space, swapchain, surface) = match setup_res {
            Ok(v) => v,
            Err(e) => {
                runtime.destroy_instance(instance);
                return Err(e);
            }
        };

        Ok(Self {
            runtime,
            instance,
            system_id,
            session,
            local_space,
            view_space,
            swapchain,
            surface,
            swapchain_width: screen.video_width,
            swapchain_height: screen.video_height,
            extensions,
            screen,
            session_state: XR_SESSION_STATE_IDLE,
            session_running: false,
            exiting: false,
        })
    }

    /// Raw Android `Surface` (`jobject`) created by `xrCreateSwapchainAndroidSurfaceKHR`.
    /// Hand this directly to `MediaCodecDecoderRenderer.setRenderTarget(surface, width, height)`.
    pub fn surface_ptr(&self) -> *mut c_void {
        self.surface
    }

    pub fn system_id(&self) -> XrSystemId {
        self.system_id
    }

    pub fn swapchain(&self) -> XrSwapchain {
        self.swapchain
    }

    pub fn negotiated_extensions(&self) -> NegotiatedExtensions {
        self.extensions
    }

    pub fn screen(&self) -> ScreenConfig {
        self.screen
    }

    pub fn lifecycle(&self) -> SessionLifecycle {
        if self.exiting {
            SessionLifecycle::Exiting
        } else if self.session_state == XR_SESSION_STATE_STOPPING {
            SessionLifecycle::Stopping
        } else if self.session_running {
            SessionLifecycle::Running
        } else {
            SessionLifecycle::Idle
        }
    }

    /// Updates virtual screen size, distance, curvature, orientation, lock mode, and blend mode.
    /// Does not touch the swapchain; call [`Self::reconfigure_video_size`] if the stream's pixel
    /// resolution changed.
    pub fn set_screen(&mut self, mut next: ScreenConfig) {
        next.video_width = self.swapchain_width;
        next.video_height = self.swapchain_height;
        self.screen = next.sanitized();
    }

    /// Recreates the Android `Surface` swapchain when the host stream changes resolution.
    /// Returns the new `Surface` pointer for `MediaCodecDecoderRenderer.setRenderTarget`.
    pub fn reconfigure_video_size(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<*mut c_void, OpenXrError> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.swapchain_width && height == self.swapchain_height {
            return Ok(self.surface);
        }
        let fb_surface_flags = self
            .extensions
            .fb_android_surface_swapchain_create
            .then_some(
                XR_ANDROID_SURFACE_SWAPCHAIN_SYNCHRONOUS_BIT_FB
                    | XR_ANDROID_SURFACE_SWAPCHAIN_USE_TIMESTAMPS_BIT_FB,
            );
        let (new_swapchain, new_surface) = self.runtime.create_android_surface_swapchain(
            self.session,
            width,
            height,
            fb_surface_flags,
        )?;
        self.runtime.destroy_swapchain(self.swapchain);
        self.swapchain = new_swapchain;
        self.surface = new_surface;
        self.swapchain_width = width;
        self.swapchain_height = height;
        self.screen.video_width = width;
        self.screen.video_height = height;
        Ok(self.surface)
    }

    /// Drains queued OpenXR events and advances `xrBeginSession` / `xrEndSession`.
    pub fn poll_events(&mut self) -> Result<SessionLifecycle, OpenXrError> {
        while let Some(event) = self.runtime.poll_event(self.instance)? {
            match event.ty {
                XR_TYPE_EVENT_DATA_INSTANCE_LOSS_PENDING => {
                    self.exiting = true;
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

    fn handle_session_state(&mut self, state: i32) -> Result<(), OpenXrError> {
        self.session_state = state;
        match state {
            XR_SESSION_STATE_READY => {
                if !self.session_running {
                    self.runtime.begin_session(self.session)?;
                    self.session_running = true;
                }
            }
            XR_SESSION_STATE_STOPPING => {
                if self.session_running {
                    self.runtime.end_session(self.session)?;
                    self.session_running = false;
                }
            }
            XR_SESSION_STATE_EXITING | XR_SESSION_STATE_LOSS_PENDING => {
                self.session_running = false;
                self.exiting = true;
            }
            _ => {}
        }
        Ok(())
    }

    /// Runs one compositor tick: polls events, waits/begins the OpenXR frame, and submits the
    /// MediaCodec-backed quad or cylinder layer to `xrEndFrame`.
    pub fn tick_frame(&mut self) -> Result<FrameOutcome, OpenXrError> {
        match self.poll_events()? {
            SessionLifecycle::Exiting => return Ok(FrameOutcome::Exited),
            SessionLifecycle::Idle | SessionLifecycle::Stopping => {
                return Ok(FrameOutcome::NotRunning);
            }
            SessionLifecycle::Running => {}
        }

        let frame_state = self.runtime.wait_frame(self.session)?;
        self.runtime.begin_frame(self.session)?;

        if frame_state.should_render == XR_FALSE {
            self.runtime.end_frame(
                self.session,
                frame_state.predicted_display_time,
                self.screen.blend_mode,
                None,
            )?;
            return Ok(FrameOutcome::SkippedRender {
                predicted_display_time: frame_state.predicted_display_time,
            });
        }

        let space = match self.screen.lock_mode {
            LockMode::RoomLocal => self.local_space,
            LockMode::HeadFollow => self.view_space,
        };
        let layer = self.screen.build_layer(
            space,
            self.swapchain,
            self.extensions.composition_layer_cylinder,
        );
        let is_cylinder = matches!(layer, ScreenLayer::Cylinder(_));

        self.runtime.end_frame(
            self.session,
            frame_state.predicted_display_time,
            self.screen.blend_mode,
            Some(&layer),
        )?;

        Ok(FrameOutcome::Submitted {
            predicted_display_time: frame_state.predicted_display_time,
            predicted_display_period: frame_state.predicted_display_period,
            is_cylinder,
        })
    }

    #[cfg(test)]
    pub(crate) fn runtime_mut(&mut self) -> &mut R {
        &mut self.runtime
    }
}

impl<R: OpenXrRuntime> Drop for OpenXrScreenSession<R> {
    fn drop(&mut self) {
        if self.session_running {
            let _ = self.runtime.end_session(self.session);
            self.session_running = false;
        }
        self.runtime.destroy_swapchain(self.swapchain);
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
                application_context: (&mut ctx_dummy as *mut usize).cast(),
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
    fn rejects_runtime_missing_android_surface_swapchain() {
        let fake = FakeOpenXrRuntime::with_extensions(&["XR_KHR_composition_layer_cylinder"]);
        let err = OpenXrScreenSession::open(fake, SessionConfig::default())
            .err()
            .expect("should fail without android surface swapchain");
        assert_eq!(
            err,
            OpenXrError::ExtensionMissing(XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT)
        );
    }
}
