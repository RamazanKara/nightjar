//! Deterministic in-memory OpenXR runtime for unit tests without a headset.

use crate::abi::*;
use crate::runtime::{OpenXrError, OpenXrRuntime};
use crate::screen::{BlendMode, ScreenLayer};
use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub struct RecordedFrame {
    pub display_time: XrTime,
    pub blend_mode: BlendMode,
    pub has_passthrough_underlay: bool,
    pub layer: Option<ScreenLayer>,
    pub overlay_layer: Option<ScreenLayer>,
}

#[derive(Clone, Default)]
pub struct LeakTracker {
    inner: Arc<Mutex<LiveCounts>>,
}

#[derive(Default)]
struct LiveCounts {
    instances: HashSet<XrInstance>,
    sessions: HashSet<XrSession>,
    spaces: HashSet<XrSpace>,
    swapchains: HashSet<XrSwapchain>,
    passthroughs: HashSet<XrPassthroughFB>,
    passthrough_layers: HashSet<XrPassthroughLayerFB>,
    action_sets: HashSet<XrActionSet>,
    actions: HashSet<XrAction>,
}

impl LeakTracker {
    pub fn live_objects(&self) -> usize {
        let g = self.inner.lock().expect("lock");
        g.instances.len()
            + g.sessions.len()
            + g.spaces.len()
            + g.swapchains.len()
            + g.passthroughs.len()
            + g.passthrough_layers.len()
            + g.action_sets.len()
            + g.actions.len()
    }
}

pub struct FakeOpenXrRuntime {
    extensions: Vec<String>,
    next_id: u64,
    next_surface_addr: usize,
    frame_clock_ns: XrTime,
    frame_period_ns: XrDuration,
    pub next_should_render: bool,
    pub fail_next_wait_with_session_lost: bool,
    pub head_pose: XrPosef,
    pub synced_action_count: u32,
    loader_initialized: bool,
    session_running: bool,
    frame_waited: bool,
    frame_begun: bool,
    active_session: XrSession,
    events: VecDeque<XrEventDataBuffer>,
    pub submitted_frames: Vec<RecordedFrame>,
    leaks: LeakTracker,
    current_refresh_hz: f32,
    requested_rates: Arc<Mutex<Vec<f32>>>,
}

impl FakeOpenXrRuntime {
    pub fn with_extensions(exts: &[&str]) -> Self {
        Self {
            extensions: exts.iter().map(|s| (*s).to_string()).collect(),
            next_id: 1,
            next_surface_addr: 0x1000,
            frame_clock_ns: 1_000_000_000,
            frame_period_ns: 11_111_111, // ~90 Hz
            next_should_render: true,
            fail_next_wait_with_session_lost: false,
            head_pose: XrPosef::IDENTITY,
            synced_action_count: 0,
            loader_initialized: false,
            session_running: false,
            frame_waited: false,
            frame_begun: false,
            active_session: XR_NULL_HANDLE,
            events: VecDeque::new(),
            submitted_frames: Vec::new(),
            leaks: LeakTracker::default(),
            current_refresh_hz: 72.0,
            requested_rates: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn rate_log(&self) -> Arc<Mutex<Vec<f32>>> {
        self.requested_rates.clone()
    }

    /// Simulates a Meta Quest 3 / Steam Frame Lepton runtime advertising all relevant extensions.
    pub fn quest3_like() -> Self {
        Self::with_extensions(&[
            XR_KHR_ANDROID_CREATE_INSTANCE_EXT,
            XR_KHR_OPENGL_ES_ENABLE_EXT,
            XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT,
            XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT,
            XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT,
            XR_FB_PASSTHROUGH_EXT,
            XR_FB_DISPLAY_REFRESH_RATE_EXT,
            XR_EXT_HAND_TRACKING_EXT,
            XR_FB_HAND_TRACKING_AIM_EXT,
        ])
    }

    /// Simulates a Steam Frame / Lepton runtime where SteamVR omits `XR_KHR_android_surface_swapchain`.
    pub fn steam_frame_lepton_without_surface_swapchain() -> Self {
        Self::with_extensions(&[
            XR_KHR_ANDROID_CREATE_INSTANCE_EXT,
            XR_KHR_OPENGL_ES_ENABLE_EXT,
            XR_KHR_COMPOSITION_LAYER_CYLINDER_EXT,
            XR_FB_DISPLAY_REFRESH_RATE_EXT,
            XR_EXT_HAND_TRACKING_EXT,
        ])
    }

    /// Simulates a minimal Android OpenXR runtime without cylinder composition layers.
    pub fn without_cylinder() -> Self {
        Self::with_extensions(&[
            XR_KHR_ANDROID_CREATE_INSTANCE_EXT,
            XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXT,
        ])
    }

    pub fn push_session_state(&mut self, state: i32) {
        let mut buf = XrEventDataBuffer::empty();
        let changed = XrEventDataSessionStateChanged {
            ty: XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED,
            next: std::ptr::null(),
            // Sentinel 0 is patched to `active_session` on poll_event if queued before open().
            session: self.active_session,
            state,
            time: self.frame_clock_ns,
        };
        // SAFETY: XrEventDataSessionStateChanged fits inside XrEventDataBuffer (tested in abi.rs).
        unsafe {
            std::ptr::write(
                (&mut buf as *mut XrEventDataBuffer).cast::<XrEventDataSessionStateChanged>(),
                changed,
            );
        }
        self.events.push_back(buf);
    }

    pub fn push_reference_space_change(&mut self, space_type: i32) {
        self.push_reference_space_change_at(space_type, self.frame_clock_ns);
    }

    pub fn push_reference_space_change_at(&mut self, space_type: i32, change_time: XrTime) {
        let mut buf = XrEventDataBuffer::empty();
        let ev = XrEventDataReferenceSpaceChangePending {
            ty: XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING,
            next: std::ptr::null(),
            session: self.active_session,
            reference_space_type: space_type,
            change_time,
            pose_valid: XR_TRUE,
            pose_in_previous_space: XrPosef::IDENTITY,
        };
        // SAFETY: XrEventDataReferenceSpaceChangePending fits inside XrEventDataBuffer.
        unsafe {
            std::ptr::write(
                (&mut buf as *mut XrEventDataBuffer)
                    .cast::<XrEventDataReferenceSpaceChangePending>(),
                ev,
            );
        }
        self.events.push_back(buf);
    }

    pub fn push_refresh_rate_changed(&mut self, from_hz: f32, to_hz: f32) {
        let mut buf = XrEventDataBuffer::empty();
        let ev = XrEventDataDisplayRefreshRateChangedFB {
            ty: XR_TYPE_EVENT_DATA_DISPLAY_REFRESH_RATE_CHANGED_FB,
            next: std::ptr::null(),
            from_display_refresh_rate: from_hz,
            to_display_refresh_rate: to_hz,
        };
        // SAFETY: XrEventDataDisplayRefreshRateChangedFB fits inside XrEventDataBuffer.
        unsafe {
            std::ptr::write(
                (&mut buf as *mut XrEventDataBuffer)
                    .cast::<XrEventDataDisplayRefreshRateChangedFB>(),
                ev,
            );
        }
        self.events.push_back(buf);
    }

    pub fn leak_tracker(&self) -> LeakTracker {
        self.leaks.clone()
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

impl OpenXrRuntime for FakeOpenXrRuntime {
    fn initialize_loader_android(
        &mut self,
        application_vm: *mut c_void,
        application_context: *mut c_void,
    ) -> Result<(), OpenXrError> {
        if application_vm.is_null() || application_context.is_null() {
            return Err(OpenXrError::XrCallFailed(
                "xrInitializeLoaderKHR",
                XR_ERROR_VALIDATION_FAILURE,
            ));
        }
        self.loader_initialized = true;
        Ok(())
    }

    fn enumerate_instance_extensions(&self) -> Result<Vec<String>, OpenXrError> {
        Ok(self.extensions.clone())
    }

    fn create_instance(
        &mut self,
        _app_name: &str,
        extensions: &[&str],
        _android_vm_and_activity: Option<(*mut c_void, *mut c_void)>,
    ) -> Result<XrInstance, OpenXrError> {
        for ext in extensions {
            if !self.extensions.iter().any(|e| e == ext) {
                return Err(OpenXrError::XrCallFailed(
                    "xrCreateInstance",
                    XR_ERROR_EXTENSION_NOT_PRESENT,
                ));
            }
        }
        let id = self.alloc_id();
        self.leaks.inner.lock().expect("lock").instances.insert(id);
        Ok(id)
    }

    fn destroy_instance(&mut self, instance: XrInstance) {
        self.leaks
            .inner
            .lock()
            .expect("lock")
            .instances
            .remove(&instance);
    }

    fn get_instance_properties(
        &self,
        _instance: XrInstance,
    ) -> Result<(String, XrVersion), OpenXrError> {
        Ok(("FakeOpenXR".into(), xr_make_version(1, 0, 34)))
    }

    fn get_hmd_system(&self, _instance: XrInstance) -> Result<XrSystemId, OpenXrError> {
        Ok(42)
    }

    fn get_gles_graphics_requirements(
        &self,
        _instance: XrInstance,
        _system_id: XrSystemId,
    ) -> Result<(), OpenXrError> {
        Ok(())
    }

    fn enumerate_environment_blend_modes(
        &self,
        _instance: XrInstance,
        _system_id: XrSystemId,
    ) -> Result<Vec<i32>, OpenXrError> {
        Ok(vec![
            XR_ENVIRONMENT_BLEND_MODE_OPAQUE,
            XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND,
        ])
    }

    fn create_session(
        &mut self,
        _instance: XrInstance,
        _system_id: XrSystemId,
        _graphics_binding_next: *const c_void,
    ) -> Result<XrSession, OpenXrError> {
        let id = self.alloc_id();
        self.active_session = id;
        self.leaks.inner.lock().expect("lock").sessions.insert(id);
        Ok(id)
    }

    fn destroy_session(&mut self, session: XrSession) {
        self.leaks
            .inner
            .lock()
            .expect("lock")
            .sessions
            .remove(&session);
    }

    fn begin_session(&mut self, _session: XrSession) -> Result<(), OpenXrError> {
        if self.session_running {
            return Err(OpenXrError::XrCallFailed(
                "xrBeginSession",
                XR_ERROR_SESSION_RUNNING,
            ));
        }
        self.session_running = true;
        Ok(())
    }

    fn end_session(&mut self, _session: XrSession) -> Result<(), OpenXrError> {
        if !self.session_running {
            return Err(OpenXrError::XrCallFailed(
                "xrEndSession",
                XR_ERROR_SESSION_NOT_RUNNING,
            ));
        }
        self.session_running = false;
        Ok(())
    }

    fn create_reference_space(
        &mut self,
        _session: XrSession,
        _space_type: i32,
    ) -> Result<XrSpace, OpenXrError> {
        let id = self.alloc_id();
        self.leaks.inner.lock().expect("lock").spaces.insert(id);
        Ok(id)
    }

    fn destroy_space(&mut self, space: XrSpace) {
        self.leaks.inner.lock().expect("lock").spaces.remove(&space);
    }

    fn create_android_surface_swapchain(
        &mut self,
        _session: XrSession,
        width: u32,
        height: u32,
        fb_surface_flags: Option<XrAndroidSurfaceSwapchainFlagsFB>,
    ) -> Result<(XrSwapchain, *mut c_void), OpenXrError> {
        if width == 0 || height == 0 {
            return Err(OpenXrError::XrCallFailed(
                "xrCreateSwapchainAndroidSurfaceKHR",
                XR_ERROR_VALIDATION_FAILURE,
            ));
        }
        if fb_surface_flags.is_some()
            && !self
                .extensions
                .iter()
                .any(|e| e == XR_FB_ANDROID_SURFACE_SWAPCHAIN_CREATE_EXT)
        {
            return Err(OpenXrError::XrCallFailed(
                "xrCreateSwapchainAndroidSurfaceKHR",
                XR_ERROR_EXTENSION_NOT_PRESENT,
            ));
        }
        let id = self.alloc_id();
        self.next_surface_addr += 0x10;
        let fake_surface = self.next_surface_addr as *mut c_void;
        self.leaks.inner.lock().expect("lock").swapchains.insert(id);
        Ok((id, fake_surface))
    }

    fn enumerate_swapchain_formats(&self, _session: XrSession) -> Result<Vec<i64>, OpenXrError> {
        Ok(vec![0x8058, GL_SRGB8_ALPHA8])
    }

    fn create_gles_swapchain(
        &mut self,
        _session: XrSession,
        width: u32,
        height: u32,
        _format: i64,
    ) -> Result<XrSwapchain, OpenXrError> {
        if width == 0 || height == 0 {
            return Err(OpenXrError::XrCallFailed(
                "xrCreateSwapchain",
                XR_ERROR_VALIDATION_FAILURE,
            ));
        }
        let id = self.alloc_id();
        self.leaks.inner.lock().expect("lock").swapchains.insert(id);
        Ok(id)
    }

    fn enumerate_gles_swapchain_images(
        &self,
        _swapchain: XrSwapchain,
    ) -> Result<Vec<u32>, OpenXrError> {
        Ok(vec![101, 102, 103])
    }

    fn acquire_swapchain_image(&mut self, _swapchain: XrSwapchain) -> Result<u32, OpenXrError> {
        Ok(0)
    }

    fn wait_swapchain_image(&mut self, _swapchain: XrSwapchain) -> Result<(), OpenXrError> {
        Ok(())
    }

    fn release_swapchain_image(&mut self, _swapchain: XrSwapchain) -> Result<(), OpenXrError> {
        Ok(())
    }

    fn destroy_swapchain(&mut self, swapchain: XrSwapchain) {
        self.leaks
            .inner
            .lock()
            .expect("lock")
            .swapchains
            .remove(&swapchain);
    }

    fn poll_event(
        &mut self,
        _instance: XrInstance,
    ) -> Result<Option<XrEventDataBuffer>, OpenXrError> {
        let Some(mut ev) = self.events.pop_front() else {
            return Ok(None);
        };
        if ev.ty == XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED {
            // SAFETY: event was written as XrEventDataSessionStateChanged.
            let changed = unsafe {
                &mut *(&mut ev as *mut XrEventDataBuffer).cast::<XrEventDataSessionStateChanged>()
            };
            if changed.session == XR_NULL_HANDLE {
                changed.session = self.active_session;
            }
        } else if ev.ty == XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING {
            // SAFETY: event was written as XrEventDataReferenceSpaceChangePending.
            let recenter = unsafe {
                &mut *(&mut ev as *mut XrEventDataBuffer)
                    .cast::<XrEventDataReferenceSpaceChangePending>()
            };
            if recenter.session == XR_NULL_HANDLE {
                recenter.session = self.active_session;
            }
        }
        Ok(Some(ev))
    }

    fn wait_frame(&mut self, _session: XrSession) -> Result<XrFrameState, OpenXrError> {
        if self.fail_next_wait_with_session_lost {
            self.fail_next_wait_with_session_lost = false;
            return Err(OpenXrError::XrCallFailed(
                "xrWaitFrame",
                XR_ERROR_SESSION_LOST,
            ));
        }
        if !self.session_running {
            return Err(OpenXrError::XrCallFailed(
                "xrWaitFrame",
                XR_ERROR_SESSION_NOT_RUNNING,
            ));
        }
        self.frame_waited = true;
        self.frame_clock_ns += self.frame_period_ns;
        Ok(XrFrameState {
            ty: XR_TYPE_FRAME_STATE,
            next: std::ptr::null_mut(),
            predicted_display_time: self.frame_clock_ns,
            predicted_display_period: self.frame_period_ns,
            should_render: if self.next_should_render {
                XR_TRUE
            } else {
                XR_FALSE
            },
        })
    }

    fn begin_frame(&mut self, _session: XrSession) -> Result<(), OpenXrError> {
        if !self.frame_waited {
            return Err(OpenXrError::XrCallFailed(
                "xrBeginFrame",
                XR_ERROR_CALL_ORDER_INVALID,
            ));
        }
        self.frame_waited = false;
        self.frame_begun = true;
        Ok(())
    }

    fn enumerate_display_refresh_rates(
        &self,
        _session: XrSession,
    ) -> Result<Vec<f32>, OpenXrError> {
        Ok(vec![72.0, 80.0, 90.0, 120.0])
    }

    fn get_display_refresh_rate(&self, _session: XrSession) -> Result<f32, OpenXrError> {
        Ok(self.current_refresh_hz)
    }

    fn request_display_refresh_rate(
        &mut self,
        _session: XrSession,
        refresh_rate: f32,
    ) -> Result<(), OpenXrError> {
        self.current_refresh_hz = refresh_rate;
        self.requested_rates
            .lock()
            .expect("lock")
            .push(refresh_rate);
        Ok(())
    }

    fn create_passthrough_fb(
        &mut self,
        _session: XrSession,
    ) -> Result<(XrPassthroughFB, XrPassthroughLayerFB), OpenXrError> {
        let pt = self.alloc_id();
        let layer = self.alloc_id();
        let mut g = self.leaks.inner.lock().expect("lock");
        g.passthroughs.insert(pt);
        g.passthrough_layers.insert(layer);
        Ok((pt, layer))
    }

    fn start_passthrough_fb(&mut self, _passthrough: XrPassthroughFB) -> Result<(), OpenXrError> {
        Ok(())
    }

    fn pause_passthrough_fb(&mut self, _passthrough: XrPassthroughFB) -> Result<(), OpenXrError> {
        Ok(())
    }

    fn destroy_passthrough_fb(
        &mut self,
        passthrough: XrPassthroughFB,
        layer: XrPassthroughLayerFB,
    ) {
        let mut g = self.leaks.inner.lock().expect("lock");
        g.passthrough_layers.remove(&layer);
        g.passthroughs.remove(&passthrough);
    }

    fn string_to_path(&self, _instance: XrInstance, path: &str) -> Result<XrPath, OpenXrError> {
        let mut hash: u64 = 14695981039346656037;
        for b in path.bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(1099511628211);
        }
        Ok(hash.max(1))
    }

    fn create_action_set(
        &mut self,
        _instance: XrInstance,
        _name: &str,
        _localized: &str,
    ) -> Result<XrActionSet, OpenXrError> {
        let id = self.alloc_id();
        self.leaks
            .inner
            .lock()
            .expect("lock")
            .action_sets
            .insert(id);
        Ok(id)
    }

    fn destroy_action_set(&mut self, action_set: XrActionSet) {
        self.leaks
            .inner
            .lock()
            .expect("lock")
            .action_sets
            .remove(&action_set);
    }

    fn create_action(
        &mut self,
        _action_set: XrActionSet,
        _name: &str,
        _localized: &str,
        _action_type: i32,
        _subaction_paths: &[XrPath],
    ) -> Result<XrAction, OpenXrError> {
        let id = self.alloc_id();
        self.leaks.inner.lock().expect("lock").actions.insert(id);
        Ok(id)
    }

    fn destroy_action(&mut self, action: XrAction) {
        self.leaks
            .inner
            .lock()
            .expect("lock")
            .actions
            .remove(&action);
    }

    fn suggest_interaction_profile_bindings(
        &mut self,
        _instance: XrInstance,
        _profile_path: XrPath,
        _bindings: &[XrActionSuggestedBinding],
    ) -> Result<(), OpenXrError> {
        Ok(())
    }

    fn attach_session_action_sets(
        &mut self,
        _session: XrSession,
        _action_sets: &[XrActionSet],
    ) -> Result<(), OpenXrError> {
        Ok(())
    }

    fn create_action_space(
        &mut self,
        _session: XrSession,
        _action: XrAction,
        _subaction_path: XrPath,
    ) -> Result<XrSpace, OpenXrError> {
        let id = self.alloc_id();
        self.leaks.inner.lock().expect("lock").spaces.insert(id);
        Ok(id)
    }

    fn sync_actions(
        &mut self,
        _session: XrSession,
        _action_set: XrActionSet,
    ) -> Result<(), OpenXrError> {
        self.synced_action_count = self.synced_action_count.saturating_add(1);
        Ok(())
    }

    fn get_action_state_boolean(
        &self,
        _session: XrSession,
        _action: XrAction,
        _subaction_path: XrPath,
    ) -> Result<bool, OpenXrError> {
        Ok(false)
    }

    fn get_action_state_float(
        &self,
        _session: XrSession,
        _action: XrAction,
        _subaction_path: XrPath,
    ) -> Result<f32, OpenXrError> {
        Ok(0.0)
    }

    fn get_action_state_vector2f(
        &self,
        _session: XrSession,
        _action: XrAction,
        _subaction_path: XrPath,
    ) -> Result<(f32, f32), OpenXrError> {
        Ok((0.0, 0.0))
    }

    fn locate_space(
        &self,
        _space: XrSpace,
        _base_space: XrSpace,
        _time: XrTime,
    ) -> Result<Option<XrPosef>, OpenXrError> {
        Ok(Some(self.head_pose))
    }

    fn end_frame(
        &mut self,
        _session: XrSession,
        display_time: XrTime,
        blend_mode: BlendMode,
        underlay: Option<*const XrCompositionLayerBaseHeader>,
        layers: &[&ScreenLayer],
    ) -> Result<(), OpenXrError> {
        if !self.frame_begun {
            return Err(OpenXrError::XrCallFailed(
                "xrEndFrame",
                XR_ERROR_CALL_ORDER_INVALID,
            ));
        }
        self.frame_begun = false;
        self.submitted_frames.push(RecordedFrame {
            display_time,
            blend_mode,
            has_passthrough_underlay: underlay.is_some(),
            layer: layers.first().copied().copied(),
            overlay_layer: layers.get(1).copied().copied(),
        });
        Ok(())
    }
}
